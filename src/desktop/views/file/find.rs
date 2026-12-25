//! The file tab's find and replace bar. Typing searches at once; Enter goes
//! to the next match, Shift+Enter the previous, Alt+Enter puts a caret on
//! every match. In the replace box Enter replaces one, Alt+Enter all.
//! Match case, Whole word and Regex switch with Alt+C, Alt+W and Alt+R.
use super::{CodeEditor, Content, FileView};
use crate::desktop::{
    editor::core::search::SearchOptions,
    platform::keys::{MAC, held, keys},
    ui::{
        components::{
            Changed, Input, InputState, Tooltip, divider, find_controls, find_field, glyph,
            icon_button, input_toggle, line, match_count, search_option_key, search_toggles, zpx,
        },
        theme::{icon, size, space, token},
    },
};
use gpui::{prelude::*, *};

const WIDTH: f32 = 560.;

pub(super) struct FindBar {
    pub(super) open: bool,
    replace: bool,
    query: Entity<InputState>,
    with: Entity<InputState>,
    options: SearchOptions,
    /// Why the query is not a valid regex.
    error: Option<String>,
    /// What the last Replace all did, until the query changes.
    replaced: Option<usize>,
    _changes: Subscription,
}

impl FindBar {
    pub(super) fn new(window: &mut Window, cx: &mut Context<FileView>) -> Self {
        let query = cx.new(|cx| InputState::new("Find", window, cx));
        let with = cx.new(|cx| InputState::new("Replace", window, cx));
        let changes = cx.subscribe_in(&query, window, |this, _, _: &Changed, window, cx| {
            this.search(window, cx)
        });
        Self {
            open: false,
            replace: false,
            query,
            with,
            options: SearchOptions::default(),
            error: None,
            replaced: None,
            _changes: changes,
        }
    }

    pub(super) fn focused(&self, window: &Window, cx: &App) -> bool {
        self.open
            && [&self.query, &self.with]
                .iter()
                .any(|input| input.read(cx).focused(window))
    }
}

impl FileView {
    /// Open the bar on the query box, starting from the selected text.
    pub(super) fn open_find(&mut self, replace: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Content::Ready(editor) = &self.content else {
            return;
        };
        if let Some(selected) = editor.read(cx).selected_text() {
            self.find
                .query
                .update(cx, |query, cx| query.set_text(&selected, cx));
        }
        self.find.open = true;
        self.find.replace |= replace;
        let field = if replace && !self.find.query.read(cx).is_empty() {
            &self.find.with
        } else {
            &self.find.query
        };
        InputState::focus(field, window, cx);
        self.search(window, cx);
    }

