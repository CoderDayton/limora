//! A diff in a tab: the uncommitted work or one commit, file by file, inline
//! or side by side. Unchanged stretches fold; changed words are marked.
mod rows;

use super::{
    OpenFile, PaneCommand,
    components::{chevron, empty, glyph, icon_button, line, meta, zpx},
    editor::EditorTheme,
    file_view::{Place, editor_theme},
    git_diff::{self, Body, Changes, FileDiff, Kind, Line, Source},
    input::{close_pane, cycle_pane, pane_command, zoom_command},
    settings::Settings,
    theme::{self, color, icon, size},
    workspace::Badge,
};
use gpui::{prelude::*, *};
use rows::{Row, Shape};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::Arc,
};

/// Rows drawn past the edges, so scrolling never shows a gap.
const OVERDRAW: f32 = 400.;
/// Spaces a tab shows as.
const TAB: &str = "    ";

pub(super) struct DiffView {
    cwd: PathBuf,
    source: Source,
    /// `None` while the first read runs.
    changes: Option<Result<Arc<Changes>, String>>,
    split: bool,
    wrap: bool,
    ignore_whitespace: bool,
    /// Files folded to their header, and folds opened, by file name so they
    /// survive a reload.
    folded: HashSet<String>,
    opened: HashSet<(String, usize)>,
    rows: Vec<Row>,
    list: ListState,
    /// How far long lines are scrolled left, when not wrapping.
    scroll_x: f32,
    /// The longest line, in characters, and the widest line number.
    widest: usize,
    digits: usize,
    /// The file to scroll to once read.
    reveal: Option<PathBuf>,
    /// Where the tab was left, scrolled to once read.
    restore: Option<Place>,
    /// A read is running: rows shown now are about to be replaced.
    reading: bool,
    focus: FocusHandle,
    font: (String, f32, f32),
    theme: EditorTheme,
    _read: Option<Task<()>>,
}

impl EventEmitter<PaneCommand> for DiffView {}
impl EventEmitter<OpenFile> for DiffView {}

impl DiffView {
    pub(super) fn new(
        cwd: PathBuf,
        source: Source,
        settings: &Settings,
        cx: &mut Context<Self>,
    ) -> Self {
        let font = settings.terminal_font();
        let mut this = Self {
            cwd,
            source,
            changes: None,
            split: false,
            wrap: false,
            ignore_whitespace: false,
            folded: HashSet::new(),
            opened: HashSet::new(),
            rows: Vec::new(),
            list: ListState::new(0, ListAlignment::Top, px(OVERDRAW)),
            scroll_x: 0.,
            widest: 0,
            digits: 1,
            reveal: None,
            restore: None,
            reading: false,
            focus: cx.focus_handle(),
            font: (font.family, font.size, font.line_height),
            theme: editor_theme(),
            _read: None,
        };
        this.reload(cx);
        this
    }

    pub(super) fn focused(&self, window: &Window, cx: &App) -> bool {
        self.focus.contains_focused(window, cx)
    }

    /// The row at the top of the view; what was asked for while reading.
    pub(super) fn place(&self) -> Place {
        let top = self.list.logical_scroll_top();
        self.restore.unwrap_or(Place {
            line: top.item_ix as u32,
            column: 0,
            top: f32::from(top.offset_in_item),
        })
    }

    /// Scroll back to where the tab was left, once the diff is read.
    pub(super) fn restore(&mut self, place: Place) {
        self.restore = Some(place);
    }

    /// Scroll to a file, now or once the diff is read.
    pub(super) fn reveal(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.reveal = Some(path);
        if !self.reading {
            self.scroll_to_reveal();
        }
        cx.notify();
    }

    /// Follow the terminal font and the theme.
    pub(super) fn restyle(&mut self, settings: &Settings, cx: &mut Context<Self>) {
        let font = settings.terminal_font();
        self.font = (font.family, font.size, font.line_height);
        self.theme = editor_theme();
        self.list.reset(self.rows.len());
        cx.notify();
    }

