use super::TerminalView;
use crate::{
    desktop::{
        editor::core::search::{Matcher, SearchOptions},
        platform::keys::{MAC, held},
        ui::{
            components::{
                Changed, InputState, Tooltip, divider, find_controls, find_field, glyph,
                match_count, search_option_key, search_toggles, zpx,
            },
            theme::{icon, radius, size, space, token},
        },
    },
    terminal::find::{Finder, Found, History, Hit, LIMIT},
};
use gpui::{prelude::*, *};
use unicode_width::UnicodeWidthStr;

const WIDTH: f32 = 470.;

pub(crate) struct FindBar {
    pub(crate) open: bool,
    query: Entity<InputState>,
    options: SearchOptions,
    error: Option<String>,
    generation: u64,
    _changes: Subscription,
}

impl FindBar {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<TerminalView>) -> Self {
        let query = cx.new(|cx| InputState::new("Find", window, cx));
        let changes = cx.subscribe_in(&query, window, |this, _, _: &Changed, _, cx| {
            this.search(cx)
        });
        Self {
            open: false,
            query,
            options: SearchOptions::default(),
            error: None,
            generation: 0,
            _changes: changes,
        }
    }
}

impl TerminalView {
    pub(crate) fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(selected) = self.selected_text().filter(|text| !text.contains('\n')) {
            self.find
                .query
                .update(cx, |query, cx| query.set_text(&selected, cx));
        }
        self.find.open = true;
        InputState::focus(&self.find.query, window, cx);
        self.search(cx);
    }

    fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find.open = false;
        self.find.error = None;
        self.find.generation += 1;
        self.client.run(|mirror| mirror.find(None, 0));
        self.focus(window, cx);
        cx.notify();
    }

    fn search(&mut self, cx: &mut Context<Self>) {
        let query = self.find.query.read(cx).text();
        let finder = match Matcher::new(&query, self.find.options) {
            Ok(matcher) => {
                self.find.error = None;
                matcher.map(finder)
            }
            Err(error) => {
                self.find.error = Some(error);
                None
            }
        };
        self.find.generation += 1;
        let generation = self.find.generation;
        self.client
            .run(move |mirror| mirror.find(finder, generation));
        cx.notify();
    }

    pub(crate) fn find_focused(&self, window: &Window, cx: &App) -> bool {
        self.find.open && self.find.query.read(cx).focused(window)
    }

    pub(crate) fn found(&self) -> Option<&Found> {
        let found = self.client.view().find.as_deref()?;
        (self.find.open && found.generation == self.find.generation).then_some(found)
    }

    fn set_find_options(&mut self, options: SearchOptions, cx: &mut Context<Self>) {
        self.find.options = options;
        self.search(cx);
    }

    fn find_step(&mut self, older: bool) {
        self.client.run(move |mirror| mirror.find_step(older));
    }

    fn find_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        let mods = key.modifiers;
        if let Some(options) = search_option_key(self.find.options, key) {
            self.set_find_options(options, cx);
        } else {
            match key.key.as_str() {
                "escape" => self.close_find(window, cx),
                "enter" => self.find_step(!mods.shift),
                "f" | "F" if held(mods) && (MAC || mods.shift) => {
                    InputState::focus(&self.find.query, window, cx)
                }
                _ => return,
            }
        }
        cx.stop_propagation();
    }

    fn find_status(&self, cx: &App) -> (String, bool) {
        if let Some(error) = &self.find.error {
            return (error.clone(), true);
        }
        if self.find.query.read(cx).is_empty() {
            return (String::new(), false);
        }
        let Some(found) = self.found() else {
            return (String::new(), false);
        };
        if let Some(error) = &found.error {
            return (error.clone(), true);
        }
        status(found)
    }

    pub(crate) fn find_bar(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        if !self.find.open {
            return None;
        }
        let status = self.find_status(cx);
        let view = cx.entity().downgrade();
        let toggles = search_toggles(
            "terminal-find-option",
            self.find.options,
            move |options, _, cx| {
                let _ = view.update(cx, |this, cx| this.set_find_options(options, cx));
            },
        );
        let controls = find_controls(
            "terminal-find-step",
            status,
            [
                (
                    Tooltip::new("Older").keys("Enter"),
                    Box::new(cx.listener(|this, _, _, _| this.find_step(true))),
                ),
                (
                    Tooltip::new("Newer").keys("Shift+Enter"),
                    Box::new(cx.listener(|this, _, _, _| this.find_step(false))),
                ),
            ],
            Box::new(cx.listener(|this, _, window, cx| this.close_find(window, cx))),
        );
        let keys = cx.entity().downgrade();
        let field = find_field(&self.find.query)
            .w(zpx(WIDTH))
            .max_w(zpx(WIDTH))
            .h(zpx(size::ROW + 6.))
            .rounded(zpx(radius::LG))
            .bg(token::menu_ground())
            .invalid(self.find.error.is_some())
            .prefix(glyph(icon::SEARCH, size::ICON_SMALL, token::text_muted()))
            .suffix(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(zpx(space::S6))
                    .child(toggles)
                    .child(divider(16.))
                    .child(controls),
            )
            .on_key_down(move |event, window, cx| {
                let _ = keys.update(cx, |this, cx| this.find_key(event, window, cx));
            });
        Some(
            div()
                .id("terminal-find")
                .occlude()
                .absolute()
                .top(zpx(space::S8))
                .right(zpx(space::S12))
                .rounded(zpx(radius::LG))
                .shadow_lg()
                .child(field),
        )
    }
}

