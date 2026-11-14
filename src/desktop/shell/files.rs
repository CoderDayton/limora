//! The Files card: the session's directory as an expandable tree.
use super::{Shell, format::folder_name, window_chrome::drag_region};
use crate::desktop::{
    components::{
        InputState, SNAPPY, SearchBox, card_header, chevron, file_glyph, glyph, icon_button, line,
        menu, menu_item, menu_separator, meta, mix, panel, zpx,
    },
    file_drag::DraggedFile,
    git_diff::Source,
    settings_catalog as catalog,
    theme::{self, color, icon, size},
    workspace::{Badge, Entry},
};
use gpui::{
    AnimationExt, AnyElement, ClipboardItem, Context, Div, FontWeight, InteractiveElement,
    IntoElement, ParentElement, SharedString, SpringAnimation, StatefulInteractiveElement, Styled,
    Window, deferred, div, prelude::FluentBuilder, relative,
};
use std::path::PathBuf;

const MENU_WIDTH: f32 = 268.;

type MenuAction = Box<dyn Fn(&mut Shell, &mut Window, &mut Context<Shell>)>;

/// The colour of a file's git letter.
pub(in crate::desktop) fn badge_tint(badge: Badge) -> u32 {
    match badge {
        Badge::Modified => theme::WARM,
        Badge::Added | Badge::Untracked => theme::OK,
        Badge::Deleted | Badge::Conflicted => theme::DANGER,
    }
}

type FilesTab = (
    &'static str,
    &'static str,
    &'static str,
    Option<usize>,
    FilesView,
);

pub(super) fn group_header(label: impl Into<SharedString>, right: Option<AnyElement>) -> Div {
    let label: SharedString = label.into();
    div()
        .mx(zpx(6.))
        .px(zpx(10.))
        .pt(zpx(10.))
        .pb(zpx(4.))
        .flex()
        .items_center()
        .justify_between()
        .font_family(theme::MONO)
        .text_size(zpx(size::LABEL - 1.))
        .text_color(color(theme::FAINT))
        .child(label.to_uppercase())
        .children(right)
}

