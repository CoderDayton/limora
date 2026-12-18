//! The Files card: the session's directory as an expandable tree.
pub(crate) mod drag;
mod drop;
pub(crate) mod menu;
mod open;
mod ops;
pub(crate) mod search;
pub(crate) mod tabs;

use crate::desktop::{
    git::diff::Source,
    settings::catalog,
    shell::{Shell, chrome::drag_region, format::folder_name},
    ui::{
        components::{
            InputState, SNAPPY, SearchBox, card_header, chevron, count_badge, file_glyph, glyph,
            group_header, icon_button, line, menu, menu_item, menu_separator, meta, mix, more_menu,
            panel, zpx,
        },
        theme::{
            self, icon, size, space,
            token::{self, Tone},
        },
    },
    workspace::{Badge, Entry},
};
use drag::DraggedFile;
use gpui::{
    AnimationExt, AnyElement, ClipboardItem, Context, Div, FontWeight, Hsla, InteractiveElement,
    IntoElement, ParentElement, SpringAnimation, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder,
};
use std::path::PathBuf;

const MENU_WIDTH: f32 = 268.;

#[derive(Clone, Copy)]
enum Slot {
    Entry(usize),
    New(usize),
}

type MenuAction = Box<dyn Fn(&mut Shell, &mut Window, &mut Context<Shell>)>;

/// The colour of a file's git letter.
pub(in crate::desktop) fn badge_tint(badge: Badge) -> Hsla {
    match badge {
        Badge::Modified => Tone::Warm.solid(),
        Badge::Added | Badge::Untracked => Tone::Ok.solid(),
        Badge::Deleted | Badge::Conflicted => Tone::Danger.solid(),
    }
}

type FilesTab = (
    &'static str,
    &'static str,
    &'static str,
    Option<usize>,
    FilesView,
);

pub(super) fn line_totals(added: usize, removed: usize) -> Div {
    div()
        .flex_none()
        .flex()
        .gap(zpx(space::S6))
        .font_family(theme::MONO)
        .text_size(zpx(size::LABEL - 0.5))
        .when(added > 0, |totals| {
            totals.child(
                div()
                    .text_color(Tone::Ok.solid())
                    .child(format!("+{added}")),
            )
        })
        .when(removed > 0, |totals| {
            totals.child(
                div()
                    .text_color(Tone::Danger.solid())
                    .child(format!("−{removed}")),
            )
        })
}

