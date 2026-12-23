//! Finding files from the Files card: a search field, and under it a
//! Names/Contents switch, Match case / Whole word / Regex switches, and
//! include/exclude filters. While text is typed, matches replace the tree,
//! grouped by file for a contents search.
mod index;

use crate::desktop::{
    editor::core::search::{Matcher, SearchOptions},
    shell::Shell,
    terminal::OpenFile,
    ui::{
        components::{
            Changed, Input, InputState, SearchBox, chevron, group_header, icon_button, keep_focus,
            line, list_row, meta, search_option_key, search_toggles, zpx,
        },
        theme::{
            self, icon, radius, size, space,
            token::{self, Tone},
        },
    },
};
use gpui::{
    AnyElement, AnyWindowHandle, AppContext, Context, Div, Entity, Hsla, InteractiveElement,
    IntoElement, KeyDownEvent, ParentElement, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Window, div, prelude::FluentBuilder,
};
use index::{Hit, MAX_HITS, Mode, Query};
use std::{collections::HashSet, path::PathBuf};

/// A text box of the search.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Field {
    Text,
    Include,
    Exclude,
}

/// The search's text boxes, in [`Field`] order.
pub(crate) type FindInputs = ([Entity<InputState>; 3], [Subscription; 3]);

#[derive(Default)]
pub(crate) struct Find {
    query: Query,
    /// Why the text is not a valid regex.
    error: Option<String>,
    /// The include and exclude boxes are shown.
    pub(crate) details: bool,
    hits: Vec<Hit>,
    /// Files whose matches are folded away.
    folded: HashSet<PathBuf>,
    /// The match the arrow keys are on, by its place in `hits`.
    picked: usize,
    searching: bool,
    /// Enter came before the matches did: the window to open the first in.
    open_next: Option<AnyWindowHandle>,
    /// Counts searches, so a slow one cannot replace a newer one's matches.
    seq: u64,
    /// The searched files as the last search saw them; see [`index::stamp`].
    stamp: Option<u64>,
    /// A check for changed files is under way.
    checking: bool,
}

impl Find {
    pub(crate) fn active(&self) -> bool {
        !self.query.text.trim().is_empty()
    }

    fn field(&mut self, field: Field) -> &mut String {
        match field {
            Field::Text => &mut self.query.text,
            Field::Include => &mut self.query.include,
            Field::Exclude => &mut self.query.exclude,
        }
    }

    /// The matches on screen, each with its row in the results list.
    fn listed(&self) -> Vec<(usize, usize)> {
        // The summary is the first row.
        let mut row = 0;
        let mut listed = Vec::new();
        for (at, hit) in self.hits.iter().enumerate() {
            if self.query.mode == Mode::Contents {
                if at == 0 || self.hits[at - 1].path != hit.path {
                    row += 1;
                }
                if self.folded.contains(&hit.path) {
                    continue;
                }
            }
            row += 1;
            listed.push((row, at));
        }
        listed
    }

    /// The picked match's place in `listed`, or the next one's when its file
    /// is folded.
    fn current(&self, listed: &[(usize, usize)]) -> Option<usize> {
        let last = listed.len().checked_sub(1)?;
        let at = listed.iter().position(|(_, hit)| *hit >= self.picked);
        Some(at.unwrap_or(last))
    }

    fn picked_hit(&self) -> Option<usize> {
        let listed = self.listed();
        self.current(&listed).map(|at| listed[at].1)
    }

    /// Moves to the next match on screen, or the one before, around the
    /// ends. Returns its row.
    fn step(&mut self, down: bool) -> Option<usize> {
        let listed = self.listed();
        let by = if down { 1 } else { listed.len().max(1) - 1 };
        let (row, hit) = listed[(self.current(&listed)? + by) % listed.len()];
        self.picked = hit;
        Some(row)
    }

    /// Takes a finished search's matches, staying on the picked one if it is
    /// still there.
    fn show(&mut self, hits: Vec<Hit>) {
        let picked = self.hits.get(self.picked).filter(|_| self.picked > 0);
        self.picked = picked
            .and_then(|picked| hits.iter().position(|hit| hit == picked))
            .unwrap_or(0);
        self.hits = hits;
        self.searching = false;
    }

    /// The text compiled for highlighting matches.
    fn matcher(&self) -> Option<Matcher> {
        index::matcher(&self.query).ok().flatten()
    }
}

