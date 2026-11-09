//! Finding files from the Files card: a search box with a Names/Contents
//! switch and include/exclude filters. While text is typed, matches replace
//! the tree, grouped by file for a contents search.
use super::Shell;
use crate::desktop::{
    components::{SNAPPY, chevron, glyph, icon_button, line, lit, meta, mix, tip, zpx},
    file_search::{self, Hit, MAX_HITS, Mode, Query},
    names,
    theme::{self, color, icon, size},
};
use gpui::{
    AnimationExt, AnyElement, Context, Div, Hsla, InteractiveElement, IntoElement, KeyDownEvent,
    ParentElement, SharedString, SpringAnimation, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder,
};
use std::{collections::HashSet, path::PathBuf};

/// A text box of the search.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Field {
    Text,
    Include,
    Exclude,
}

#[derive(Default)]
pub(super) struct Find {
    query: Query,
    /// The include and exclude boxes are shown.
    details: bool,
    hits: Vec<Hit>,
    /// Files whose matches are folded away.
    folded: HashSet<PathBuf>,
    /// Counts searches, so a slow one cannot replace a newer one's matches.
    seq: u64,
}

impl Find {
    pub(super) fn active(&self) -> bool {
        !self.query.text.trim().is_empty()
    }

    fn field(&mut self, field: Field) -> &mut String {
        match field {
            Field::Text => &mut self.query.text,
            Field::Include => &mut self.query.include,
            Field::Exclude => &mut self.query.exclude,
        }
    }
}