/// What the Files card lists.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum FilesView {
    /// The folder's tree, with search.
    #[default]
    Files,
    /// The files git reports as changed.
    Changes,
    History,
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
        let view = self.files_view;
        let searching = view == FilesView::Files && self.find.active();
        let tree = view == FilesView::Files && !searching;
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
        let rows: Vec<AnyElement> = match view {
            FilesView::Changes => self.change_rows(cx),
            FilesView::History => self.commit_list(cx),
            FilesView::Files if searching => self.find_results(cx),
            FilesView::Files => Vec::new(),
        };
        let shown = if tree { self.shown_files() } else { Vec::new() };
        let count = shown.len();
        let tree_list = gpui::uniform_list(
            "file-tree-rows",
            count,
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                range
                    .filter_map(|at| shown.get(at).copied())
                    .filter_map(|slot| {
                        let row = match slot {
                            Slot::Entry(index) => {
                                let entry = this.snapshot.files.get(index)?.clone();
                                this.file_row(index, &entry, cx)
                            }
                            Slot::New(depth) => this.new_entry_row(depth, cx),
                        };
                        Some(
                            div()
                                .w_full()
                                .px(zpx(space::S6))
                                .child(row)
                                .into_any_element(),
                        )
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.files_scroll)
        .size_full()
        .pb(zpx(space::S10));
        let body = panel()
            .child(self.files_header(window, cx))
            .child(self.files_tabs(cx))
            .child(self.files_heading(cx))
            .children(tree.then(|| self.files_notice()).flatten())
            .child(
                div()
                    .id("file-tree")
                    .flex_1()
                    .min_h_0()
                    .pt(zpx(space::S6))
                    .when(tree, |list| self.tree_drop_area(list, cx))
                    .when(!tree, |list| {
                        list.pb(zpx(space::S10)).overflow_y_scroll().children(rows)
                    })
                    .when(tree && count > 0, |list| {
                        list.on_scroll(
                            cx.listener(|this, _: &gpui::ScrollEvent, _, cx| this.persist_soon(cx)),
                        )
                        .child(tree_list)
                    })
                    .when(tree && self.snapshot.files.is_empty(), |tree| {
                        tree.child(
                            div()
                                .px(zpx(theme::space::S16))
                                .child(meta("no folder to show")),
                        )
                    }),
            );
        body.w(zpx(self.files_width)).flex_none()
    }

    fn files_header(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        card_header()
            .pl(zpx(space::S10))
            .pr(zpx(space::S8))
            .gap(zpx(space::S2))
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
            .child(drag_region(div().flex_1().h_full()))
            .children(self.window_controls(window, cx))
    }

    fn files_heading(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let view = self.files_view;
        let row = div()
            .h(zpx(32.))
            .flex()
            .items_center()
            .gap(zpx(space::S2))
            .child(self.files_title())
            .when(view == FilesView::Files, |row| {
                row.child(self.action_button(
                    "collapse-files",
                    icon::COLLAPSE,
                    "Collapse all folders",
                    cx,
                    |this, _, cx| this.collapse_all(cx),
                ))
            })
            .when(view == FilesView::History, |row| {
                row.child(
                    icon_button("history-search", icon::SEARCH)
                        .tooltip("Find commits")
                        .toggled(self.history_search)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.history_search = !this.history_search;
                            if this.history_search {
                                InputState::focus(&this.history_input, window, cx);
                            }
                            cx.notify();
                        })),
                )
            })
            .when(view != FilesView::History, |row| {
                row.child(self.action_button(
                    "refresh-files",
                    icon::REFRESH,
                    "Reload",
                    cx,
                    |this, _, cx| this.refresh(cx),
                ))
            })
            .child(self.files_more(cx));
        div()
            .flex_none()
            .px(zpx(space::S12))
            .pt(zpx(space::S10))
            .pb(zpx(space::S12))
            .flex()
            .flex_col()
            .gap(zpx(space::S8))
            .border_b(line())
            .border_color(token::border())
            .child(row)
            .when(view == FilesView::Files, |heading| {
                heading
                    .child(self.find_box(cx))
                    .children(self.find_details(cx))
            })
            .when(
                view == FilesView::History && self.history_search,
                |heading| heading.child(self.history_box(cx)),
            )
    }

    fn history_box(&self, cx: &mut Context<Self>) -> SearchBox {
        let view = cx.entity().downgrade();
        SearchBox::new(&self.history_input).on_key_down(move |event, window, cx| {
            if event.keystroke.key != "escape" {
                return;
            }
            let _ = view.update(cx, |this, cx| {
                let input = this.history_input.clone();
                if input.read(cx).is_empty() {
                    this.history_search = false;
                    this.focus_pane(window, cx);
                } else {
                    input.update(cx, |input, cx| input.clear(cx));
                }
                cx.stop_propagation();
                cx.notify();
            });
        })
    }

    fn files_title(&self) -> Div {
        let title = self.cwd().map(|cwd| folder_name(&cwd)).unwrap_or_default();
        let ahead = self.snapshot.cwd_git.as_ref().map_or(0, |git| git.ahead);
        div()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .flex()
            .items_center()
            .gap(zpx(space::S8))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(zpx(size::SMALL - 1.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(token::text())
                    .child(title),
            )
            .when(
                self.files_view == FilesView::Changes && ahead > 0,
                |title| {
                    title.child(
                        div()
                            .flex_none()
                            .font_family(theme::MONO)
                            .text_size(zpx(size::LABEL - 0.5))
                            .text_color(token::text_muted())
                            .child(format!("⇡{ahead}")),
                    )
                },
            )
    }

    fn files_more(&self, cx: &mut Context<Self>) -> Div {
        let open = self.files_menu;
        let hidden = self.settings.flag("files.hidden");
        let dim = self.settings.flag("files.dim_ignored");
        let folder = self.cwd();
        let item =
            |id: &'static str, glyph_path: &'static str, text: &'static str, action: MenuAction| {
                menu_item(id, glyph_path, text, false).on_click(cx.listener(
                    move |this, _, window, cx| {
                        this.files_menu = false;
                        action(this, window, cx);
                        cx.notify();
                    },
                ))
            };
        let copy = folder.clone();
        let popup = menu("files-menu", MENU_WIDTH)
            .child(item(
                "files-menu-hidden",
                if hidden { icon::HIDE } else { icon::SHOW },
                if hidden {
                    "Hide dotfiles"
                } else {
                    "Show dotfiles"
                },
                Box::new(|this, window, cx| this.flip_flag("files.hidden", window, cx)),
            ))
            .child(item(
                "files-menu-dim",
                icon::HIDE,
                if dim {
                    "Stop dimming ignored files"
                } else {
                    "Dim ignored files"
                },
                Box::new(|this, window, cx| this.flip_flag("files.dim_ignored", window, cx)),
            ))
            .child(menu_separator())
            .child(item(
                "files-menu-copy",
                icon::COPY,
                "Copy folder path",
                Box::new(move |_, _, cx| {
                    if let Some(folder) = &copy {
                        let text = folder.display().to_string();
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                    }
                }),
            ))
            .child(item(
                "files-menu-reveal",
                icon::REVEAL,
                "Open in file manager",
                Box::new(move |_, _, cx| {
                    if let Some(folder) = &folder {
                        cx.open_with_system(folder);
                    }
                }),
            ));
        more_menu(
            "files-more",
            open,
            cx.listener(|this, _, _, cx| {
                this.files_menu = !this.files_menu;
                cx.notify();
            }),
            popup,
        )
    }

    fn flip_flag(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(item) = catalog::item(key) {
            let on = self.settings.flag(key);
            self.change_pref(item, Some(serde_json::Value::Bool(!on)), window, cx);
        }
    }

    fn files_tabs(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let changed = self.snapshot.git.changed;
        let tabs = [
            ("files-tab", icon::FILE, "Files", None, FilesView::Files),
            (
                "changes-tab",
                icon::BRANCH,
                "Changes",
                Some(changed),
                FilesView::Changes,
            ),
            (
                "history-tab",
                icon::HISTORY,
                "History",
                None,
                FilesView::History,
            ),
        ];
        div()
            .h(zpx(44.))
            .flex_none()
            .px(zpx(space::S6))
            .flex()
            .items_center()
            .overflow_hidden()
            .border_b(line())
            .border_color(token::border())
            .children(tabs.map(|tab| self.files_tab(tab, cx)))
    }

    fn files_tab(
        &self,
        (id, glyph_path, text, count, view): FilesTab,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let on = self.files_view == view;
        let tint = if on {
            token::text()
        } else {
            token::text_muted()
        };
        div()
            .id(id)
            .h_full()
            .flex_none()
            .px(zpx(space::S8))
            .relative()
            .flex()
            .items_center()
            .gap(zpx(7.))
            .cursor_pointer()
            .text_size(zpx(size::SMALL - 1.5))
            .text_color(tint)
            .child(glyph(glyph_path, size::ICON_SMALL + 2., tint))
            .child(text)
            .children(
                count
                    .filter(|count| *count > 0)
                    .map(|count| count_badge(count, Some(Tone::Warm.solid()))),
            )
            .child(
                div()
                    .absolute()
                    .bottom(zpx(-1.))
                    .h(zpx(2.))
                    .rounded(zpx(theme::radius::Radius(1.)))
                    .bg(token::text())
                    .with_spring(
                        crate::desktop::ui::components::keyed(id, "underline"),
                        SpringAnimation::new(SNAPPY).to(on),
                        |line, phase| {
                            let inset = 8. + 28. * (1. - phase.0.clamp(0., 1.));
                            line.left(zpx(inset))
                                .right(zpx(inset))
                                .opacity(phase.0.clamp(0., 1.))
                        },
                    ),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.files_view = view;
                this.refresh(cx);
                cx.notify();
            }))
            .with_spring(
                crate::desktop::ui::components::keyed(id, "label"),
                SpringAnimation::new(SNAPPY).to(on),
                |tab, phase| tab.text_color(mix(token::text_muted(), token::text(), phase.0)),
            )
            .into_any_element()
    }

    pub(super) fn change_rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let git = &self.snapshot.git;
        let groups = [
            ("Staged", "staged", git.staged_changes(), git.staged_lines),
            (
                "Unstaged",
                "unstaged",
                git.unstaged_changes(),
                git.unstaged_lines,
            ),
        ];
        if groups.iter().all(|(_, _, changes, _)| changes.is_empty()) {
            return vec![
                div()
                    .px(zpx(space::S16))
                    .child(meta("no changes"))
                    .into_any_element(),
            ];
        }
        let mut rows = Vec::new();
        for (label, key, changes, (added, removed)) in groups {
            if changes.is_empty() {
                continue;
            }
            let totals = line_totals(added, removed).into_any_element();
            rows.push(
                group_header(format!("{label} · {}", changes.len()), Some(totals))
                    .into_any_element(),
            );
            rows.extend(
                changes
                    .into_iter()
                    .enumerate()
                    .map(|(index, (path, badge))| self.change_row((key, index), path, badge, cx)),
            );
        }
        rows
    }

    fn change_row(
        &self,
        id: (&'static str, usize),
        path: PathBuf,
        badge: Badge,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let base = self.cwd().unwrap_or_default();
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
        let drag = self.diff_drag(&path, Source::Uncommitted);
        let glyph = file_glyph(&path, size::ICON_SMALL - 1., false);
        div()
            .id(id)
            .cursor_pointer()
            .on_drag(drag, |file, _, _, cx| {
                gpui::AppContext::new(cx, |_| file.clone())
            })
            .mx(zpx(space::S6))
            .px(zpx(space::S10))
            .h(zpx(theme::look::row() - 2.))
            .flex()
            .items_center()
            .gap(zpx(space::S8))
            .rounded(zpx(size::CONTROL_RADIUS - 1.))
            .text_size(zpx(size::SMALL - 1.))
            .hover(|row| row.bg(token::raised()))
            .child(glyph)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(zpx(space::S6))
                    .child(div().flex_none().text_color(tint).child(name))
                    .children(folder.map(|folder| {
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(token::text_faint())
                            .child(folder)
                    })),
            )
            .child(
                div()
                    .flex_none()
                    .w(zpx(16.))
                    .font_family(theme::MONO)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(zpx(size::LABEL - 1.))
                    .text_color(tint)
                    .child(badge.letter()),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open_diff(Source::Uncommitted, Some(path.clone()), window, cx)
            }))
            .into_any_element()
    }

    fn shown_files(&self) -> Vec<Slot> {
        let mut shown: Vec<Slot> = self.listed_files().into_iter().map(Slot::Entry).collect();
        let Some((parent, _)) = self.new_entry_under() else {
            return shown;
        };
        if self.cwd().as_ref() == Some(&parent) {
            shown.insert(0, Slot::New(0));
            return shown;
        }
        let found = shown.iter().position(|slot| match slot {
            Slot::Entry(index) => self.snapshot.files[*index].path == parent,
            Slot::New(_) => false,
        });
        if let Some(at) = found
            && let Slot::Entry(index) = shown[at]
        {
            shown.insert(at + 1, Slot::New(self.snapshot.files[index].depth + 1));
        }
        shown
    }

    pub(super) fn reveal_new_entry(&self) {
        let shown = self.shown_files();
        if let Some(at) = shown.iter().position(|slot| matches!(slot, Slot::New(_))) {
            self.files_scroll
                .scroll_to_item(at, gpui::ScrollStrategy::Nearest);
        }
    }

    fn listed_files(&self) -> Vec<usize> {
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
        let editing = self.editing_entry(&entry.path);
        let dim = entry.ignored && self.settings.flag("files.dim_ignored");
        let tint = if dim {
            token::text_faint()
        } else {
            token::text_secondary()
        };
        let badge = entry.badge.map(|badge| {
            meta(badge.letter())
                .flex_none()
                .text_color(badge_tint(badge))
        });
        let row = div()
            .id(("file", index))
            .h(zpx(theme::look::row() - 2.))
            .w_full()
            .pl(zpx(10. + entry.depth as f32 * size::INDENT))
            .pr(zpx(space::S10))
            .flex()
            .items_center()
            .gap(zpx(space::S6))
            .rounded(zpx(size::CONTROL_RADIUS - 1.))
            .text_size(zpx(size::SMALL - 1.))
            .text_color(tint)
            .hover(|row| row.bg(token::raised()))
            .child(
                div()
                    .w(zpx(size::ICON_SMALL))
                    .flex_none()
                    .when(entry.directory, |slot| {
                        slot.child(chevron(
                            // By path, so a row that shifts keeps its own turn.
                            crate::desktop::ui::components::keyed("dir", &entry.path),
                            entry.expanded,
                            token::text_faint(),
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
                    if dim {
                        token::text_faint()
                    } else {
                        token::text_muted()
                    },
                )
            } else {
                crate::desktop::ui::components::file_glyph(&entry.path, size::ICON, dim)
            })
            .child(match editing {
                true => self
                    .file_edit_input(cx)
                    .map(IntoElement::into_any_element)
                    .unwrap_or_else(|| div().into_any_element()),
                false => div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .when(dim, |name| name.italic())
                    .child(entry.name.clone())
                    .into_any_element(),
            })
            .children(badge);
        let row = self.row_targets(row, entry, cx);
        if editing {
            return row.into_any_element();
        }
        // Any row drags out its path, to drop on a terminal.
        let row = row.on_drag(
            DraggedFile {
                path: entry.path.clone(),
                directory: entry.directory,
                diff: None,
                commit: None,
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
                    let link = crate::desktop::terminal::OpenFile {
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

    fn row_targets(
        &self,
        row: gpui::Stateful<Div>,
        entry: &Entry,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let target = if entry.directory {
            entry.path.clone()
        } else {
            entry.path.parent().map(PathBuf::from).unwrap_or_default()
        };
        let (path, directory) = (entry.path.clone(), entry.directory);
        row.drag_over::<DraggedFile>(|row, _, _, _| row.bg(token::selected()))
            .on_drop(cx.listener(move |this, file: &DraggedFile, window, cx| {
                this.drop_into(file, target.clone(), window, cx)
            }))
            .on_mouse_down(
                gpui::MouseButton::Right,
                cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.open_file_menu(path.clone(), directory, false, event.position, cx)
                }),
            )
    }

    fn tree_drop_area(
        &self,
        list: gpui::Stateful<Div>,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let Some(root) = self.cwd() else {
            return list;
        };
        let menu_root = root.clone();
        list.on_drop(cx.listener(move |this, file: &DraggedFile, window, cx| {
            this.drop_into(file, root.clone(), window, cx)
        }))
        .on_mouse_down(
            gpui::MouseButton::Right,
            cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                this.open_file_menu(menu_root.clone(), true, true, event.position, cx)
            }),
        )
    }

    fn new_entry_row(&self, depth: usize, cx: &mut Context<Self>) -> AnyElement {
        let folder = self.new_entry_under().is_some_and(|(_, folder)| folder);
        div()
            .id("file-new-entry")
            .h(zpx(theme::look::row() - 2.))
            .w_full()
            .pl(zpx(10. + depth as f32 * size::INDENT))
            .pr(zpx(space::S6))
            .flex()
            .items_center()
            .gap(zpx(space::S6))
            .text_size(zpx(size::SMALL - 1.))
            .child(div().w(zpx(size::ICON_SMALL)).flex_none())
            .child(glyph(
                if folder { icon::FOLDER } else { icon::FILE },
                size::ICON,
                token::text_muted(),
            ))
            .children(self.file_edit_input(cx))
            .into_any_element()
    }

    fn files_notice(&self) -> Option<impl IntoElement> {
        let error = self.file_edit_error()?;
        Some(
            div()
                .mx(zpx(space::S12))
                .mt(zpx(space::S6))
                .px(zpx(space::S10))
                .py(zpx(space::S6))
                .rounded(zpx(size::CONTROL_RADIUS))
                .bg(Tone::Danger.tint())
                .text_size(zpx(size::SMALL - 1.))
                .text_color(Tone::Danger.solid())
                .child(error),
        )
    }
}