    /// Read the diff again, in the background.
    pub(super) fn reload(&mut self, cx: &mut Context<Self>) {
        let (cwd, source, blind) = (
            self.cwd.clone(),
            self.source.clone(),
            self.ignore_whitespace,
        );
        self.reading = true;
        self._read = Some(cx.spawn(async move |this, cx| {
            let read = cx
                .background_executor()
                .spawn(async move { git_diff::read(&cwd, &source, blind) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(changes) = &read {
                    (this.widest, this.digits) = measure(changes);
                }
                this.changes = Some(read.map(Arc::new));
                this.reading = false;
                this.relayout(cx);
                // A read with no rows keeps the place for the next one.
                if !this.rows.is_empty()
                    && let Some(place) = this.restore.take()
                {
                    this.list.scroll_to(ListOffset {
                        item_ix: (place.line as usize).min(this.rows.len() - 1),
                        offset_in_item: px(place.top.max(0.)),
                    });
                }
                this.scroll_to_reveal();
                // A file the diff lacks is not waited for past this read.
                this.reveal = None;
            });
        }));
    }

    fn files(&self) -> &[FileDiff] {
        match &self.changes {
            Some(Ok(changes)) => &changes.files,
            _ => &[],
        }
    }

    /// Lay the rows out again, replacing only those that changed.
    fn relayout(&mut self, cx: &mut Context<Self>) {
        let files = self.files();
        let index = |name: &str| files.iter().position(|file| file.name == name);
        let folded = self.folded.iter().filter_map(|name| index(name)).collect();
        let opened = self
            .opened
            .iter()
            .filter_map(|(name, start)| Some((index(name)?, *start)))
            .collect();
        let shape = Shape {
            split: self.split,
            folded: &folded,
            opened: &opened,
        };
        let rows = rows::rows(files, &shape);
        let (range, count) = rows::changed(&self.rows, &rows);
        self.list.splice(range, count);
        self.rows = rows;
        cx.notify();
    }

    fn scroll_to_reveal(&mut self) {
        let Some(path) = &self.reveal else {
            return;
        };
        let Some(file) = self.files().iter().position(|file| &file.path == path) else {
            return;
        };
        if let Some(item_ix) = self.rows.iter().position(|row| *row == Row::File(file)) {
            self.list.scroll_to(ListOffset {
                item_ix,
                offset_in_item: px(0.),
            });
            self.reveal = None;
        }
    }

    fn toggle_file(&mut self, file: usize, cx: &mut Context<Self>) {
        let Some(name) = self.files().get(file).map(|file| file.name.clone()) else {
            return;
        };
        if !self.folded.remove(&name) {
            self.folded.insert(name);
        }
        self.relayout(cx);
    }

    fn open_fold(&mut self, file: usize, start: usize, cx: &mut Context<Self>) {
        if let Some(name) = self.files().get(file).map(|file| file.name.clone()) {
            self.opened.insert((name, start));
            self.relayout(cx);
        }
    }

    fn fold_all(&mut self, cx: &mut Context<Self>) {
        let names: HashSet<String> = self.files().iter().map(|file| file.name.clone()).collect();
        self.folded = if self.folded.is_superset(&names) {
            HashSet::new()
        } else {
            names
        };
        self.relayout(cx);
    }

    /// Switch inline and side by side, keeping the top line in view.
    fn set_split(&mut self, split: bool, cx: &mut Context<Self>) {
        let top = self.list.logical_scroll_top();
        let anchor = self.rows.get(top.item_ix).map(|row| row.anchor());
        self.split = split;
        self.relayout(cx);
        let found = anchor.and_then(|anchor| self.rows.iter().position(|row| row.shows(anchor)));
        if let Some(item_ix) = found {
            self.list.scroll_to(ListOffset {
                item_ix,
                offset_in_item: px(0.),
            });
        }
    }

    fn set_wrap(&mut self, wrap: bool, cx: &mut Context<Self>) {
        self.wrap = wrap;
        self.scroll_x = 0.;
        // Heights change: measure every row again.
        self.list.reset(self.rows.len());
        cx.notify();
    }

    fn set_ignore_whitespace(&mut self, ignore: bool, cx: &mut Context<Self>) {
        self.ignore_whitespace = ignore;
        self.reload(cx);
        cx.notify();
    }

    fn open_file(&mut self, path: PathBuf, line: Option<u32>, cx: &mut Context<Self>) {
        cx.emit(OpenFile {
            path,
            line,
            column: None,
            end_column: None,
        });
    }

