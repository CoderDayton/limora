//! Finding files from the Files card: a search box with a Names/Contents
//! switch, Match case / Whole word / Regex switches, and include/exclude
//! filters. While text is typed, matches replace the tree, grouped by file
//! for a contents search.
use super::Shell;
use crate::desktop::{
    OpenFile,
    components::{
        Changed, Input, InputState, SNAPPY, chevron, glyph, icon_button, lit, meta, mix,
        search_option_key, search_toggles, tip, zpx,
    },
    editor::core::search::{Matcher, SearchOptions},
    file_search::{self, Hit, MAX_HITS, Mode, Query},
    theme::{self, color, icon, size},
};
use gpui::{
    AnimationExt, AnyElement, AppContext, Context, Div, Entity, Hsla, InteractiveElement,
    IntoElement, KeyDownEvent, ParentElement, SharedString, SpringAnimation,
    StatefulInteractiveElement, Styled, Subscription, Window, div,
};
use std::{collections::HashSet, path::PathBuf};

/// A text box of the search.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Field {
    Text,
    Include,
    Exclude,
}

/// The search's text boxes, in [`Field`] order.
pub(super) type FindInputs = ([Entity<InputState>; 3], [Subscription; 3]);

#[derive(Default)]
pub(super) struct Find {
    query: Query,
    /// Why the text is not a valid regex.
    error: Option<String>,
    /// The include and exclude boxes are shown.
    pub(super) details: bool,
    hits: Vec<Hit>,
    /// Files whose matches are folded away.
    folded: HashSet<PathBuf>,
    /// Counts searches, so a slow one cannot replace a newer one's matches.
    seq: u64,
    /// The searched files as the last search saw them; see [`file_search::stamp`].
    stamp: Option<u64>,
    /// A check for changed files is under way.
    checking: bool,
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

    /// The text compiled for highlighting matches.
    fn matcher(&self) -> Option<Matcher> {
        file_search::matcher(&self.query).ok().flatten()
    }
}

const FIELDS: [Field; 3] = [Field::Text, Field::Include, Field::Exclude];

