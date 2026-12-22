//! A diff in a tab: the uncommitted work or one commit, file by file, inline
//! or side by side. Unchanged stretches fold; changed words are marked.
mod rows;

use super::file::{Place, editor_theme};
use crate::desktop::{
    editor::{
        EditorTheme, Extent, Picture, SCROLLBAR_WIDTH, THUMB_ACTIVE, THUMB_REST, coloured_runs,
    },
    files::badge_tint,
    git::diff::{self, Body, Changes, FileDiff, Kind, Line, Source},
    settings::Settings,
    terminal::{OpenFile, PaneCommand, input::pane_shortcut},
    ui::{
        components::{
            chevron, dismiss_layer, empty, glyph, icon_button, line, menu, menu_item, meta,
            more_menu, skeleton, zpx,
        },
        theme::{
            self, icon, size, space,
            token::{self, Tone},
        },
    },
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
const TOOLBAR_RESERVED: f32 = 420.;

struct ViewAction {
    id: &'static str,
    icon: &'static str,
    item: &'static str,
    on: bool,
    run: fn(&mut DiffView, &mut Context<DiffView>),
}

#[derive(Clone, Copy)]
struct ThumbDrag {
    pointer: f32,
    from: f32,
}

pub(crate) struct DiffView {
    cwd: PathBuf,
    source: Source,
    /// `None` while the first read runs.
    changes: Option<Result<Arc<Changes>, String>>,
    split: bool,
    wrap: bool,
    ignore_whitespace: bool,
    menu: bool,
    thumb_drag: Option<ThumbDrag>,
    thumb_hover: bool,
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
    pub(crate) fn new(
        cwd: PathBuf,
        source: Source,
        settings: &Settings,
        cx: &mut Context<Self>,
    ) -> Self {
        let font = settings.editor_font();
        let mut this = Self {
            cwd,
            source,
            changes: None,
            split: false,
            wrap: false,
            ignore_whitespace: false,
            menu: false,
            thumb_drag: None,
            thumb_hover: false,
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

    pub(crate) fn focused(&self, window: &Window, cx: &App) -> bool {
        self.focus.contains_focused(window, cx)
    }

    /// The row at the top of the view; what was asked for while reading.
    pub(crate) fn place(&self) -> Place {
        let top = self.list.logical_scroll_top();
        self.restore.unwrap_or(Place {
            line: top.item_ix as u32,
            column: 0,
            top: f32::from(top.offset_in_item),
        })
    }

    /// Scroll back to where the tab was left, once the diff is read.
    pub(crate) fn restore(&mut self, place: Place) {
        self.restore = Some(place);
    }

    /// Scroll to a file, now or once the diff is read.
    pub(crate) fn reveal(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.reveal = Some(path);
        if !self.reading {
            self.scroll_to_reveal();
        }
        cx.notify();
    }

    /// Follow the editor font and the theme.
    pub(crate) fn restyle(&mut self, settings: &Settings, cx: &mut Context<Self>) {
        let font = settings.editor_font();
        self.font = (font.family, font.size, font.line_height);
        self.theme = editor_theme();
        self.list.reset(self.rows.len());
        cx.notify();
    }

    /// Read the diff again, in the background.
    pub(crate) fn reload(&mut self, cx: &mut Context<Self>) {
        let (cwd, source, blind) = (
            self.cwd.clone(),
            self.source.clone(),
            self.ignore_whitespace,
        );
        self.reading = true;
        self._read = Some(cx.spawn(async move |this, cx| {
            let read = cx
                .background_executor()
                .spawn(async move { diff::read_plain(&cwd, &source, blind) })
                .await;
            let plain = read.as_ref().ok().cloned();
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
            let Some(mut changes) = plain else {
                return;
            };
            let coloured = cx
                .background_executor()
                .spawn(async move {
                    diff::colour(&mut changes);
                    changes
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.changes = Some(Ok(Arc::new(coloured)));
                cx.notify();
            });
        }));
    }

    pub(crate) fn picture(&self) -> Option<Picture> {
        let bounds = self.list.viewport_bounds();
        if bounds.size.height <= px(0.) {
            return None;
        }
        let files = self.files();
        let look = &self.theme;
        let height = self.font.2;
        let first = self.list.logical_scroll_top().item_ix;
        let shown = (f32::from(bounds.size.height) / height).ceil() as usize;
        let line = |file: usize, at: usize| -> Vec<(String, Hsla)> {
            let Body::Lines(lines) = &files[file].body else {
                return Vec::new();
            };
            let line = &lines[at];
            let (sign, tint) = match line.kind {
                Kind::Added => ("+ ", Tone::Ok.solid()),
                Kind::Removed => ("- ", Tone::Danger.solid()),
                Kind::Same => ("  ", look.muted),
            };
            let number = line
                .new
                .or(line.old)
                .map_or(String::new(), |n| n.to_string());
            let mut runs = vec![
                (
                    format!("{number:>width$} ", width = self.digits),
                    look.muted,
                ),
                (sign.to_owned(), tint),
            ];
            runs.extend(coloured_runs(&line.text, &line.colours, look, TAB));
            runs
        };
        let rows = self
            .rows
            .iter()
            .skip(first)
            .take(shown)
            .map(|row| match *row {
                Row::File(file) => vec![(files[file].name.clone(), look.foreground)],
                Row::Note(_) => Vec::new(),
                Row::Fold { start, end, .. } => {
                    vec![(format!("⋯ {} unchanged lines", end - start), look.muted)]
                }
                Row::Line { file, line: at } => line(file, at),
                Row::Pair { file, left, right } => {
                    right.or(left).map_or_else(Vec::new, |at| line(file, at))
                }
            })
            .collect();
        Some(Picture {
            size: bounds.size,
            rows,
            font_size: self.font.1,
            line_height: height,
            background: token::pane(),
        })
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
        if let Some(command) = pane_shortcut(key, cx) {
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
                    None if matches!(self.source, Source::Range { .. }) => {
                        format!("{count} changed {}", plural(count))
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
            .gap(zpx(space::S10))
            .child(
                div()
                    .truncate()
                    .text_color(token::text_secondary())
                    .child(what),
            )
            .when(added + removed > 0, |bar| bar.child(counts(added, removed)))
    }

    fn toolbar(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let files = self.files();
        let all_folded =
            !files.is_empty() && files.iter().all(|file| self.folded.contains(&file.name));
        div()
            .h(zpx(size::HEADER))
            .flex_none()
            .min_w_0()
            .overflow_hidden()
            .px(zpx(space::S12))
            .flex()
            .items_center()
            .gap(zpx(space::S8))
            .border_b(line())
            .border_color(token::border())
            .text_size(zpx(size::SMALL))
            .child(self.summary())
            .child(self.view_actions(all_folded, window, cx))
            .child({
                let view = cx.entity().downgrade();
                icon_button("diff-reload", icon::REFRESH)
                    .tooltip("Read the diff again")
                    .on_click(move |_, _, cx| {
                        let _ = view.update(cx, |this, cx| this.reload(cx));
                    })
            })
    }

    fn view_action_list(&self, all_folded: bool) -> [ViewAction; 4] {
        [
            ViewAction {
                id: "diff-split",
                icon: icon::SPLIT_RIGHT,
                item: if self.split {
                    "Show inline"
                } else {
                    "Show side by side"
                },
                on: self.split,
                run: |this, cx| this.set_split(!this.split, cx),
            },
            ViewAction {
                id: "diff-wrap",
                icon: icon::WRAP,
                item: if self.wrap {
                    "Stop wrapping lines"
                } else {
                    "Wrap long lines"
                },
                on: self.wrap,
                run: |this, cx| this.set_wrap(!this.wrap, cx),
            },
            ViewAction {
                id: "diff-whitespace",
                icon: icon::HIDE,
                item: if self.ignore_whitespace {
                    "Show whitespace changes"
                } else {
                    "Hide whitespace changes"
                },
                on: self.ignore_whitespace,
                run: |this, cx| this.set_ignore_whitespace(!this.ignore_whitespace, cx),
            },
            ViewAction {
                id: "diff-fold-all",
                icon: icon::COLLAPSE,
                item: if all_folded {
                    "Expand all files"
                } else {
                    "Collapse all files"
                },
                on: all_folded,
                run: |this, cx| this.fold_all(cx),
            },
        ]
    }

    fn view_actions(&self, all_folded: bool, window: &Window, cx: &mut Context<Self>) -> Div {
        let actions = self.view_action_list(all_folded);
        let design = f32::from(zpx(1.).to_pixels(window.rem_size()));
        let room = f32::from(self.list.viewport_bounds().size.width) / design - TOOLBAR_RESERVED;
        let step = size::ROW + space::S2;
        let fits = if actions.len() as f32 * step <= room {
            actions.len()
        } else {
            ((room - step) / step).max(0.) as usize
        };
        let mut actions = Vec::from(actions);
        let hidden = actions.split_off(fits.min(actions.len()));
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(zpx(space::S2))
            .children(actions.into_iter().map(|action| {
                let run = action.run;
                icon_button(action.id, action.icon)
                    .tooltip(action.item)
                    .toggled(action.on)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        run(this, cx);
                        cx.notify();
                    }))
            }))
            .when(!hidden.is_empty(), |row| row.child(self.more(hidden, cx)))
    }
    fn more(&self, actions: Vec<ViewAction>, cx: &mut Context<Self>) -> Div {
        let popup = menu("diff-menu", 268.)
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.menu = false;
                cx.notify();
            }))
            .children(actions.into_iter().map(|action| {
                let run = action.run;
                menu_item(action.id, action.icon, action.item, false).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.menu = false;
                        run(this, cx);
                        cx.notify();
                    },
                ))
            }));
        more_menu(
            "diff-more",
            self.menu,
            cx.listener(|this, _, _, cx| {
                this.menu = !this.menu;
                cx.notify();
            }),
            popup,
        )
    }

    fn scrollbar(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let extent = self.extent();
        let (top, length) = extent.thumb()?;
        let active = self.thumb_hover || self.thumb_drag.is_some();
        let width = if active { THUMB_ACTIVE } else { THUMB_REST };
        Some(
            div()
                .id("diff-scrollbar")
                .absolute()
                .top_0()
                .bottom_0()
                .right_0()
                .w(px(SCROLLBAR_WIDTH))
                .on_hover(cx.listener(|this, hover: &bool, _, cx| {
                    this.thumb_hover = *hover;
                    cx.notify();
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                        let y = f32::from(event.position.y - this.list.viewport_bounds().top());
                        let from = if (top..=top + length).contains(&y) {
                            extent.scroll
                        } else {
                            extent.thumb_jump(y)
                        };
                        this.scroll_to_offset(from);
                        this.thumb_drag = Some(ThumbDrag {
                            pointer: f32::from(event.position.y),
                            from,
                        });
                        cx.stop_propagation();
                        cx.notify();
                    }),
                )
                .child(
                    div()
                        .absolute()
                        .right(px(2.))
                        .top(px(top))
                        .w(px(width))
                        .h(px(length))
                        .rounded(px(width / 2.))
                        .bg(self.theme.muted.opacity(if active { 0.8 } else { 0.5 })),
                ),
        )
    }

    fn drag_thumb(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.thumb_drag else {
            return;
        };
        if event.pressed_button != Some(MouseButton::Left) {
            self.end_thumb_drag(cx);
            return;
        }
        let moved = f32::from(event.position.y) - drag.pointer;
        self.scroll_to_offset(self.extent().thumb_drag(drag.from, moved));
        cx.notify();
    }

    fn extent(&self) -> Extent {
        let top = self.list.logical_scroll_top();
        Extent {
            rows: self.rows.len(),
            row_height: self.font.2,
            viewport: f32::from(self.list.viewport_bounds().size.height),
            scroll: top.item_ix as f32 * self.font.2 + f32::from(top.offset_in_item),
        }
    }

    fn scroll_to_offset(&self, offset: f32) {
        let row = self.font.2.max(1.);
        let item_ix = (offset / row).floor() as usize;
        self.list.scroll_to(ListOffset {
            item_ix,
            offset_in_item: px(offset - item_ix as f32 * row),
        });
    }

    fn end_thumb_drag(&mut self, cx: &mut Context<Self>) {
        if self.thumb_drag.take().is_some() {
            cx.notify();
        }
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
            // The view around it says what it is.
            None if matches!(self.source, Source::Range { .. }) => return None,
            None => ("Uncommitted changes".to_owned(), String::new()),
        };
        Some(
            div()
                .flex_none()
                .px(zpx(space::S16))
                .py(zpx(space::S10))
                .flex()
                .items_center()
                .gap(zpx(space::S12))
                .border_b(line())
                .border_color(token::border())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(zpx(size::BODY))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(token::text())
                        .child(title),
                )
                .child(meta(by).text_color(token::text_faint())),
        )
    }

    fn body(&self, cx: &mut Context<Self>) -> AnyElement {
        match &self.changes {
            None => div()
                .flex_1()
                .px(zpx(space::S16))
                .pt(zpx(space::S14))
                .child(skeleton(
                    "diff-loading",
                    &[0.32, 0.86, 0.7, 0.92, 0.55, 0.8, 0.4, 0.74, 0.63, 0.88],
                    size::META,
                ))
                .into_any_element(),
            Some(Err(error)) => {
                empty(icon::BRANCH, "Cannot read the diff", error.clone()).into_any_element()
            }
            Some(Ok(changes)) if changes.files.is_empty() => {
                empty(icon::BRANCH, "No changes", "Nothing differs here.").into_any_element()
            }
            Some(Ok(_)) => div()
                .id("diff-body")
                .relative()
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
                .children(self.scrollbar(cx))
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
                    .child(div().w(px(1.)).flex_none().bg(token::border()))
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
            .px(zpx(space::S12))
            .flex()
            .items_center()
            .gap(zpx(space::S8))
            .when(index > 0, |head| head.border_t(line()))
            .border_b(line())
            .border_color(token::border())
            .bg(token::raised_soft())
            .cursor_pointer()
            .text_size(zpx(size::SMALL))
            .child(chevron(
                ("diff-file-fold", index),
                open,
                token::text_faint(),
            ))
            .child(crate::desktop::ui::components::file_glyph(
                &diff.path,
                size::ICON_SMALL,
                false,
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(token::text())
                    .child(name),
            )
            .child(meta(diff.badge.letter()).text_color(badge_tint(diff.badge)))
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
            .px(zpx(space::S12))
            .flex()
            .items_center()
            .gap(zpx(space::S8))
            .bg(token::raised_faint())
            .cursor_pointer()
            .hover(|row| row.bg(token::raised()))
            .text_size(zpx(size::META))
            .text_color(token::text_muted())
            .child(glyph(
                icon::CHEVRON_DOWN,
                size::ICON_SMALL,
                token::text_faint(),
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
            return half.bg(pattern_slash(token::border_subtle(), 1., 7.));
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
            Kind::Same => (" ", token::text_faint()),
            Kind::Added => ("+", Tone::Ok.solid()),
            Kind::Removed => ("−", Tone::Danger.solid()),
        };
        div()
            .w(px(self.char_width() * 2.))
            .flex_none()
            .text_color(tint)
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .key_context("DiffView")
            .on_mouse_move(cx.listener(Self::drag_thumb))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.end_thumb_drag(cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.end_thumb_drag(cx)),
            )
            .when(self.menu, |view| {
                view.child(
                    deferred({
                        let view = cx.entity().downgrade();
                        dismiss_layer("diff-menu-backdrop", move |_, cx| {
                            let _ = view.update(cx, |this, cx| {
                                this.menu = false;
                                cx.notify();
                            });
                        })
                    })
                    .with_priority(1),
                )
            })
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
            .on_any_mouse_down(cx.listener(|this, _, window, cx| {
                window.focus(&this.focus, cx);
                cx.emit(PaneCommand::Activate);
            }))
            .bg(token::pane())
            .child(self.toolbar(window, cx))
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
    let (mut colour, mut word) = (0, 0);
    for pair in cuts.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let raw = &source[a..b];
        let piece = if raw.contains('\t') {
            std::borrow::Cow::Owned(raw.replace('\t', TAB))
        } else {
            std::borrow::Cow::Borrowed(raw)
        };
        while colour < line.colours.len() && line.colours[colour].bytes.end <= a {
            colour += 1;
        }
        let token = line
            .colours
            .get(colour)
            .filter(|run| run.bytes.start <= a)
            .map(|run| run.token);
        while word < line.words.len() && line.words[word].end <= a {
            word += 1;
        }
        let changed = line.words.get(word).is_some_and(|word| word.start <= a);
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
    let strength = match (words, crate::desktop::ui::theme::look::light()) {
        (false, _) => 0.11,
        (true, true) => 0.2,
        (true, false) => 0.32,
    };
    match kind {
        Kind::Same => gpui::transparent_black(),
        Kind::Added => Tone::Ok.solid().opacity(strength),
        Kind::Removed => Tone::Danger.solid().opacity(strength),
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
        .px(zpx(space::S16))
        .py(zpx(space::S10))
        .child(meta(text))
        .into_any_element()
}

fn counts(added: usize, removed: usize) -> Div {
    div()
        .flex_none()
        .flex()
        .gap(zpx(space::S6))
        .child(meta(format!("+{added}")).text_color(Tone::Ok.solid()))
        .child(meta(format!("−{removed}")).text_color(Tone::Danger.solid()))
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
pub(crate) fn parse_key(key: &str) -> Option<(&Path, Source)> {
    let rest = key.strip_prefix(KEY)?;
    let (rev, cwd) = rest.split_once(':')?;
    let cwd = Path::new(cwd);
    let is_id = |id: &str| !id.is_empty() && id.chars().all(|ch| ch.is_ascii_hexdigit());
    let source = match (rev, rev.split_once("..")) {
        (UNCOMMITTED, _) => Source::Uncommitted,
        (_, Some((base, head))) if is_id(base) && is_id(head) => Source::Range {
            base: base.to_owned(),
            head: head.to_owned(),
        },
        (id, None) if is_id(id) => Source::Commit(id.to_owned()),
        _ => return None,
    };
    cwd.is_absolute().then_some((cwd, source))
}

/// A diff's pane key: what it compares, then the folder.
pub(crate) fn key(cwd: &Path, source: &Source) -> String {
    let rev = match source {
        Source::Uncommitted => UNCOMMITTED,
        Source::Commit(id) => id,
        Source::Range { base, head } => &format!("{base}..{head}"),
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
        let range = Source::Range {
            base: "abc123".into(),
            head: "def456".into(),
        };
        for source in [Source::Uncommitted, Source::Commit("abc123".into()), range] {
            assert_eq!(parse_key(&key(cwd, &source)), Some((cwd, source)));
        }
        assert_eq!(parse_key("file:/a"), None);
        assert_eq!(parse_key("diff:zz:/a"), None);
        assert_eq!(parse_key("diff:abc..:/a"), None);
        assert_eq!(parse_key("diff:worktree:rel"), None);
    }
}