    /// Workspace shortcuts, as a file tab takes them.
    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        let command = if let Some(close) = close_pane(key, cx) {
            Some(close)
        } else if key.modifiers.control && key.modifiers.shift {
            pane_command(&key.key)
        } else if key.modifiers.control && !key.modifiers.alt && key.key == "tab" {
            Some(PaneCommand::CycleTab(1))
        } else {
            cycle_pane(key).or_else(|| zoom_command(key))
        };
        if let Some(command) = command {
            cx.emit(command);
            cx.stop_propagation();
        }
    }

    /// Sideways scrolling for long lines: a sideways swipe, or Shift with
    /// the wheel.
    fn scroll_sideways(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.wrap {
            return;
        }
        let delta = event.delta.pixel_delta(px(self.font.2));
        let dx = if event.modifiers.shift && delta.x == px(0.) {
            delta.y
        } else {
            delta.x
        };
        if dx == px(0.) {
            return;
        }
        let max = self.widest as f32 * self.char_width();
        self.scroll_x = (self.scroll_x - f32::from(dx)).clamp(0., max);
        cx.notify();
    }

    fn char_width(&self) -> f32 {
        self.font.1 * 0.6
    }

    /// How many files changed, where, and the lines added and removed.
    fn summary(&self) -> Div {
        let files = self.files();
        let (added, removed) = files
            .iter()
            .fold((0, 0), |(a, r), file| (a + file.added, r + file.removed));
        let what = match &self.changes {
            Some(Ok(changes)) => {
                let count = files.len() + changes.more;
                match &changes.commit {
                    Some(commit) => {
                        format!("{count} changed {} in {}", plural(count), commit.short)
                    }
                    None => format!("{count} uncommitted {}", plural(count)),
                }
            }
            _ => String::new(),
        };
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(zpx(10.))
            .child(
                div()
                    .truncate()
                    .text_color(color(theme::SUBTLE))
                    .child(what),
            )
            .when(added + removed > 0, |bar| bar.child(counts(added, removed)))
    }

    fn toolbar(&self, cx: &mut Context<Self>) -> Div {
        let files = self.files();
        let all_folded =
            !files.is_empty() && files.iter().all(|file| self.folded.contains(&file.name));
        div()
            .h(zpx(size::HEADER))
            .flex_none()
            .px(zpx(12.))
            .flex()
            .items_center()
            .gap(zpx(8.))
            .border_b(line())
            .border_color(color(theme::BORDER))
            .text_size(zpx(size::SMALL))
            .child(self.summary())
            .child(
                pill(
                    "diff-fold-all",
                    if all_folded {
                        "Expand all"
                    } else {
                        "Collapse all"
                    },
                    false,
                )
                .on_click(cx.listener(|this, _, _, cx| this.fold_all(cx))),
            )
            .child(
                pill(
                    "diff-split",
                    if self.split { "Inline" } else { "Side by side" },
                    false,
                )
                .on_click(cx.listener(|this, _, _, cx| this.set_split(!this.split, cx))),
            )
            .child(
                pill("diff-wrap", "Wrap", self.wrap)
                    .on_click(cx.listener(|this, _, _, cx| this.set_wrap(!this.wrap, cx))),
            )
            .child(
                pill("diff-whitespace", "Hide whitespace", self.ignore_whitespace).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.set_ignore_whitespace(!this.ignore_whitespace, cx)
                    }),
                ),
            )
            .child({
                let view = cx.entity().downgrade();
                icon_button("diff-reload", icon::REFRESH)
                    .tooltip("Read the diff again")
                    .on_click(move |_, _, cx| {
                        let _ = view.update(cx, |this, cx| this.reload(cx));
                    })
            })
    }

    /// The commit's summary, or what the uncommitted diff covers.
    fn title(&self) -> Option<Div> {
        let Some(Ok(changes)) = &self.changes else {
            return None;
        };
        let (title, by) = match &changes.commit {
            Some(commit) => (
                commit.summary.clone(),
                format!("{} · {}", commit.short, commit.author),
            ),
            None => ("Uncommitted changes".to_owned(), String::new()),
        };
        Some(
            div()
                .flex_none()
                .px(zpx(16.))
                .py(zpx(10.))
                .flex()
                .items_center()
                .gap(zpx(12.))
                .border_b(line())
                .border_color(color(theme::BORDER))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(zpx(size::BODY))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(color(theme::TEXT))
                        .child(title),
                )
                .child(meta(by).text_color(color(theme::FAINT))),
        )
    }

    fn body(&self, cx: &mut Context<Self>) -> AnyElement {
        match &self.changes {
            None => div().flex_1().into_any_element(),
            Some(Err(error)) => {
                empty(icon::BRANCH, "Cannot read the diff", error.clone()).into_any_element()
            }
            Some(Ok(changes)) if changes.files.is_empty() => {
                empty(icon::BRANCH, "No changes", "Nothing differs here.").into_any_element()
            }
            Some(Ok(_)) => div()
                .id("diff-body")
                .flex_1()
                .min_h_0()
                .on_scroll(cx.listener(Self::scroll_sideways))
                .child(
                    list(
                        self.list.clone(),
                        cx.processor(|this, index, window, cx| this.row(index, window, cx)),
                    )
                    .size_full(),
                )
                .into_any_element(),
        }
    }

    fn row(&mut self, index: usize, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(row) = self.rows.get(index).copied() else {
            return div().into_any_element();
        };
        let Some(Ok(changes)) = self.changes.clone() else {
            return div().into_any_element();
        };
        let files = &changes.files;
        match row {
            Row::File(file) => self.file_header(index, file, &files[file], cx),
            Row::Note(file) => note(&files[file]),
            Row::Fold { file, start, end } => self.fold(index, file, start, end, cx),
            Row::Line { file, line } => {
                let Body::Lines(lines) = &files[file].body else {
                    return div().into_any_element();
                };
                self.inline_line(&lines[line])
            }
            Row::Pair { file, left, right } => {
                let Body::Lines(lines) = &files[file].body else {
                    return div().into_any_element();
                };
                let side = |at: Option<usize>, old: bool| self.half(at.map(|at| &lines[at]), old);
                div()
                    .flex()
                    .w_full()
                    .child(side(left, true))
                    .child(div().w(px(1.)).flex_none().bg(color(theme::BORDER)))
                    .child(side(right, false))
                    .into_any_element()
            }
        }
        .into_any_element()
    }

    fn file_header(
        &self,
        index: usize,
        file: usize,
        diff: &FileDiff,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = !self.folded.contains(&diff.name);
        let name = match &diff.renamed_from {
            Some(old) => format!("{old} → {}", diff.name),
            None => diff.name.clone(),
        };
        let path = diff.path.clone();
        let view = cx.entity().downgrade();
        div()
            .id(("diff-file", index))
            .w_full()
            .h(zpx(size::ROW + 8.))
            .font_family(theme::look::font())
            .px(zpx(12.))
            .flex()
            .items_center()
            .gap(zpx(8.))
            .when(index > 0, |head| head.border_t(line()))
            .border_b(line())
            .border_color(color(theme::BORDER))
            .bg(color(theme::RAISED).opacity(0.55))
            .cursor_pointer()
            .text_size(zpx(size::SMALL))
            .child(chevron(
                ("diff-file-fold", index),
                open,
                color(theme::FAINT),
            ))
            .child(crate::desktop::components::file_glyph(
                &diff.path,
                size::ICON_SMALL,
                false,
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(color(theme::TEXT))
                    .child(name),
            )
            .child(
                meta(diff.badge.letter()).text_color(color(super::shell::badge_tint(diff.badge))),
            )
            .child(counts(diff.added, diff.removed))
            .when(diff.badge != Badge::Deleted, |head| {
                head.child(
                    icon_button(("diff-open", index), icon::OPEN)
                        .tooltip("Open the file")
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            let path = path.clone();
                            let _ = view.update(cx, |this, cx| this.open_file(path, None, cx));
                        }),
                )
            })
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_file(file, cx)))
            .into_any_element()
    }

    fn fold(
        &self,
        index: usize,
        file: usize,
        start: usize,
        end: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let count = end - start;
        div()
            .id(("diff-fold", index))
            .w_full()
            .h(px(self.font.2 + 8.))
            .font_family(theme::look::font())
            .px(zpx(12.))
            .flex()
            .items_center()
            .gap(zpx(8.))
            .bg(color(theme::RAISED).opacity(0.35))
            .cursor_pointer()
            .hover(|row| row.bg(color(theme::RAISED)))
            .text_size(zpx(size::META))
            .text_color(color(theme::MUTED))
            .child(glyph(
                icon::CHEVRON_DOWN,
                size::ICON_SMALL,
                color(theme::FAINT),
            ))
            .child(format!(
                "{count} hidden {}",
                if count == 1 { "line" } else { "lines" }
            ))
            .on_click(cx.listener(move |this, _, _, cx| this.open_fold(file, start, cx)))
            .into_any_element()
    }

    fn inline_line(&self, line: &Line) -> AnyElement {
        div()
            .flex()
            .w_full()
            .min_h(px(self.font.2))
            .bg(tint(line.kind, false))
            .child(self.number(line.old))
            .child(self.number(line.new))
            .child(self.sign(line.kind))
            .child(self.code(line))
            .into_any_element()
    }

    /// One side of a pair; filler when that side has no line.
    fn half(&self, line: Option<&Line>, old: bool) -> Div {
        let half = div().flex_1().min_w_0().flex().min_h(px(self.font.2));
        let Some(line) = line else {
            return half.bg(pattern_slash(color(theme::BORDER).opacity(0.6), 1., 7.));
        };
        half.bg(tint(line.kind, false))
            .child(self.number(if old { line.old } else { line.new }))
            .child(self.sign(line.kind))
            .child(self.code(line))
    }

    fn number(&self, number: Option<u32>) -> Div {
        div()
            .w(px(self.digits as f32 * self.char_width() + 16.))
            .flex_none()
            .pr(px(8.))
            .flex()
            .justify_end()
            .text_color(self.theme.muted)
            .children(number.map(|number| number.to_string()))
    }

    fn sign(&self, kind: Kind) -> Div {
        let (sign, tint) = match kind {
            Kind::Same => (" ", theme::FAINT),
            Kind::Added => ("+", theme::OK),
            Kind::Removed => ("−", theme::DANGER),
        };
        div()
            .w(px(self.char_width() * 2.))
            .flex_none()
            .text_color(color(tint))
            .child(sign)
    }

    fn code(&self, line: &Line) -> Div {
        let (text, runs) = styled(line, &self.theme, font(self.font.0.clone()));
        let text = StyledText::new(text).with_runs(runs);
        let body = div().min_w_0().pr(px(12.));
        div()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .relative()
            .child(if self.wrap {
                body.child(text)
            } else {
                body.whitespace_nowrap()
                    .left(px(-self.scroll_x))
                    .child(text)
            })
    }
}

