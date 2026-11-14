//! The Files card: the session's directory as an expandable tree.
use super::{Shell, format::folder_name, window_chrome::drag_region};
use crate::desktop::{
    components::{
        SNAPPY, card_header, chevron, glyph, icon_button, line, menu, menu_item, meta, mix, panel,
        tip, zpx,
    },
    file_drag::DraggedFile,
    git_diff::Source,
    theme::{self, color, icon, size},
    workspace::{Badge, Entry},
};
use gpui::{
    AnimationExt, AnyElement, Context, Div, InteractiveElement, IntoElement, ParentElement,
    SpringAnimation, StatefulInteractiveElement, Styled, Window, deferred, div,
    prelude::FluentBuilder,
};

/// Narrower than this, the Files toolbar's buttons fold into a ⋯ menu.
const TOOLS_INLINE: f32 = 300.;
/// The ⋯ menu's width.
const MENU_WIDTH: f32 = 240.;

/// The colour of a file's git letter.
pub(in crate::desktop) fn badge_tint(badge: Badge) -> u32 {
    match badge {
        Badge::Modified => theme::WARM,
        Badge::Added | Badge::Untracked => theme::OK,
        Badge::Deleted | Badge::Conflicted => theme::DANGER,
    }
}

/// What the Files card lists.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum FilesView {
    /// The folder's tree, with search.
    #[default]
    Files,
    /// The files git reports as changed.
    Changes,
}

impl Shell {
    /// Save how far the tree is scrolled for the folder it shows.
    pub(super) fn remember_files_scroll(&mut self) {
        let Some(folder) = self.files_scrolled_for.clone() else {
            return;
        };
        let offset = self.files_scroll.0.borrow().base_handle.offset();
        let y = -(offset.y / self.files_rem.get()) * theme::zoom::BASE;
        if y >= 1. {
            self.files_offsets.insert(folder, y);
        } else {
            self.files_offsets.remove(&folder);
        }
    }

    /// When the tree moves to another folder, keep the old one's scroll and
    /// bring back the new one's.
    pub(super) fn follow_files_folder(&mut self) {
        let cwd = self.snapshot.cwd.clone();
        if cwd == self.files_scrolled_for || self.snapshot.files.is_empty() {
            return;
        }
        self.remember_files_scroll();
        let saved = cwd.as_ref().and_then(|cwd| self.files_offsets.get(cwd));
        self.files_pending.set(Some(saved.copied().unwrap_or(0.)));
        self.files_scrolled_for = cwd;
    }

    /// Fold every open folder under the shown one; other projects keep theirs.
    fn collapse_all(&mut self, cx: &mut Context<Self>) {
        match self.cwd() {
            Some(cwd) => self.expanded.retain(|path| !path.starts_with(&cwd)),
            None => self.expanded.clear(),
        }
        self.refresh(cx);
    }