pub(super) fn line_totals(added: usize, removed: usize) -> Div {
    div()
        .flex_none()
        .flex()
        .gap(zpx(6.))
        .font_family(theme::MONO)
        .text_size(zpx(size::LABEL - 0.5))
        .when(added > 0, |totals| {
            totals.child(
                div()
                    .text_color(color(theme::OK))
                    .child(format!("+{added}")),
            )
        })
        .when(removed > 0, |totals| {
            totals.child(
                div()
                    .text_color(color(theme::DANGER))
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
            .child(self.files_heading(cx))
            .child(
                div()
                    .id("file-tree")
                    .flex_1()
                    .min_h_0()
                    .pt(zpx(6.))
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
            );
        body.w(zpx(self.files_width)).flex_none()
    }

    fn files_header(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        card_header()
            .pl(zpx(16.))
            .pr(zpx(8.))
            .gap(zpx(2.))
            .child(drag_region(div().flex_1().h_full()))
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

    fn files_heading(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let view = self.files_view;
        let row = div()
            .h(zpx(32.))
            .flex()
            .items_center()
            .gap(zpx(2.))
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
            .px(zpx(12.))
            .pt(zpx(10.))
            .pb(zpx(12.))
            .flex()
            .flex_col()
            .gap(zpx(8.))
            .border_b(line())
            .border_color(color(theme::BORDER))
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
        let git = self.snapshot.cwd_git.as_ref();
        let branch = git.and_then(|git| git.branch.clone());
        let ahead = git.map_or(0, |git| git.ahead);
        let mono = |text: String| {
            div()
                .font_family(theme::MONO)
                .text_size(zpx(size::LABEL - 0.5))
                .text_color(color(theme::MUTED))
                .child(text)
        };
        div()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .flex()
            .items_center()
            .gap(zpx(8.))
            .child(
                div()
                    .flex_none()
                    .max_w(relative(0.6))
                    .truncate()
                    .text_size(zpx(size::SMALL - 1.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(color(theme::TEXT))
                    .child(title),
            )
            .children(branch.map(|branch| {
                div()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(zpx(5.))
                    .child(glyph(
                        icon::BRANCH,
                        size::ICON_SMALL - 4.,
                        color(theme::MUTED),
                    ))
                    .child(mono(branch).min_w_0().truncate())
            }))
            .when(
                self.files_view == FilesView::Changes && ahead > 0,
                |title| title.child(mono(format!("⇡{ahead}")).flex_none()),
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
        div()
            .relative()
            .child(
                icon_button("files-more", icon::MORE)
                    .when(!open, |button| button.tooltip("More"))
                    .toggled(open)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.files_menu = !this.files_menu;
                        cx.notify();
                    })),
            )
            .when(open, |more| {
                more.child(
                    deferred(div().absolute().top(zpx(34.)).right_0().child(popup))
                        .with_priority(2),
                )
            })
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
            .px(zpx(6.))
            .flex()
            .items_center()
            .overflow_hidden()
            .border_b(line())
            .border_color(color(theme::BORDER))
            .children(tabs.map(|tab| self.files_tab(tab, cx)))
    }

    fn files_tab(
        &self,
        (id, glyph_path, text, count, view): FilesTab,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let on = self.files_view == view;
        let tint = color(if on { theme::TEXT } else { theme::MUTED });
        div()
            .id(id)
            .h_full()
            .flex_none()
            .px(zpx(8.))
            .relative()
            .flex()
            .items_center()
            .gap(zpx(7.))
            .cursor_pointer()
            .text_size(zpx(size::SMALL - 1.5))
            .text_color(tint)
            .child(glyph(glyph_path, size::ICON_SMALL + 2., tint))
            .child(text)
            .children(count.filter(|count| *count > 0).map(|count| {
                div()
                    .h(zpx(18.))
                    .px(zpx(6.))
                    .flex()
                    .items_center()
                    .rounded(zpx(9.))
                    .bg(mix(color(theme::PANE), color(theme::WARM), 0.1))
                    .font_family(theme::MONO)
                    .text_size(zpx(size::LABEL - 1.))
                    .text_color(color(theme::WARM))
                    .child(if count > 99 {
                        "99+".to_owned()
                    } else {
                        count.to_string()
                    })
            }))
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
                crate::desktop::components::keyed(id, "label"),
                SpringAnimation::new(SNAPPY).to(on),
                |tab, phase| tab.text_color(mix(color(theme::MUTED), color(theme::TEXT), phase.0)),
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
                    .px(zpx(16.))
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
        let tint = color(badge_tint(badge));
        let drag = self.diff_drag(&path, Source::Uncommitted);
        let glyph = file_glyph(&path, size::ICON_SMALL - 1., false);
        div()
            .id(id)
            .cursor_pointer()
            .on_drag(drag, |file, _, _, cx| {
                gpui::AppContext::new(cx, |_| file.clone())
            })
            .mx(zpx(6.))
            .px(zpx(10.))
            .h(zpx(size::ROW - 2.))
            .flex()
            .items_center()
            .gap(zpx(8.))
            .rounded(zpx(size::CONTROL_RADIUS - 1.))
            .text_size(zpx(size::SMALL - 1.))
            .hover(|row| row.bg(color(theme::RAISED)))
            .child(glyph)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(zpx(6.))
                    .child(div().flex_none().text_color(tint).child(name))
                    .children(folder.map(|folder| {
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(color(theme::FAINT))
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
            .h(zpx(size::ROW - 2.))
            .w_full()
            .pl(zpx(10. + entry.depth as f32 * size::INDENT))
            .pr(zpx(10.))
            .flex()
            .items_center()
            .gap(zpx(6.))
            .rounded(zpx(size::CONTROL_RADIUS - 1.))
            .text_size(zpx(size::SMALL - 1.))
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