impl Focusable for DiffView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for DiffView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .key_context("DiffView")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
            .on_any_mouse_down(cx.listener(|this, _, window, cx| {
                window.focus(&this.focus, cx);
                cx.emit(PaneCommand::Activate);
            }))
            .bg(color(theme::PANE))
            .child(self.toolbar(cx))
            .children(self.title())
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .font_family(self.font.0.clone())
                    .text_size(px(self.font.1))
                    .line_height(px(self.font.2))
                    .child(self.body(cx)),
            )
    }
}

/// The line's text with tabs as spaces, in runs of syntax colour, changed
/// words lit behind.
fn styled(line: &Line, theme: &EditorTheme, font: Font) -> (SharedString, Vec<TextRun>) {
    let source = line.text.as_str();
    let mut cuts = vec![0, source.len()];
    for run in &line.colours {
        cuts.extend([run.bytes.start, run.bytes.end]);
    }
    for word in &line.words {
        cuts.extend([word.start, word.end]);
    }
    cuts.retain(|&cut| cut <= source.len() && source.is_char_boundary(cut));
    cuts.sort_unstable();
    cuts.dedup();
    let lit = tint(line.kind, true);
    let mut text = String::with_capacity(source.len());
    let mut runs = Vec::new();
    for pair in cuts.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let piece = source[a..b].replace('\t', TAB);
        let token = line
            .colours
            .iter()
            .find(|run| run.bytes.start <= a && a < run.bytes.end)
            .map(|run| run.token);
        let changed = line
            .words
            .iter()
            .any(|word| word.start <= a && a < word.end);
        runs.push(TextRun {
            len: piece.len(),
            font: crate::desktop::editor::token_font(&font, token),
            color: token.map_or(theme.foreground, |token| theme.token(token)),
            background_color: changed.then_some(lit),
            underline: None,
            strikethrough: None,
        });
        text.push_str(&piece);
    }
    if text.is_empty() {
        // An empty line still takes its height.
        text.push(' ');
        runs.push(TextRun {
            len: 1,
            font,
            color: theme.foreground,
            background_color: None,
            underline: None,
            strikethrough: None,
        });
    }
    (text.into(), runs)
}