const FIELDS: [Field; 3] = [Field::Text, Field::Include, Field::Exclude];

/// The search's boxes, each searching again as it changes.
pub(crate) fn find_inputs(window: &mut Window, cx: &mut Context<Shell>) -> FindInputs {
    let placeholders = [
        placeholder(Mode::default()),
        "*.rs, src/**",
        "*.min.js, dist",
    ];
    let inputs = placeholders.map(|text| cx.new(|cx| InputState::new(text, window, cx)));
    let changes = FIELDS.map(|field| {
        cx.subscribe_in(
            &inputs[field as usize],
            window,
            move |this, input, _: &Changed, _, cx| {
                *this.find.field(field) = input.read(cx).text();
                this.run_find(cx);
            },
        )
    });
    (inputs, changes)
}

fn placeholder(mode: Mode) -> &'static str {
    match mode {
        Mode::Names => "Find files",
        Mode::Contents => "Find text",
    }
}

impl Shell {
    fn set_find_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        if self.find.query.mode != mode {
            self.find.query.mode = mode;
            self.find_inputs.0[Field::Text as usize]
                .update(cx, |input, _| input.set_placeholder(placeholder(mode)));
            self.run_find(cx);
        }
    }

    fn set_find_options(&mut self, options: SearchOptions, cx: &mut Context<Self>) {
        self.find.query.options = options;
        self.run_find(cx);
    }

    /// Search for a changed query, starting again from the first match.
    pub(crate) fn run_find(&mut self, cx: &mut Context<Self>) {
        self.find.picked = 0;
        self.find.open_next = None;
        self.list_scroll.scroll_to_item(0);
        self.search_files(cx);
    }

    /// Search for the query in the background and show the matches.
    fn search_files(&mut self, cx: &mut Context<Self>) {
        self.find.error = index::matcher(&self.find.query).err();
        self.find.seq += 1;
        // The old stamp is another query's; no recheck until this one lands.
        self.find.stamp = None;
        let seq = self.find.seq;
        let query = self.find.query.clone();
        let Some(root) = self.cwd().filter(|_| self.find.active()) else {
            self.find.hits.clear();
            self.find.searching = false;
            cx.notify();
            return;
        };
        self.find.searching = true;
        cx.spawn(async move |this, cx| {
            let (hits, stamp) = cx
                .background_executor()
                .spawn(async move {
                    // Stamped first: a file written during the search shows
                    // as changed at the next check.
                    let stamp = index::stamp(&root, &query);
                    (index::search(&root, &query), stamp)
                })
                .await;
            let open = this.update(cx, |this, cx| {
                if this.find.seq != seq {
                    return None;
                }
                this.find.show(hits);
                this.find.stamp = Some(stamp);
                cx.notify();
                this.find.open_next.take()
            });
            if let Ok(Some(window)) = open {
                let _ = window.update(cx, |_, window, cx| {
                    this.update(cx, |this, cx| this.open_picked(window, cx))
                });
            }
        })
        .detach();
        cx.notify();
    }

    /// Search again when a file the search covers was added, removed or
    /// written since it ran. Called with each workspace refresh.
    pub(crate) fn recheck_find(&mut self, cx: &mut Context<Self>) {
        // Only while the search is on screen; a stale one rechecks when shown.
        let shown = self.sidebar && self.files_view == super::FilesView::Files;
        let Some(root) = self.cwd().filter(|_| shown && self.find.active()) else {
            return;
        };
        let Some(seen) = self.find.stamp.filter(|_| !self.find.checking) else {
            return;
        };
        self.find.checking = true;
        let (seq, query) = (self.find.seq, self.find.query.clone());
        cx.spawn(async move |this, cx| {
            let now = cx
                .background_executor()
                .spawn(async move { index::stamp(&root, &query) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.find.checking = false;
                if this.find.seq == seq && now != seen {
                    this.search_files(cx);
                }
            });
        })
        .detach();
    }

    fn leave_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_pane(window, cx);
    }

    /// Open the picked match, once the search under way has found it.
    fn open_picked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.find.searching {
            self.find.open_next = Some(window.window_handle());
            return;
        }
        let hit = self.find.picked_hit().filter(|_| self.find.error.is_none());
        if let Some(link) = hit.map(|at| hit_link(&self.find.hits[at])) {
            self.edit_file(link, window, cx);
        }
    }

    /// The keys the boxes leave alone: Escape, the switches, and the ones
    /// that pick a match.
    fn find_key(
        &mut self,
        field: Field,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let keystroke = &event.keystroke;
        if let Some(options) = search_option_key(self.find.query.options, keystroke) {
            self.set_find_options(options, cx);
        } else if keystroke.key == "escape" {
            // The first press clears the box, the next leaves it.
            let input = self.find_inputs.0[field as usize].clone();
            if input.read(cx).is_empty() {
                self.leave_find(window, cx);
            } else {
                input.update(cx, |input, cx| input.clear(cx));
            }
        } else if keystroke.modifiers.modified() {
            return;
        } else {
            match keystroke.key.as_str() {
                key @ ("down" | "up") => {
                    if let Some(row) = self.find.step(key == "down") {
                        self.list_scroll.scroll_to_item(row);
                    }
                    cx.notify();
                }
                "enter" => self.open_picked(window, cx),
                _ => return,
            }
        }
        cx.stop_propagation();
    }

    /// The search field, with its options under it.
    pub(crate) fn find_box(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let keys = cx.entity().downgrade();
        let field = SearchBox::new(&self.find_inputs.0[Field::Text as usize])
            .invalid(self.find.error.is_some())
            .on_key_down(move |event, window, cx| {
                let _ = keys.update(cx, |this, cx| this.find_key(Field::Text, event, window, cx));
            });
        div()
            .flex()
            .flex_col()
            .child(field)
            .child(self.find_options(cx))
            .children(self.find.details.then(|| self.find_details(window, cx)))
    }

    /// What to search, how the text matches, and which files.
    fn find_options(&self, cx: &mut Context<Self>) -> Div {
        let view = cx.entity().downgrade();
        let toggles = search_toggles(
            "files-option",
            self.find.query.options,
            move |options, _, cx| {
                let _ = view.update(cx, |this, cx| this.set_find_options(options, cx));
            },
        );
        let modes = [("Names", Mode::Names), ("Contents", Mode::Contents)].map(|(text, mode)| {
            let on = self.find.query.mode == mode;
            div()
                .id(text)
                .h(zpx(24.))
                .px(zpx(space::S8))
                .flex()
                .items_center()
                .rounded(zpx(radius::SM))
                .text_size(zpx(size::META - 0.5))
                .cursor_pointer()
                .map(|tab| match on {
                    true => tab.bg(token::raised()).text_color(token::text()),
                    false => tab
                        .text_color(token::text_muted())
                        .hover(|tab| tab.bg(token::raised_soft())),
                })
                .child(text)
                .on_click(cx.listener(move |this, _, _, cx| this.set_find_mode(mode, cx)))
        });
        // A click here leaves the caret in the field, ready for more typing.
        keep_focus(div())
            .pt(zpx(space::S6))
            .h(zpx(34.))
            .flex()
            .items_center()
            .gap(zpx(space::S2))
            .children(modes)
            .child(div().flex_1())
            .child(toggles)
            .child(self.filters_button(cx))
    }

    /// The button that shows or hides the include and exclude boxes, lit
    /// while they narrow the search.
    fn filters_button(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let query = &self.find.query;
        let narrowed = !(query.include.trim().is_empty() && query.exclude.trim().is_empty());
        let shown = self.find.details || narrowed;
        icon_button("find-filters", icon::FILTER)
            .compact()
            .tooltip("Limit the search to some files")
            .toggled(shown)
            .on_click(cx.listener(|this, _, _, cx| {
                this.find.details = !this.find.details;
                cx.notify();
            }))
    }

    /// The include and exclude boxes, as two rows of one card.
    fn find_details(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let focused = [Field::Include, Field::Exclude]
            .map(|field| self.find_inputs.0[field as usize].read(cx).focused(window));
        let row = |text: &'static str, field: Field| {
            let view = cx.entity().downgrade();
            Input::new(&self.find_inputs.0[field as usize])
                .prefix(
                    div()
                        .w(zpx(38.))
                        .flex_none()
                        .text_size(zpx(size::LABEL))
                        .text_color(token::text_muted())
                        .child(text),
                )
                .cleanable()
                .h(zpx(30.))
                .border_0()
                .bg(gpui::transparent_black())
                .text_size(zpx(size::META))
                .on_key_down(move |event, window, cx| {
                    let _ = view.update(cx, |this, cx| this.find_key(field, event, window, cx));
                })
        };
        div()
            .mt(zpx(space::S6))
            .flex()
            .flex_col()
            .rounded(zpx(radius::LG))
            .bg(token::chrome())
            .border(line())
            .border_color(if focused.contains(&true) {
                token::focus_ring()
            } else {
                token::border()
            })
            .child(row("Only", Field::Include))
            .child(div().h(line()).bg(token::border_faint()))
            .child(row("Skip", Field::Exclude))
    }

    /// The matches that replace the tree while text is typed.
    pub(crate) fn find_results(&self, window: &Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let hits = &self.find.hits;
        if let Some(error) = &self.find.error {
            return vec![
                note(meta(format!("invalid regex: {error}")).text_color(Tone::Danger.solid()))
                    .into_any_element(),
            ];
        }
        if hits.is_empty() {
            let text = if self.find.searching {
                "Searching…"
            } else {
                "no matches"
            };
            return vec![note(meta(text)).into_any_element()];
        }
        // Marked only while the keys that move it work.
        let typing = (self.find_inputs.0.iter()).any(|input| input.read(cx).focused(window));
        let picked = self.find.picked_hit().filter(|_| typing);
        let matcher = self.find.matcher();
        let text = matcher.as_ref();
        let mut files: Vec<&[Hit]> = Vec::new();
        let mut start = 0;
        for end in 1..=hits.len() {
            if end == hits.len() || hits[end].path != hits[start].path {
                files.push(&hits[start..end]);
                start = end;
            }
        }
        let more = if hits.len() >= MAX_HITS { "+" } else { "" };
        let summary = match self.find.query.mode {
            Mode::Names => format!("{}{more} {}", hits.len(), plural(hits.len(), "file")),
            Mode::Contents => format!(
                "{}{more} {} in {} {}",
                hits.len(),
                plural(hits.len(), "result"),
                files.len(),
                plural(files.len(), "file"),
            ),
        };
        let mut rows = vec![group_header(summary, None, None).into_any_element()];
        let mut first = 0;
        for (index, group) in files.into_iter().enumerate() {
            let picked = picked.and_then(|at| at.checked_sub(first));
            first += group.len();
            match self.find.query.mode {
                Mode::Names => rows.push(self.name_hit(index, &group[0], text, picked, cx)),
                Mode::Contents => rows.extend(self.content_hits(index, group, text, picked, cx)),
            }
        }
        rows
    }

    fn name_hit(
        &self,
        index: usize,
        hit: &Hit,
        text: Option<&Matcher>,
        picked: Option<usize>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let link = hit_link(hit);
        list_row(("name-hit", index))
            .when(picked == Some(0), |row| row.bg(token::raised()))
            .mx(zpx(space::S8))
            .px(zpx(space::S8))
            .h(zpx(theme::look::row() - 2.))
            .gap(zpx(space::S8))
            .text_size(zpx(size::SMALL - 1.))
            .child(crate::desktop::ui::components::file_glyph(
                &hit.path,
                size::ICON_SMALL,
                false,
            ))
            .child(
                marked(&hit.name, text, token::text())
                    .flex_initial()
                    .max_w(gpui::relative(0.7)),
            )
            .child(folder_label(&hit.folder))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.edit_file(link.clone(), window, cx);
            }))
            .into_any_element()
    }

    /// A file's header, with its match count, and its matching lines; `picked`
    /// is a place in `group`.
    fn content_hits(
        &self,
        index: usize,
        group: &[Hit],
        text: Option<&Matcher>,
        picked: Option<usize>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let first = &group[0];
        let folded = self.find.folded.contains(&first.path);
        let path = first.path.clone();
        let header = list_row(("file-hit", index))
            .mx(zpx(space::S8))
            .px(zpx(space::S8))
            .h(zpx(theme::look::row() - 2.))
            .gap(zpx(space::S6))
            .text_size(zpx(size::SMALL - 1.))
            .child(chevron(("fold", index), !folded, token::text_faint()))
            .child(crate::desktop::ui::components::file_glyph(
                &first.path,
                size::ICON_SMALL,
                false,
            ))
            .child(
                div()
                    .flex_none()
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(token::text())
                    .child(first.name.clone()),
            )
            .child(folder_label(&first.folder))
            .child(
                div()
                    .flex_none()
                    .text_size(zpx(size::LABEL - 1.))
                    .font_family(theme::MONO)
                    .text_color(token::text_muted())
                    .child(group.len().to_string()),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.find.folded.remove(&path) {
                    this.find.folded.insert(path.clone());
                }
                cx.notify();
            }))
            .into_any_element();
        let mut rows = vec![header];
        if folded {
            return rows;
        }
        rows.extend(group.iter().enumerate().filter_map(|(at, hit)| {
            let (number, line) = hit.line.as_ref()?;
            let link = hit_link(hit);
            Some(
                list_row(SharedString::from(format!("line-hit-{index}-{at}")))
                    .when(picked == Some(at), |row| row.bg(token::raised()))
                    .mx(zpx(space::S8))
                    .px(zpx(space::S8))
                    .h(zpx(24.))
                    .gap(zpx(space::S10))
                    .font_family(theme::MONO)
                    .text_size(zpx(size::LABEL))
                    .child(
                        div()
                            .w(zpx(30.))
                            .flex_none()
                            .flex()
                            .justify_end()
                            .text_color(token::text_faint())
                            .child(number.to_string()),
                    )
                    .child(marked(line, text, token::text_secondary()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.edit_file(link.clone(), window, cx);
                    }))
                    .into_any_element(),
            )
        }));
        rows
    }
}