/// The search's boxes, each searching again as it changes.
pub(super) fn find_inputs(window: &mut Window, cx: &mut Context<Shell>) -> FindInputs {
    let placeholders = [
        placeholder(Mode::default()),
        "Only files, e.g. *.rs, src/**",
        "Skip files, e.g. *.min.js, dist",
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
        Mode::Names => "Find files by name",
        Mode::Contents => "Find text in files",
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

    /// Search for the query in the background and show the matches.
    fn run_find(&mut self, cx: &mut Context<Self>) {
        self.find.error = file_search::matcher(&self.find.query).err();
        self.find.seq += 1;
        // The old stamp is another query's; no recheck until this one lands.
        self.find.stamp = None;
        let seq = self.find.seq;
        let query = self.find.query.clone();
        let Some(root) = self.cwd().filter(|_| self.find.active()) else {
            self.find.hits.clear();
            cx.notify();
            return;
        };
        cx.spawn(async move |this, cx| {
            let (hits, stamp) = cx
                .background_executor()
                .spawn(async move {
                    // Stamped first: a file written during the search shows
                    // as changed at the next check.
                    let stamp = file_search::stamp(&root, &query);
                    (file_search::search(&root, &query), stamp)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.find.seq == seq {
                    this.find.hits = hits;
                    this.find.stamp = Some(stamp);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Search again when a file the search covers was added, removed or
    /// written since it ran. Called with each workspace refresh.
    pub(super) fn recheck_find(&mut self, cx: &mut Context<Self>) {
        // Only while the search is on screen; a stale one rechecks when shown.
        let shown = self.sidebar && self.files_view == super::files::FilesView::Files;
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
                .spawn(async move { file_search::stamp(&root, &query) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.find.checking = false;
                if this.find.seq == seq && now != seen {
                    this.run_find(cx);
                }
            });
        })
        .detach();
    }

    fn leave_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_pane(window, cx);
    }

    /// The keys the boxes leave alone: Escape and the switches.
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
        } else {
            return;
        }
        cx.stop_propagation();
    }

    /// One of the search's boxes.
    fn text_field(&self, field: Field, cx: &mut Context<Self>) -> Input {
        let view = cx.entity().downgrade();
        Input::new(&self.find_inputs.0[field as usize])
            .cleanable()
            .h(zpx(size::ROW + 4.))
            .on_key_down(move |event, window, cx| {
                let _ = view.update(cx, |this, cx| this.find_key(field, event, window, cx));
            })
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
                .px(zpx(10.))
                .flex_none()
                .whitespace_nowrap()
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
    pub(super) fn find_box(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity().downgrade();
        let toggles = search_toggles(
            "files-option",
            self.find.query.options,
            move |options, _, cx| {
                let _ = view.update(cx, |this, cx| this.set_find_options(options, cx));
            },
        );
        self.text_field(Field::Text, cx)
            .invalid(self.find.error.is_some())
            .prefix(glyph(icon::FUNNEL, size::ICON_SMALL, color(theme::MUTED)))
            .suffix(toggles)
    }

    /// The Names/Contents switch.
    pub(super) fn find_modes(&self, cx: &mut Context<Self>) -> Div {
        let mode = self.find.query.mode;
        div()
            .flex()
            .items_center()
            .gap(zpx(2.))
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
    pub(super) fn find_details(&self, cx: &mut Context<Self>) -> Option<Div> {
        self.find.details.then(|| {
            div()
                .flex()
                .flex_col()
                .gap(zpx(8.))
                .child(self.text_field(Field::Include, cx))
                .child(self.text_field(Field::Exclude, cx))
        })
    }
    /// The matches that replace the tree while text is typed.
    pub(super) fn find_results(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let hits = &self.find.hits;
        if let Some(error) = &self.find.error {
            return vec![
                div()
                    .px(zpx(16.))
                    .child(meta(format!("invalid regex: {error}")).text_color(color(theme::DANGER)))
                    .into_any_element(),
            ];
        }
        if hits.is_empty() {
            return vec![
                div()
                    .px(zpx(16.))
                    .child(meta("no matches"))
                    .into_any_element(),
            ];
        }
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
                Mode::Names => rows.push(self.name_hit(index, &group[0], text, cx)),
                Mode::Contents => rows.extend(self.content_hits(index, group, text, cx)),
            }
        }
        rows
    }

    fn name_hit(
        &self,
        index: usize,
        hit: &Hit,
        text: Option<&Matcher>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let link = hit_link(hit);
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
            .child(crate::desktop::components::file_glyph(
                &hit.path,
                size::ICON,
                false,
            ))
            .child(marked(&hit.name, text, theme::TEXT))
            .child(folder_label(&hit.folder))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, window, cx| {
                this.edit_file(link.clone(), window, cx);
            }))
            .into_any_element()
    }

    /// A file's header, with its match count, and its matching lines.
    fn content_hits(
        &self,
        index: usize,
        group: &[Hit],
        text: Option<&Matcher>,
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
            .child(crate::desktop::components::file_glyph(
                &first.path,
                size::ICON,
                false,
            ))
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
            let link = hit_link(hit);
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
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.edit_file(link.clone(), window, cx);
                    }))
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

/// `line` with the first match of `text` picked out in the accent.
fn marked(line: &str, text: Option<&Matcher>, tint: u32) -> Div {
    let tint: Hsla = color(tint);
    let row = div()
        .flex()
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .whitespace_nowrap()
        .text_color(tint);
    match text.and_then(|text| file_search::highlight(line, text)) {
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

/// Open the original match, whose columns do not include snippet trimming.
fn hit_link(hit: &Hit) -> OpenFile {
    OpenFile {
        path: hit.path.clone(),
        line: hit.line.as_ref().map(|(number, _)| *number as u32),
        column: hit.columns.as_ref().map(|columns| columns.start),
        end_column: hit.columns.as_ref().map(|columns| columns.end),
    }
}