/// A line's background, or its changed words' when `words`.
fn tint(kind: Kind, words: bool) -> Hsla {
    let strength = if words { 0.32 } else { 0.11 };
    match kind {
        Kind::Same => gpui::transparent_black(),
        Kind::Added => color(theme::OK).opacity(strength),
        Kind::Removed => color(theme::DANGER).opacity(strength),
    }
}

fn note(file: &FileDiff) -> AnyElement {
    let text = match &file.body {
        Body::Binary => "Binary file",
        Body::TooLarge => "Too large to show",
        Body::Lines(_) if file.renamed_from.is_some() => "Renamed, no text changes",
        Body::Lines(_) => "Only whitespace changed",
    };
    div()
        .w_full()
        .px(zpx(16.))
        .py(zpx(10.))
        .child(meta(text))
        .into_any_element()
}

fn counts(added: usize, removed: usize) -> Div {
    div()
        .flex_none()
        .flex()
        .gap(zpx(6.))
        .child(meta(format!("+{added}")).text_color(color(theme::OK)))
        .child(meta(format!("−{removed}")).text_color(color(theme::DANGER)))
}

/// A toolbar button with a word on it, lit while what it controls is on.
pub(super) fn pill(id: &'static str, text: &'static str, on: bool) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .h(zpx(size::ROW - 4.))
        .px(zpx(10.))
        .flex()
        .items_center()
        .rounded(zpx(size::CONTROL_RADIUS))
        .border(line())
        .border_color(color(if on { theme::ACCENT } else { theme::BORDER }))
        .when(on, |pill| pill.bg(color(theme::SELECTION)))
        .text_color(color(if on { theme::TEXT } else { theme::SUBTLE }))
        .cursor_pointer()
        .hover(|pill| pill.bg(color(theme::RAISED)))
        .child(text)
}

