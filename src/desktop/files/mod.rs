//! The Files card: the session's directory as an expandable tree.
pub(crate) mod drag;
mod drop;
pub(crate) mod menu;
mod open;
mod ops;
pub(crate) mod scrollbar;
pub(crate) mod search;
pub(crate) mod tabs;

use crate::desktop::{
    settings::catalog,
    shell::{
        Shell,
        chrome::{app_drawn, drag_region},
        format::folder_name,
    },
    ui::{
        components::{
            InputState, SNAPPY, SearchBox, card_header, chevron, dot, glyph, icon_button,
            keep_focus, keyed, line, menu, menu_item, menu_separator, meta, mix, more_menu, panel,
            tip, zpx,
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
    IntoElement, ParentElement, SharedString, SpringAnimation, StatefulInteractiveElement, Styled,
    TextStyle, Window, div, prelude::FluentBuilder, px,
};
use scrollbar::Scroller;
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

/// A file's git letter, on a square of its colour.
pub(super) fn badge_letter(badge: Badge) -> Div {
    let tint = badge_tint(badge);
    div()
        .size(zpx(18.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(zpx(theme::radius::XS))
        .bg(token::tint(tint))
        .font_family(theme::MONO)
        .font_weight(FontWeight::SEMIBOLD)
        .text_size(zpx(size::LABEL - 2.))
        .text_color(tint)
        .child(badge.letter())
}

/// A line down from each folder that holds a row, under its arrow.
fn guides(depth: usize) -> impl Iterator<Item = Div> {
    (0..depth).map(|at| {
        let arrow = space::S8 + at as f32 * size::INDENT + size::ICON_SMALL / 2.;
        div()
            .absolute()
            .top_0()
            .bottom_0()
            .left(zpx(arrow))
            .w(line())
            .bg(token::border_subtle())
    })
}

const TREE_ICON: f32 = size::ICON - 2.;

const TAB_TEXT: f32 = size::SMALL - 1.5;
const TAB_COUNT: f32 = size::LABEL - 0.5;
const TAB_ICON: f32 = 18.;
const TAB_GAP: f32 = 6.;
const TAB_PAD: f32 = 7.;
const TAB_PAD_OPEN: f32 = 10.;
/// What the top row holds beside the tabs: its padding, the hide button, the
/// divider and a little room to drag the window by.
const BAR_REST: f32 = 81.;
/// The width of the window's own buttons, when Limora draws them.
const CONTROLS: f32 = 108.;

/// A tab's id, icon, name, count and view.
type FilesTab = (&'static str, &'static str, &'static str, usize, FilesView);

/// Which tabs show their name beside their icon.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Labels {
    All,
    Open,
    None,
}

impl Labels {
    /// The most names that fit in `room`. For the open tab alone it goes by
    /// the longest name, so switching tabs never changes the answer.
    fn fit(room: f32, names: &[f32], counts: &[f32]) -> Self {
        let tabs = names.len() as f32;
        let icons = tabs * (TAB_ICON + 2. * TAB_PAD)
            + 2. * (TAB_PAD_OPEN - TAB_PAD)
            + (tabs - 1.) * space::S2
            + counts.iter().sum::<f32>();
        let all: f32 = names.iter().map(|name| name + TAB_GAP).sum();
        let longest = names.iter().fold(0f32, |most, name| most.max(*name)) + TAB_GAP;
        if icons + all <= room {
            Self::All
        } else if icons + longest <= room {
            Self::Open
        } else {
            Self::None
        }
    }
}

fn count_text(count: usize) -> String {
    if count > 99 {
        "99+".to_owned()
    } else {
        count.to_string()
    }
}

/// How wide `text` draws, in design pixels.
fn text_width(text: &str, family: SharedString, size: f32, window: &Window) -> f32 {
    let style = TextStyle {
        font_family: family,
        font_weight: theme::look::weight(),
        ..Default::default()
    };
    let run = style.to_run(text.len());
    let line = window
        .text_system()
        .shape_line(text.to_owned().into(), px(size), &[run], None);
    f32::from(line.width).ceil() + 1.
}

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
            FilesView::History => vec![self.commit_list(cx)],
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
                                .px(zpx(space::S8))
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
            .child(self.files_heading(window, cx))
            .children(tree.then(|| self.files_notice()).flatten())
            .child(
                div()
                    .id("file-tree")
                    .flex_1()
                    .min_h_0()
                    .pt(zpx(space::S6))
                    // Losing the caret folds the search's options, which would
                    // slide the rows from under a click.
                    .when(self.finding(window, cx), keep_focus)
                    .when(tree, |list| self.tree_drop_area(list, cx))
                    // History scrolls itself, drawing only what is on screen.
                    .map(|list| match view {
                        FilesView::History => list.children(rows),
                        _ if !tree => list.child(
                            div()
                                .relative()
                                .size_full()
                                .child(
                                    div()
                                        .id("file-list")
                                        .size_full()
                                        .pb(zpx(space::S10))
                                        .overflow_y_scroll()
                                        .track_scroll(&self.list_scroll)
                                        .children(rows),
                                )
                                .children(self.scrollbar(Scroller::List, cx)),
                        ),
                        _ => list,
                    })
                    .when(tree && count > 0, |list| {
                        list.on_scroll(
                            cx.listener(|this, _: &gpui::ScrollEvent, _, cx| this.persist_soon(cx)),
                        )
                        .child(
                            div()
                                .relative()
                                .size_full()
                                .child(tree_list)
                                .children(self.scrollbar(Scroller::Files, cx)),
                        )
                    })
                    .when(tree && self.snapshot.files.is_empty(), |tree| {
                        tree.child(
                            div()
                                .px(zpx(theme::space::S16))
                                .child(meta("no folder to show")),
                        )
                    }),
            )
            .when(!tree && !searching, |body| body.children(self.git_note(cx)))
            .when(view == FilesView::Changes, |body| {
                body.children(self.commit_box(window, cx))
            });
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
            .child(
                div()
                    .w(line())
                    .h(zpx(18.))
                    .mx(zpx(space::S6))
                    .bg(token::border()),
            )
            .child(self.files_tabs(window, cx))
            .child(drag_region(div().flex_1().h_full()))
            .children(self.window_controls(window, cx))
    }

    fn files_heading(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = self.files_view;
        let row = div()
            .h(zpx(44.))
            .pl(zpx(space::S16))
            .pr(zpx(space::S8))
            .flex()
            .items_center()
            .gap(zpx(space::S2))
            .child(self.files_title())
            .when(view != FilesView::Files, |row| {
                row.children(self.sync_buttons(cx))
            })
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
            .flex()
            .flex_col()
            .child(row)
            .when(view == FilesView::Files, |heading| {
                heading.child(div().px(zpx(space::S10)).child(self.find_box(window, cx)))
            })
            .when(
                view == FilesView::History && self.history_search,
                |heading| heading.child(div().px(zpx(space::S10)).child(self.history_box(cx))),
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

    /// What the panel is showing: the folder in Files, the branch in the git
    /// tabs.
    fn files_title(&self) -> Div {
        let branch = self
            .snapshot
            .cwd_git
            .as_ref()
            .filter(|_| self.files_view != FilesView::Files && self.snapshot.git.repository)
            .map(|git| git.branch.clone().unwrap_or_else(|| "HEAD".into()));
        let (mark, title) = match branch {
            Some(branch) => (icon::BRANCH, branch),
            None => (
                icon::FOLDER,
                self.cwd().map(|cwd| folder_name(&cwd)).unwrap_or_default(),
            ),
        };
        div()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .flex()
            .items_center()
            .gap(zpx(space::S8))
            .child(glyph(mark, size::ICON_SMALL, token::text_muted()).flex_none())
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(zpx(size::SMALL - 1.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(token::text())
                    .child(title),
            )
    }

    fn files_more(&self, cx: &mut Context<Self>) -> Div {
        let open = self.files_menu;
        let hidden = self.settings.flag("files.hidden");
        let dim = self.settings.flag("files.dim_ignored");
        let folder = self.cwd();
        let git_items = if self.files_view == FilesView::Files {
            Vec::new()
        } else {
            self.git_more_items(cx)
        };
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
            .children(git_items)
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

    /// The panel's tabs, naming as many of them as fit.
    fn files_tabs(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let changed = self.snapshot.git.changed;
        let tabs = [
            ("files-tab", icon::FILE, "Files", 0, FilesView::Files),
            (
                "changes-tab",
                icon::BRANCH,
                "Changes",
                changed,
                FilesView::Changes,
            ),
            (
                "history-tab",
                icon::HISTORY,
                "History",
                0,
                FilesView::History,
            ),
        ];
        let names = tabs.map(|tab| text_width(tab.2, theme::look::font(), TAB_TEXT, window));
        let counts = tabs.map(|tab| match tab.3 {
            0 => 0.,
            count => {
                TAB_GAP + text_width(&count_text(count), theme::MONO.into(), TAB_COUNT, window)
            }
        });
        let controls = if app_drawn(window) { CONTROLS } else { 0. };
        let labels = Labels::fit(self.files_width - BAR_REST - controls, &names, &counts);
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(zpx(space::S2))
            .children(
                tabs.into_iter()
                    .zip(names)
                    .map(|(tab, width)| self.files_tab(tab, width, labels, cx)),
            )
    }

    fn files_tab(
        &self,
        (id, glyph_path, text, count, view): FilesTab,
        width: f32,
        labels: Labels,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let on = self.files_view == view;
        let named = match labels {
            Labels::All => true,
            Labels::Open => on,
            Labels::None => false,
        };
        let tint = if on {
            token::text()
        } else {
            token::text_muted()
        };
        let warm = Tone::Warm.solid();
        let name = div()
            .flex_none()
            .overflow_hidden()
            .whitespace_nowrap()
            .child(text)
            .with_spring(
                keyed(id, "name"),
                SpringAnimation::new(SNAPPY).to(named),
                move |name, phase| {
                    let open = phase.0.clamp(0., 1.);
                    name.w(zpx(width * open))
                        .ml(zpx(TAB_GAP * open))
                        .opacity(open)
                },
            );
        let tab = div()
            .id(id)
            .relative()
            .h(zpx(size::ROW))
            .flex_none()
            .flex()
            .items_center()
            .rounded(zpx(theme::radius::SM))
            .cursor_pointer()
            .text_size(zpx(TAB_TEXT))
            .when(!on, |tab| tab.hover(|tab| tab.bg(token::raised_soft())))
            .child(glyph(glyph_path, TAB_ICON, tint).flex_none())
            .child(name)
            .when(count > 0, |tab| match labels {
                Labels::None => tab.child(
                    dot(warm)
                        .size(zpx(6.))
                        .absolute()
                        .top(zpx(space::S4))
                        .right(zpx(space::S4)),
                ),
                _ => tab.child(
                    div()
                        .flex_none()
                        .ml(zpx(TAB_GAP))
                        .font_family(theme::MONO)
                        .text_size(zpx(TAB_COUNT))
                        .text_color(warm)
                        .child(count_text(count)),
                ),
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.files_view = view;
                this.refresh(cx);
                cx.notify();
            }));
        let tab = if named { tab } else { tip(tab, text) };
        tab.with_spring(
            keyed(id, "open"),
            SpringAnimation::new(SNAPPY).to(on),
            move |tab, phase| {
                let open = phase.0.clamp(0., 1.);
                tab.px(zpx(TAB_PAD + (TAB_PAD_OPEN - TAB_PAD) * open))
                    .text_color(mix(token::text_muted(), token::text(), open))
                    // Closed tabs keep no fill, so their hover shows.
                    .when(on || open > 0.01, |tab| {
                        tab.bg(token::raised().opacity(open))
                    })
            },
        )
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
        // A folder only says that something inside it changed.
        let badge = entry.badge.map(|badge| match entry.directory {
            true => div()
                .w(zpx(18.))
                .flex_none()
                .flex()
                .justify_center()
                .child(dot(badge_tint(badge)).size(zpx(5.))),
            false => badge_letter(badge),
        });
        let row = div()
            .id(("file", index))
            .relative()
            .h(zpx(theme::look::row() - 2.))
            .w_full()
            .pl(zpx(space::S8 + entry.depth as f32 * size::INDENT))
            .pr(zpx(space::S8))
            .flex()
            .items_center()
            .gap(zpx(space::S6))
            .rounded(zpx(size::CONTROL_RADIUS - 1.))
            .text_size(zpx(size::SMALL - 1.))
            .text_color(tint)
            .hover(|row| row.bg(token::raised()))
            .children(guides(entry.depth))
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
                    TREE_ICON,
                    if dim {
                        token::text_faint()
                    } else {
                        token::text_muted()
                    },
                )
            } else {
                crate::desktop::ui::components::file_glyph(&entry.path, TREE_ICON, dim)
            })
            .child(match editing {
                true => self
                    .file_edit_input(cx)
                    .map(IntoElement::into_any_element)
                    .unwrap_or_else(|| div().into_any_element()),
                false => div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis_middle()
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
            .relative()
            .h(zpx(theme::look::row() - 2.))
            .w_full()
            .pl(zpx(space::S8 + depth as f32 * size::INDENT))
            .pr(zpx(space::S6))
            .flex()
            .items_center()
            .gap(zpx(space::S6))
            .text_size(zpx(size::SMALL - 1.))
            .children(guides(depth))
            .child(div().w(zpx(size::ICON_SMALL)).flex_none())
            .child(glyph(
                if folder { icon::FOLDER } else { icon::FILE },
                TREE_ICON,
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

#[cfg(test)]
mod tests {
    use super::Labels;

    #[test]
    fn tabs_drop_names_as_the_panel_narrows() {
        let (names, counts) = ([34., 58., 50.], [0., 14., 0.]);
        assert_eq!(Labels::fit(379., &names, &counts), Labels::All);
        assert_eq!(Labels::fit(231., &names, &counts), Labels::Open);
        assert_eq!(Labels::fit(123., &names, &counts), Labels::None);
    }
}