impl Shell {
    fn set_find_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        if self.find.query.mode != mode {
            self.find.query.mode = mode;
            self.run_find(cx);
        }
    }

    /// Search for the query in the background and show the matches.
    fn run_find(&mut self, cx: &mut Context<Self>) {
        self.find.seq += 1;
        let seq = self.find.seq;
        let query = self.find.query.clone();
        let Some(root) = self.cwd().filter(|_| self.find.active()) else {
            self.find.hits.clear();
            cx.notify();
            return;
        };
        cx.spawn(async move |this, cx| {
            let hits = cx
                .background_executor()
                .spawn(async move { file_search::search(&root, &query) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.find.seq == seq {
                    this.find.hits = hits;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn leave_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match &self.terminal {
            Some(terminal) => terminal.update(cx, |terminal, cx| terminal.focus(window, cx)),
            None => window.focus(&self.chrome_focus, cx),
        }
    }

    fn find_key(
        &mut self,
        field: Field,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let keystroke = &event.keystroke;
        match keystroke.key.as_str() {
            "escape" => {
                // The first press clears the box, the next leaves it.
                let text = self.find.field(field);
                if text.is_empty() {
                    self.leave_find(window, cx);
                } else {
                    text.clear();
                    self.run_find(cx);
                }
            }
            key => {
                if !keystroke.modifiers.control
                    && !keystroke.modifiers.platform
                    && names::edit(self.find.field(field), key, keystroke.key_char.as_deref())
                {
                    self.run_find(cx);
                }
            }
        }
        cx.stop_propagation();
    }

    /// One text box: `lead` before the text, `trail` after it.
    fn text_field(
        &self,
        field: Field,
        placeholder: &'static str,
        lead: Option<&'static str>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let focus = &self.find_focus[field as usize];
        let focused = focus.is_focused(window);
        let text = match field {
            Field::Text => &self.find.query.text,
            Field::Include => &self.find.query.include,
            Field::Exclude => &self.find.query.exclude,
        };
        let focus_on_click = focus.clone();
        // A cross to empty the box, once there is something in it.
        let clear = (!text.is_empty()).then(|| {
            icon_button(("find-clear", field as usize), icon::CLOSE)
                .compact()
                .tooltip("Clear")
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.find.field(field).clear();
                    this.run_find(cx);
                }))
        });
        let input = div()
            .id(("find-field", field as usize))
            .track_focus(focus)
            .h(zpx(size::ROW + 4.))
            .px(zpx(10.))
            .flex()
            .items_center()
            .gap(zpx(8.))
            .rounded(zpx(size::CONTROL_RADIUS))
            .bg(color(theme::APP))
            .border(line())
            .border_color(color(theme::BORDER))
            .cursor_text()
            .on_click(move |_, window, cx| window.focus(&focus_on_click, cx))
            .on_key_down(
                cx.listener(move |this, event, window, cx| this.find_key(field, event, window, cx)),
            )
            .children(lead.map(|path| glyph(path, size::ICON_SMALL, color(theme::MUTED))))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(zpx(size::SMALL))
                    .when(text.is_empty(), |shown| {
                        shown.text_color(color(theme::FAINT)).child(placeholder)
                    })
                    .when(!text.is_empty(), |shown| {
                        shown
                            .text_color(color(theme::TEXT))
                            .child(format!("{text}{}", if focused { "▏" } else { "" }))
                    }),
            )
            .children(clear);
        // The ring eases to the accent as the box takes focus.
        input.with_spring(
            ("find-ring", field as usize),
            SpringAnimation::new(SNAPPY).to(focused),
            |input, phase| {
                input.border_color(mix(color(theme::BORDER), color(theme::ACCENT), phase.0))
            },
        )
    }

    /// A small toggle chip.
    fn chip(
        &self,
        id: &'static str,
        text: &'static str,
        tooltip: &'static str,
        on: bool,
        cx: &mut Context<Self>,
        action: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> impl IntoElement {
        tip(
            div()
                .id(id)
                .h(zpx(28.))
                .px(zpx(12.))
                .flex()
                .items_center()
                .rounded(zpx(size::CONTROL_RADIUS - 2.))
                .cursor_pointer()
                .text_size(zpx(size::META))
                .hover(|chip| chip.bg(color(theme::RAISED)))
                .child(text),
            tooltip,
        )
        .on_click(cx.listener(move |this, _, _, cx| action(this, cx)))
        // Switching fades the fill and the text between lit and quiet.
        .with_spring(
            SharedString::from(format!("{id}-on")),
            SpringAnimation::new(SNAPPY).to(on),
            |chip, phase| {
                chip.bg(mix(color(theme::PANE), lit(), phase.0))
                    .text_color(mix(color(theme::MUTED), color(theme::TEXT), phase.0))
            },
        )
    }

    /// The search box.
    pub(super) fn find_box(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let placeholder = match self.find.query.mode {
            Mode::Names => "Find files by name",
            Mode::Contents => "Find text in files",
        };
        self.text_field(Field::Text, placeholder, Some(icon::SEARCH), window, cx)
    }

    /// The Names/Contents switch.
    pub(super) fn find_modes(&self, cx: &mut Context<Self>) -> Div {
        let mode = self.find.query.mode;
        div()
            .flex()
            .items_center()
            .gap(zpx(6.))
            .child(self.chip(
                "mode-names",
                "Names",
                "Match file and folder names",
                mode == Mode::Names,
                cx,
                |this, cx| this.set_find_mode(Mode::Names, cx),
            ))
            .child(self.chip(
                "mode-contents",
                "Contents",
                "Match text inside files",
                mode == Mode::Contents,
                cx,
                |this, cx| this.set_find_mode(Mode::Contents, cx),
            ))
    }

    /// The button that shows or hides the include and exclude boxes.
    pub(super) fn filters_button(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = self.find.details;
        icon_button("find-filters", icon::FILTER)
            .tooltip("Limit the search to some files")
            .toggled(shown)
            .on_click(cx.listener(|this, _, _, cx| {
                this.find.details = !this.find.details;
                cx.notify();
            }))
    }

    /// The include and exclude boxes, while shown.
    pub(super) fn find_details(&self, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        self.find.details.then(|| {
            div()
                .flex()
                .flex_col()
                .gap(zpx(8.))
                .child(self.text_field(
                    Field::Include,
                    "Only files, e.g. *.rs, src/**",
                    None,
                    window,
                    cx,
                ))
                .child(self.text_field(
                    Field::Exclude,
                    "Skip files, e.g. *.min.js, dist",
                    None,
                    window,
                    cx,
                ))
        })
    }
    /// The matches that replace the tree while text is typed.
    pub(super) fn find_results(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let hits = &self.find.hits;
        if hits.is_empty() {
            return vec![
                div()
                    .px(zpx(16.))
                    .child(meta("no matches"))
                    .into_any_element(),
            ];
        }
        let text = self.find.query.text.trim();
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
            Mode::Names => format!("{}{more} files", hits.len()),
            Mode::Contents => format!("{}{more} results in {} files", hits.len(), files.len()),
        };
        let mut rows = vec![
            div()
                .px(zpx(16.))
                .pb(zpx(4.))
                .child(meta(summary))
                .into_any_element(),
        ];
        for (index, group) in files.into_iter().enumerate() {
            match self.find.query.mode {
                Mode::Names => rows.push(self.name_hit(index, &group[0], text)),
                Mode::Contents => rows.extend(self.content_hits(index, group, text, cx)),
            }
        }
        rows
    }

    fn name_hit(&self, index: usize, hit: &Hit, text: &str) -> AnyElement {
        div()
            .id(("name-hit", index))
            .mx(zpx(6.))
            .px(zpx(10.))
            .h(zpx(size::ROW))
            .flex()
            .items_center()
            .gap(zpx(6.))
            .rounded(zpx(size::CONTROL_RADIUS))
            .text_size(zpx(size::SMALL))
            .hover(|row| row.bg(color(theme::RAISED)))
            .child(glyph(icon::FILE, size::ICON, color(theme::MUTED)))
            .child(marked(&hit.name, text, theme::TEXT))
            .child(folder_label(&hit.folder))
            .into_any_element()
    }

    /// A file's header, with its match count, and its matching lines.
    fn content_hits(
        &self,
        index: usize,
        group: &[Hit],
        text: &str,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let first = &group[0];
        let folded = self.find.folded.contains(&first.path);
        let path = first.path.clone();
        let header = div()
            .id(("file-hit", index))
            .mx(zpx(6.))
            .px(zpx(8.))
            .h(zpx(size::ROW))
            .flex()
            .items_center()
            .gap(zpx(6.))
            .rounded(zpx(size::CONTROL_RADIUS))
            .cursor_pointer()
            .text_size(zpx(size::SMALL))
            .hover(|row| row.bg(color(theme::RAISED)))
            .child(chevron(("fold", index), !folded, color(theme::FAINT)))
            .child(glyph(icon::FILE, size::ICON, color(theme::MUTED)))
            .child(
                div()
                    .flex_none()
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(color(theme::TEXT))
                    .child(first.name.clone()),
            )
            .child(folder_label(&first.folder))
            .child(
                div()
                    .flex_none()
                    .min_w(zpx(20.))
                    .px(zpx(6.))
                    .rounded(zpx(10.))
                    .bg(color(theme::RAISED))
                    .flex()
                    .justify_center()
                    .text_size(zpx(size::META))
                    .font_family(theme::MONO)
                    .text_color(color(theme::MUTED))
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
            Some(
                div()
                    .id(SharedString::from(format!("line-hit-{index}-{at}")))
                    .mx(zpx(6.))
                    .pl(zpx(14.))
                    .pr(zpx(8.))
                    .h(zpx(24.))
                    .flex()
                    .items_center()
                    .gap(zpx(8.))
                    .rounded(zpx(size::CONTROL_RADIUS))
                    .font_family(theme::MONO)
                    .text_size(zpx(size::META))
                    .hover(|row| row.bg(color(theme::RAISED)))
                    .child(
                        div()
                            .w(zpx(34.))
                            .flex_none()
                            .flex()
                            .justify_end()
                            .text_color(color(theme::FAINT))
                            .child(number.to_string()),
                    )
                    .child(marked(line, text, theme::SUBTLE))
                    .into_any_element(),
            )
        }));
        rows
    }
}

/// A folder path after a file name, shown faint and cut short.
fn folder_label(folder: &str) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .truncate()
        .text_color(color(theme::FAINT))
        .child(if folder.is_empty() {
            String::new()
        } else {
            format!("{folder}/")
        })
}

/// `line` with the first occurrence of `text` picked out in the accent.
fn marked(line: &str, text: &str, tint: u32) -> Div {
    let tint: Hsla = color(tint);
    let row = div()
        .flex()
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .whitespace_nowrap()
        .text_color(tint);
    match file_search::highlight(line, text) {
        Some((start, end)) => row
            .child(div().flex_none().child(line[..start].to_owned()))
            .child(
                div()
                    .flex_none()
                    .rounded(zpx(3.))
                    .bg(color(theme::ACCENT).opacity(0.3))
                    .text_color(color(theme::TEXT))
                    .child(line[start..end].to_owned()),
            )
            .child(div().flex_none().child(line[end..].to_owned())),
        None => row.child(div().flex_none().child(line.to_owned())),
    }
}