fn plural(count: usize) -> &'static str {
    if count == 1 { "file" } else { "files" }
}

/// The longest line in characters, tabs as spaces, and the most digits a
/// line number has.
fn measure(changes: &Changes) -> (usize, usize) {
    let mut widest = 0;
    let mut highest = 1;
    for file in &changes.files {
        if let Body::Lines(lines) = &file.body {
            for line in lines {
                let tabs = line.text.matches('\t').count();
                widest = widest.max(line.text.chars().count() + tabs * (TAB.len() - 1));
                highest = highest
                    .max(line.old.unwrap_or(0))
                    .max(line.new.unwrap_or(0));
            }
        }
    }
    (widest, highest.to_string().len())
}

/// The path a diff pane key names a repository by, and what it compares.
pub(super) fn parse_key(key: &str) -> Option<(&Path, Source)> {
    let rest = key.strip_prefix(KEY)?;
    let (rev, cwd) = rest.split_once(':')?;
    let cwd = Path::new(cwd);
    let source = match rev {
        UNCOMMITTED => Source::Uncommitted,
        id if !id.is_empty() && id.chars().all(|ch| ch.is_ascii_hexdigit()) => {
            Source::Commit(id.to_owned())
        }
        _ => return None,
    };
    cwd.is_absolute().then_some((cwd, source))
}

/// A diff's pane key: what it compares, then the folder.
pub(super) fn key(cwd: &Path, source: &Source) -> String {
    let rev = match source {
        Source::Uncommitted => UNCOMMITTED,
        Source::Commit(id) => id,
    };
    format!("{KEY}{rev}:{}", cwd.display())
}

const KEY: &str = "diff:";
const UNCOMMITTED: &str = "worktree";

#[cfg(test)]
mod tests {
    use super::{Path, Source, key, parse_key};

    #[test]
    fn keys_round_trip_and_reject_what_is_not_a_diff() {
        let cwd = Path::new("/home/me/a:b");
        for source in [Source::Uncommitted, Source::Commit("abc123".into())] {
            assert_eq!(parse_key(&key(cwd, &source)), Some((cwd, source)));
        }
        assert_eq!(parse_key("file:/a"), None);
        assert_eq!(parse_key("diff:zz:/a"), None);
        assert_eq!(parse_key("diff:worktree:rel"), None);
    }
}