    /// Close the bar, drop the highlights, and type in the text again.
    pub(super) fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find.open = false;
        if let Content::Ready(editor) = &self.content {
            editor.update(cx, |editor, cx| {
                let _ = editor.set_search("", SearchOptions::default(), window, cx);
            });
        }
        self.focus(window, cx);
        cx.notify();
    }

    fn search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find.replaced = None;
        if let Content::Ready(editor) = &self.content {
            let query = self.find.query.read(cx).text();
            let options = self.find.options;
            let result = editor.update(cx, |editor, cx| {
                editor.set_search(&query, options, window, cx)
            });
            self.find.error = result.err();
        }
        cx.notify();
    }

    fn set_options(&mut self, options: SearchOptions, window: &mut Window, cx: &mut Context<Self>) {
        self.find.options = options;
        self.search(window, cx);
    }

    /// F3 and Shift+F3 from the text, once something was searched.
    pub(super) fn find_again(
        &mut self,
        forward: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.find.open || self.find.query.read(cx).is_empty() {
            self.open_find(false, window, cx);
            return;
        }
        self.act(window, cx, move |e, w, cx| {
            e.find_next(forward, w, cx);
            None
        });
    }

    /// Run `action` on the editor; a count it returns is shown as replaced.
    fn act(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        action: impl FnOnce(&mut CodeEditor, &mut Window, &mut Context<CodeEditor>) -> Option<usize>,
    ) {
        if let Content::Ready(editor) = &self.content {
            let done = editor.update(cx, |editor, cx| action(editor, window, cx));
            if done.is_some() {
                self.find.replaced = done;
            }
        }
        cx.notify();
    }

    fn replace_one(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let with = self.find.with.read(cx).text();
        self.act(window, cx, move |e, w, cx| {
            e.replace_next(&with, w, cx);
            None
        });
    }

    fn replace_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let with = self.find.with.read(cx).text();
        self.act(window, cx, move |e, w, cx| {
            Some(e.replace_all(&with, w, cx))
        });
    }

    /// The keys the boxes leave alone: Enter, Escape, Tab and the switches.
    fn field_key(
        &mut self,
        replacing: bool,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = &event.keystroke;
        let mods = key.modifiers;
        if let Some(options) = search_option_key(self.find.options, key) {
            self.set_options(options, window, cx);
            cx.stop_propagation();
            return;
        }
        match (key.key.as_str(), replacing) {
            ("escape", _) => self.close_find(window, cx),
            ("enter", false) if mods.alt => {
                self.act(window, cx, |e, w, cx| {
                    e.select_all_matches(w, cx);
                    None
                });
                self.find.open = false;
                self.focus(window, cx);
            }
            ("enter", false) => self.find_again(!mods.shift, window, cx),
            ("enter", true) if mods.alt || held(mods) => self.replace_all(window, cx),
            ("enter", true) => self.replace_one(window, cx),
            ("tab", _) if self.find.replace => {
                let other = if replacing {
                    &self.find.query
                } else {
                    &self.find.with
                };
                InputState::focus(other, window, cx);
            }
            ("f", _) if held(mods) && !(MAC && mods.alt) => {
                InputState::focus(&self.find.query, window, cx)
            }
            ("f" | "h", _) if held(mods) => {
                self.find.replace = !self.find.replace;
                cx.notify();
            }
            // Editing keys and workspace shortcuts go on.
            _ => return,
        }
        cx.stop_propagation();
    }

    /// "2 of 5", "No results", or what Replace all did.
    fn find_status(&self, cx: &App) -> (String, bool) {
        if let Some(count) = self.find.replaced {
            return (format!("Replaced {count}"), false);
        }
        if let Some(error) = &self.find.error {
            return (error.clone(), true);
        }
        let Content::Ready(editor) = &self.content else {
            return (String::new(), false);
        };
        if self.find.query.read(cx).is_empty() {
            return (String::new(), false);
        }
        let (at, total) = editor.read(cx).match_status();
        match_count(at, total, false)
    }

    pub(super) fn find_bar(&self, _: &Window, cx: &mut Context<Self>) -> Option<Div> {
        if !self.find.open || !matches!(self.content, Content::Ready(_)) {
            return None;
        }
        let status = self.find_status(cx);
        let replace = self.find.replace;
        let button = |id: &'static str, glyph: &'static str, tip: Tooltip| {
            icon_button(id, glyph).compact().tooltip(tip)
        };
        let view = cx.entity().downgrade();
        let toggles = search_toggles(
            "find-option",
            self.find.options,
            move |options, window, cx| {
                let _ = view.update(cx, |this, cx| this.set_options(options, window, cx));
            },
        );
        let query_row = div()
            .flex()
            .items_center()
            .gap(zpx(space::S6))
            .child(
                button(
                    "find-toggle-replace",
                    if replace {
                        icon::CHEVRON_DOWN
                    } else {
                        icon::CHEVRON_RIGHT
                    },
                    Tooltip::new("Replace").keys(keys("Cmd+Alt+F", "Ctrl+H")),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.find.replace = !this.find.replace;
                    cx.notify();
                })),
            )
            .child(
                self.field(false, cx)
                    .invalid(self.find.error.is_some())
                    .prefix(glyph(icon::SEARCH, size::ICON_SMALL, token::text_muted()))
                    .suffix(
                        suffix()
                            .child(toggles)
                            .child(divider(16.))
                            .child(find_controls(
                                "find-step",
                                status,
                                [
                                    (
                                        Tooltip::new("Previous").keys("Shift+Enter"),
                                        Box::new(cx.listener(|this, _, window, cx| {
                                            this.find_again(false, window, cx)
                                        })),
                                    ),
                                    (
                                        Tooltip::new("Next").keys("Enter"),
                                        Box::new(cx.listener(|this, _, window, cx| {
                                            this.find_again(true, window, cx)
                                        })),
                                    ),
                                ],
                                Box::new(
                                    cx.listener(|this, _, window, cx| this.close_find(window, cx)),
                                ),
                            )),
                    ),
            );
        Some(
            div()
                .flex_none()
                .px(zpx(space::S8))
                .py(zpx(space::S6))
                .flex()
                .flex_col()
                .gap(zpx(space::S6))
                .border_b(line())
                .border_color(token::border())
                .bg(token::raised())
                .child(query_row)
                .when(replace, |bar| bar.child(self.replace_row(cx))),
        )
    }

    fn replace_row(&self, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .items_center()
            .gap(zpx(space::S6))
            .pl(zpx(30.))
            .child(
                self.field(true, cx).suffix(
                    suffix()
                        .child(input_toggle(
                            "replace-one",
                            "Replace",
                            Tooltip::new("Replace").keys("Enter"),
                            false,
                            cx.listener(|this, _, window, cx| this.replace_one(window, cx)),
                        ))
                        .child(input_toggle(
                            "replace-all",
                            "All",
                            Tooltip::new("Replace all").keys(keys("Cmd+Enter", "Ctrl+Enter")),
                            false,
                            cx.listener(|this, _, window, cx| this.replace_all(window, cx)),
                        )),
                ),
            )
    }

    fn field(&self, replacing: bool, cx: &mut Context<Self>) -> Input {
        let state = if replacing {
            &self.find.with
        } else {
            &self.find.query
        };
        let view = cx.entity().downgrade();
        find_field(state)
            .max_w(zpx(WIDTH))
            .on_key_down(move |event, window, cx| {
                let _ = view.update(cx, |this, cx| this.field_key(replacing, event, window, cx));
            })
    }
}

fn suffix() -> Div {
    div().flex().flex_none().items_center().gap(zpx(space::S6))
}