fn plural(count: usize, one: &str) -> String {
    if count == 1 {
        one.to_owned()
    } else {
        format!("{one}s")
    }
}

fn note(text: Div) -> Div {
    div().px(zpx(theme::space::S16)).child(text)
}

/// A folder path after a file name, shown faint and cut short.
fn folder_label(folder: &str) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .truncate()
        .text_color(token::text_faint())
        .child(if folder.is_empty() {
            String::new()
        } else {
            format!("{folder}/")
        })
}

/// `line` with the first match of `text` picked out in the accent.
fn marked(line: &str, text: Option<&Matcher>, tint: Hsla) -> Div {
    let row = div()
        .flex()
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .whitespace_nowrap()
        .text_color(tint);
    match text.and_then(|text| index::highlight(line, text)) {
        Some((start, end)) => row
            .child(div().flex_none().child(line[..start].to_owned()))
            .child(
                div()
                    .flex_none()
                    .rounded(zpx(radius::Radius(3.)))
                    .bg(Tone::Accent.edge())
                    .text_color(token::text())
                    .child(line[start..end].to_owned()),
            )
            .child(div().flex_none().child(line[end..].to_owned())),
        None => row.child(div().flex_none().child(line.to_owned())),
    }
}

/// Open the original match, whose columns do not include snippet trimming.
fn hit_link(hit: &Hit) -> OpenFile {
    OpenFile {
        path: hit.path.clone(),
        line: hit.line.as_ref().map(|(number, _)| *number as u32),
        column: hit.columns.as_ref().map(|columns| columns.start),
        end_column: hit.columns.as_ref().map(|columns| columns.end),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(mode: Mode, paths: &[&str]) -> Find {
        let mut find = Find::default();
        find.query.mode = mode;
        find.show(hits(paths));
        find
    }

    fn hits(paths: &[&str]) -> Vec<Hit> {
        let line = |(at, path): (usize, &&str)| Hit {
            path: path.into(),
            name: path.to_string(),
            folder: String::new(),
            line: Some((at, String::new())),
            columns: None,
        };
        paths.iter().enumerate().map(line).collect()
    }

    #[test]
    fn the_arrows_walk_the_matches_past_headers_and_folded_files() {
        let mut find = found(Mode::Contents, &["a", "a", "b", "c"]);
        // Rows: summary, a, 1, 2, b, 3, c, 4.
        assert_eq!(find.step(true), Some(3));
        assert_eq!(find.step(true), Some(5));
        find.folded.insert("b".into());
        assert_eq!(find.picked_hit(), Some(3), "the next one shown");
        assert_eq!(find.step(true), Some(2), "around the end");
        assert_eq!(find.step(false), Some(6), "a folded file keeps its header");
        assert_eq!(found(Mode::Names, &["a", "b"]).step(true), Some(2));
        assert_eq!(found(Mode::Names, &[]).step(false), None);
    }

    #[test]
    fn a_search_that_runs_again_stays_on_the_picked_match() {
        let mut find = found(Mode::Contents, &["a", "b"]);
        find.step(true);
        let mut more = hits(&["a", "b"]);
        more.insert(0, hits(&["0"]).remove(0));
        find.show(more);
        assert_eq!(find.picked_hit(), Some(2));
        find.show(hits(&["a"]));
        assert_eq!(find.picked_hit(), Some(0));
    }
}