    pub(super) fn files_card(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _bench = crate::desktop::bench::render(crate::desktop::bench::View::Files);
        let changes = self.files_view == FilesView::Changes;
        let searching = !changes && self.find.active();
        let tree = !changes && !searching;
        if tree {
            let rem = window.rem_size();
            self.files_rem.set(rem);
            // Laid out with this frame's rows, so it is not clamped to an
            // empty list.
            if let Some(y) = self.files_pending.take() {
                let y = rem * (y / theme::zoom::BASE);
                self.files_scroll
                    .0
                    .borrow()
                    .base_handle
                    .set_offset(gpui::point(gpui::px(0.), -y));
            }
        }
        let rows: Vec<AnyElement> = if changes {
            self.uncommitted(cx)
        } else if searching {
            self.find_results(cx)
        } else {
            Vec::new()
        };
        let shown = if tree { self.shown_files() } else { Vec::new() };
        let count = shown.len();
        let tree_list = gpui::uniform_list(
            "file-tree-rows",
            count,
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                range
                    .filter_map(|at| shown.get(at).copied())
                    .filter_map(|index| {
                        let entry = this.snapshot.files.get(index)?.clone();
                        Some(
                            div()
                                .w_full()
                                .px(zpx(6.))
                                .child(this.file_row(index, &entry, cx))
                                .into_any_element(),
                        )
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.files_scroll)
        .size_full()
        .pb(zpx(10.));
        let body = panel()
            .child(self.files_header(window, cx))
            .child(self.files_tabs(cx))
            .when(!changes, |body| {
                // The search, then what acts on it, then the list: each
                // group a step apart so none crowds the next.
                body.child(
                    div()
                        .px(zpx(14.))
                        .pt(zpx(14.))
                        .pb(zpx(10.))
                        .flex()
                        .flex_col()
                        .gap(zpx(12.))
                        .child(self.find_box(cx))
                        .child(self.files_toolbar(cx))
                        .children(self.find_details(cx)),
                )
            })
            .when(changes, |body| body.child(div().h(zpx(8.)).flex_none()))
            .child(
                div()
                    .id("file-tree")
                    .flex_1()
                    .min_h_0()
                    .when(!tree, |list| {
                        list.pb(zpx(10.)).overflow_y_scroll().children(rows)
                    })
                    .when(tree && count > 0, |list| {
                        list.on_scroll(
                            cx.listener(|this, _: &gpui::ScrollEvent, _, cx| this.persist_soon(cx)),
                        )
                        .child(tree_list)
                    })
                    .when(tree && self.snapshot.files.is_empty(), |tree| {
                        tree.child(div().px(zpx(16.)).child(meta("no folder to show")))
                    }),
            )
            .when(changes, |body| body.child(self.commits_panel(cx)));
        body.w(zpx(self.files_width)).flex_none()
    }

    /// The top row: the folder, which is only context here so it sits small
    /// and quiet, then the panel and window buttons.
    fn files_header(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let title = self.cwd().map(|cwd| folder_name(&cwd)).unwrap_or_default();
        card_header()
            .pl(zpx(16.))
            .pr(zpx(8.))
            .gap(zpx(2.))
            .child(drag_region(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .items_center()
                    .gap(zpx(8.))
                    .child(glyph(icon::FOLDER, size::ICON_SMALL, color(theme::FAINT)))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(zpx(size::SMALL))
                            .text_color(color(theme::MUTED))
                            .child(title),
                    ),
            ))
            .child(self.action_button(
                "hide-files",
                icon::SIDEBAR,
                "Hide this panel",
                cx,
                |this, _, cx| {
                    this.files = false;
                    cx.notify();
                },
            ))
            .children(self.window_controls(window, cx))
    }

    /// The row of tools under the search: what to match on the left, the
    /// buttons that act on the list on the right. A panel too narrow for
    /// both folds the buttons into a ⋯ menu.
    fn files_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let narrow = self.files_width < TOOLS_INLINE;
        let row = div()
            .flex()
            .items_center()
            .gap(zpx(if narrow { 0. } else { 4. }))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .child(self.find_modes(cx)),
            );
        if narrow {
            return row.child(self.files_more(cx));
        }
        row.child(self.filters_button(cx))
            .child(self.action_button(
                "collapse-files",
                icon::COLLAPSE,
                "Collapse all folders",
                cx,
                |this, _, cx| this.collapse_all(cx),
            ))
            .child(self.action_button(
                "refresh-files",
                icon::REFRESH,
                "Reload the file list",
                cx,
                |this, _, cx| this.refresh(cx),
            ))
    }

    /// The ⋯ button holding the toolbar's buttons, and its menu while open.
    fn files_more(&self, cx: &mut Context<Self>) -> Div {
        let open = self.files_menu;
        let item = |id: &'static str,
                    glyph_path: &'static str,
                    text: &'static str,
                    action: fn(&mut Self, &mut Context<Self>)| {
            menu_item(id, glyph_path, text, false).on_click(cx.listener(move |this, _, _, cx| {
                this.files_menu = false;
                action(this, cx);
                cx.notify();
            }))
        };
        let filters = if self.find.details {
            "Hide filters"
        } else {
            "Filter files"
        };
        let popup = menu("files-menu", MENU_WIDTH)
            .child(item(
                "files-menu-filters",
                icon::FILTER,
                filters,
                |this, _| {
                    this.find.details = !this.find.details;
                },
            ))
            .child(item(
                "files-menu-collapse",
                icon::COLLAPSE,
                "Collapse all folders",
                |this, cx| this.collapse_all(cx),
            ))
            .child(item(
                "files-menu-refresh",
                icon::REFRESH,
                "Reload the file list",
                |this, cx| this.refresh(cx),
            ));
        div()
            .relative()
            .flex_none()
            .child(
                icon_button("files-more", icon::MORE)
                    .when(!open, |button| button.tooltip("More"))
                    .toggled(open || self.find.details)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.files_menu = !this.files_menu;
                        cx.notify();
                    })),
            )
            .when(open, |more| {
                more.child(
                    deferred(div().absolute().top(zpx(32.)).right_0().child(popup))
                        .with_priority(2),
                )
            })
    }

    /// The tabs that switch the card between the tree and the changes.
    fn files_tabs(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let changed = self.snapshot.git.changed;
        let tab = |id: &'static str,
                   glyph_path: &'static str,
                   text: &'static str,
                   tooltip: &'static str,
                   count: Option<usize>,
                   view: FilesView,
                   cx: &mut Context<Self>| {
            let on = self.files_view == view;
            let tint = color(if on { theme::TEXT } else { theme::MUTED });
            tip(
                div()
                    .id(id)
                    .h_full()
                    .px(zpx(12.))
                    .relative()
                    .flex()
                    .items_center()
                    .gap(zpx(8.))
                    .cursor_pointer()
                    .text_size(zpx(size::SMALL))
                    .text_color(tint)
                    .child(glyph(glyph_path, size::ICON_SMALL + 2., tint))
                    .child(text)
                    .children(count.filter(|count| *count > 0).map(|count| {
                        div()
                            .px(zpx(7.))
                            .rounded(zpx(10.))
                            .bg(color(theme::RAISED))
                            .font_family(theme::MONO)
                            .text_size(zpx(size::META))
                            .text_color(color(theme::MUTED))
                            .child(count.to_string())
                    }))
                    // The underline grows out from the middle as the tab opens.
                    .child(
                        div()
                            .absolute()
                            .bottom(zpx(-1.))
                            .h(zpx(2.))
                            .rounded(zpx(1.))
                            .bg(color(theme::TEXT))
                            .with_spring(
                                crate::desktop::components::keyed(id, "underline"),
                                SpringAnimation::new(SNAPPY).to(on),
                                |line, phase| {
                                    let inset = 12. + 28. * (1. - phase.0.clamp(0., 1.));
                                    line.left(zpx(inset))
                                        .right(zpx(inset))
                                        .opacity(phase.0.clamp(0., 1.))
                                },
                            ),
                    ),
                tooltip,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.files_view = view;
                // Commits are read only while Changes shows them.
                this.refresh(cx);
                cx.notify();
            }))
            // The label warms up as its tab opens.
            .with_spring(
                crate::desktop::components::keyed(id, "label"),
                SpringAnimation::new(SNAPPY).to(on),
                |tab, phase| tab.text_color(mix(color(theme::MUTED), color(theme::TEXT), phase.0)),
            )
        };
        div()
            .h(zpx(44.))
            .flex_none()
            .px(zpx(4.))
            .flex()
            .items_center()
            .border_b(line())
            .border_color(color(theme::BORDER))
            .child(tab(
                "files-tab",
                icon::FILE,
                "Files",
                "Browse and search the folder",
                None,
                FilesView::Files,
                cx,
            ))
            .child(tab(
                "changes-tab",
                icon::BRANCH,
                "Changes",
                "Files git sees as changed",
                Some(changed),
                FilesView::Changes,
                cx,
            ))
    }

    /// The changed files, as paths from the folder shown; each opens the
    /// uncommitted diff at itself.
    pub(super) fn change_rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let changes = self.snapshot.git.changes();
        if changes.is_empty() {
            return vec![
                div()
                    .px(zpx(16.))
                    .child(meta("no changes"))
                    .into_any_element(),
            ];
        }
        let base = self.cwd().unwrap_or_default();
        changes
            .into_iter()
            .enumerate()
            .map(|(index, (path, badge))| {
                let shown = path.strip_prefix(&base).unwrap_or(&path);
                let name = shown
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let folder = shown
                    .parent()
                    .map(|folder| folder.to_string_lossy().into_owned())
                    .filter(|folder| !folder.is_empty());
                let tint = badge_tint(badge);
                let open = path.clone();
                let drag = self.diff_drag(&path, Source::Uncommitted);
                div()
                    .id(("change", index))
                    .cursor_pointer()
                    // Dropped beside a pane, it opens its diff there.
                    .on_drag(drag, |file, _, _, cx| {
                        gpui::AppContext::new(cx, |_| file.clone())
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_diff(Source::Uncommitted, Some(open.clone()), window, cx)
                    }))
                    .mx(zpx(6.))
                    .px(zpx(10.))
                    .h(zpx(size::ROW))
                    .flex()
                    .items_center()
                    .gap(zpx(6.))
                    .rounded(zpx(size::CONTROL_RADIUS))
                    .text_size(zpx(size::SMALL))
                    .text_color(color(theme::SUBTLE))
                    .hover(|row| row.bg(color(theme::RAISED)))
                    .child(crate::desktop::components::file_glyph(
                        &path,
                        size::ICON,
                        false,
                    ))
                    .child(div().flex_none().child(name))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(color(theme::FAINT))
                            .children(folder),
                    )
                    .child(meta(badge.letter()).flex_none().text_color(color(tint)))
                    .into_any_element()
            })
            .collect()
    }

    fn shown_files(&self) -> Vec<usize> {
        let hidden = self.settings.flag("files.hidden");
        let mut skip_below: Option<usize> = None;
        let mut shown = Vec::new();
        for (index, entry) in self.snapshot.files.iter().enumerate() {
            if skip_below.is_some_and(|depth| entry.depth > depth) {
                continue;
            }
            skip_below = None;
            if !hidden && entry.name.starts_with('.') {
                skip_below = Some(entry.depth);
                continue;
            }
            shown.push(index);
        }
        shown
    }

    fn file_row(&self, index: usize, entry: &Entry, cx: &mut Context<Self>) -> AnyElement {
        let dim = entry.ignored && self.settings.flag("files.dim_ignored");
        let tint = color(if dim { theme::FAINT } else { theme::SUBTLE });
        let badge = entry.badge.map(|badge| {
            meta(badge.letter())
                .flex_none()
                .text_color(color(badge_tint(badge)))
        });
        let row = div()
            .id(("file", index))
            .h(zpx(size::ROW))
            .w_full()
            .pl(zpx(10. + entry.depth as f32 * size::INDENT))
            .pr(zpx(10.))
            .flex()
            .items_center()
            .gap(zpx(6.))
            .rounded(zpx(size::CONTROL_RADIUS))
            .text_size(zpx(size::SMALL))
            .text_color(tint)
            .hover(|row| row.bg(color(theme::RAISED)))
            .child(
                div()
                    .w(zpx(size::ICON_SMALL))
                    .flex_none()
                    .when(entry.directory, |slot| {
                        slot.child(chevron(
                            // By path, so a row that shifts keeps its own turn.
                            crate::desktop::components::keyed("dir", &entry.path),
                            entry.expanded,
                            color(theme::FAINT),
                        ))
                    }),
            )
            .child(if entry.directory {
                glyph(
                    if entry.expanded {
                        icon::FOLDER_OPEN
                    } else {
                        icon::FOLDER
                    },
                    size::ICON,
                    color(if dim { theme::FAINT } else { theme::MUTED }),
                )
            } else {
                crate::desktop::components::file_glyph(&entry.path, size::ICON, dim)
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .when(dim, |name| name.italic())
                    .child(entry.name.clone()),
            )
            .children(badge);
        // Any row drags out its path, to drop on a terminal.
        let row = row.on_drag(
            DraggedFile {
                path: entry.path.clone(),
                directory: entry.directory,
                diff: None,
            },
            |file, _, _, cx| gpui::AppContext::new(cx, |_| file.clone()),
        );
        if entry.directory {
            let path = entry.path.clone();
            row.cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| this.toggle(path.clone(), cx)))
                .into_any_element()
        } else {
            let path = entry.path.clone();
            row.cursor_pointer()
                .on_click(cx.listener(move |this, _, window, cx| {
                    let link = crate::desktop::OpenFile {
                        path: path.clone(),
                        line: None,
                        column: None,
                        end_column: None,
                    };
                    this.edit_file(link, window, cx)
                }))
                .into_any_element()
        }
    }
}