fn status(found: &Found) -> (String, bool) {
    match_count(
        found.current.map(|at| at + 1),
        found.total,
        found.total >= LIMIT,
    )
}

fn finder(matcher: Matcher) -> Finder {
    Box::new(move |history: &History| {
        Ok(matcher
            .find_last(&history.text, LIMIT)
            .into_iter()
            .map(|range| Hit {
                from: place(history, range.start),
                to: place(history, range.end),
            })
            .collect())
    })
}

fn place(history: &History, byte: usize) -> (usize, usize) {
    let row = history.row_of(byte);
    let start = history.start(row);
    (row, history.text[start..byte].width())
}

#[cfg(test)]
mod tests {
    use super::{Found, Hit, LIMIT, Matcher, SearchOptions, finder, status};
    use crate::terminal::{Engine, Event, Size};

    fn hits(output: &str, query: &str, options: SearchOptions) -> Vec<Hit> {
        let mut engine = Engine::new(Size::new(20, 4).unwrap()).unwrap();
        engine
            .apply(&Event::Output(output.as_bytes().to_vec()))
            .unwrap();
        let matcher = Matcher::new(query, options).unwrap().unwrap();
        finder(matcher)(&engine.history().unwrap()).unwrap()
    }

    #[test]
    fn matches_land_on_their_cells() {
        let found = hits("ab\r\n  cab ab", "ab", SearchOptions::default());
        let at = |row, from, to| Hit {
            from: (row, from),
            to: (row, to),
        };
        assert_eq!(found, [at(0, 0, 2), at(1, 3, 5), at(1, 6, 8)]);
    }

    #[test]
    fn wide_characters_count_two_cells() {
        let found = hits("日本 ok", "ok", SearchOptions::default());
        assert_eq!(found[0].from, (0, 5));
    }

    #[test]
    fn case_and_regex_switches_apply() {
        let case = SearchOptions {
            case: true,
            ..SearchOptions::default()
        };
        assert_eq!(hits("Error error", "error", case).len(), 1);
        assert_eq!(
            hits("Error error", "error", SearchOptions::default()).len(),
            2
        );
        let regex = SearchOptions {
            regex: true,
            ..SearchOptions::default()
        };
        assert_eq!(hits("a1 b22 c", r"\d+", regex).len(), 2);
    }

    #[test]
    fn the_status_counts_from_the_oldest_match() {
        let found = |current, total| Found {
            current,
            total,
            ..Found::default()
        };
        assert_eq!(status(&found(Some(2), 5)).0, "3 of 5");
        assert_eq!(status(&found(None, 0)), ("No results".into(), true));
        assert_eq!(status(&found(Some(0), LIMIT)).0, format!("1 of {LIMIT}+"));
    }
}
