//! Workspace chrome around the focused terminal: spaces and agents on the left,
//! tabs on top, the framed pane, the Files panel, and a status bar.
use super::{
    PaneCommand, Status, TerminalView,
    theme::{self, color, icon},
    workspace::{self, Badge, Entry, Query, Snapshot, Space, State},
};
use crate::core::client::Phase;
use gpui::{
    AnyElement, Context, Entity, FontWeight, Hsla, IntoElement, ParentElement, Render,
    SharedString, Styled, Subscription, Window, div, prelude::*, px,
};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    time::Duration,
};

const REFRESH: Duration = Duration::from_secs(3);

pub(super) struct Shell {
    root: PathBuf,
    focus: String,
    terminal: Entity<TerminalView>,
    status: Status,
    _subscriptions: [Subscription; 2],
    snapshot: Snapshot,
    expanded: HashSet<PathBuf>,
    sidebar: bool,
    files: bool,
    refreshes: u64,
    error: Option<String>,
}

impl Shell {
    pub(super) fn new(
        root: PathBuf,
        focus: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (terminal, subscriptions) = Self::attach(&root, &focus, window, cx);
        let status = terminal.read(cx).status();
        cx.spawn(async move |this, cx| {
            loop {
                if this.update(cx, |this, cx| this.refresh(cx)).is_err() {
                    break;
                }
                cx.background_executor().timer(REFRESH).await;
            }
        })
        .detach();
        Self {
            root,
            focus,
            terminal,
            status,
            _subscriptions: subscriptions,
            snapshot: Snapshot::default(),
            expanded: HashSet::new(),
            sidebar: true,
            files: true,
            refreshes: 0,
            error: None,
        }
    }

    fn attach(
        root: &Path,
        selector: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Entity<TerminalView>, [Subscription; 2]) {
        let terminal = cx.new(|cx| TerminalView::new(root, selector, window, cx));
        // Output re-renders only the pane; the chrome follows status changes.
        let observe = cx.observe(&terminal, |this, terminal, cx| {
            let status = terminal.read(cx).status();
            if status != this.status {
                let moved = status.reported != this.status.reported;
                this.status = status;
                if moved {
                    this.refresh(cx);
                }
                cx.notify();
            }
        });
        let commands = cx.subscribe_in(&terminal, window, |this, _, command, window, cx| {
            this.command(*command, window, cx)
        });
        (terminal, [observe, commands])
    }

    fn command(&mut self, command: PaneCommand, window: &mut Window, cx: &mut Context<Self>) {
        match command {
            PaneCommand::NewTab => self.new_tab(window, cx),
            PaneCommand::ToggleSidebar => self.sidebar = !self.sidebar,
            PaneCommand::ToggleFiles => self.files = !self.files,
            PaneCommand::CycleTab(step) => {
                let tabs = self.tab_sessions();
                if let Some(index) = tabs.iter().position(|s| s.selector == self.focus) {
                    let next = (index as isize + step).rem_euclid(tabs.len() as isize) as usize;
                    let selector = tabs[next].selector.clone();
                    self.open(selector, window, cx);
                }
            }
        }
        cx.notify();
    }

    /// Live and recovered sessions of the focused space, plus the focused one.
    fn tab_sessions(&self) -> Vec<workspace::Session> {
        self.current_space()
            .map(|space| {
                space
                    .sessions
                    .iter()
                    .filter(|s| s.state != State::Ended || s.selector == self.focus)
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.refreshes += 1;
        let generation = self.refreshes;
        let query = Query {
            root: self.root.clone(),
            focus: self.focus.clone(),
            reported: self.status.reported.clone(),
            expanded: self.expanded.clone(),
        };
        cx.spawn(async move |this, cx| {
            let snapshot = cx
                .background_executor()
                .spawn(async move { workspace::gather(query) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.refreshes == generation {
                    this.snapshot = snapshot;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Attach the pane to another session. The previous one detaches and keeps running.
    fn open(&mut self, selector: String, window: &mut Window, cx: &mut Context<Self>) {
        if selector == self.focus {
            return;
        }
        let (terminal, subscriptions) = Self::attach(&self.root, &selector, window, cx);
        self.focus = selector;
        self.status = terminal.read(cx).status();
        self.terminal = terminal;
        self._subscriptions = subscriptions;
        self.error = None;
        self.refresh(cx);
        cx.notify();
    }

    fn open_space(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(space) = self.snapshot.spaces.get(index) else {
            return;
        };
        let pick = space
            .sessions
            .iter()
            .rev()
            .find(|s| s.state == State::Live)
            .or_else(|| space.sessions.last())
            .map(|s| s.selector.clone());
        if let Some(selector) = pick {
            self.open(selector, window, cx);
        }
    }

    fn new_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let cwd = self
            .current_space()
            .map(|space| space.path.clone())
            .or_else(|| self.snapshot.cwd.clone());
        let root = self.root.clone();
        cx.spawn_in(window, async move |this, cx| {
            let started = cx
                .background_executor()
                .spawn(async move {
                    let size = crate::terminal::Size::new(80, 24)?;
                    crate::app::start_session(&root, cwd, size, None, Vec::new())
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| match started {
                Ok(value) => {
                    let selector = value["directory"]
                        .as_str()
                        .and_then(|directory| Path::new(directory).file_name())
                        .map(|name| name.to_string_lossy().into_owned());
                    if let Some(selector) = selector {
                        this.open(selector, window, cx);
                    }
                }
                Err(error) => {
                    this.error = Some(format!("New tab failed: {error:#}"));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn toggle(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if !self.expanded.remove(&path) {
            self.expanded.insert(path);
        }
        self.refresh(cx);
    }

    fn current_space(&self) -> Option<&Space> {
        self.snapshot.session(&self.focus).map(|(space, _)| space)
    }

    fn cwd(&self) -> Option<PathBuf> {
        self.snapshot
            .cwd
            .clone()
            .or_else(|| self.status.reported.clone())
    }
}

fn mono_label(text: &'static str) -> impl IntoElement {
    div()
        .font_family(theme::MONO)
        .text_size(px(10.5))
        .text_color(color(theme::MUTED))
        .child(text)
}

fn glyph(icon: &'static str, size: f32, tint: Hsla) -> impl IntoElement {
    div()
        .flex_none()
        .font_family(theme::TERMINAL)
        .text_size(px(size))
        .text_color(tint)
        .child(icon)
}

fn tilde(path: &Path) -> String {
    match std::env::var_os("HOME").map(PathBuf::from) {
        Some(home) if path.starts_with(&home) => {
            format!(
                "~{}",
                path.display().to_string()[home.display().to_string().len()..].to_owned()
            )
        }
        _ => path.display().to_string(),
    }
}

fn folder_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into(),
    )
}

fn state_tint(state: State) -> Hsla {
    match state {
        State::Live => color(theme::SUBTLE),
        State::Ended => color(theme::FAINT),
        State::Recovered => color(theme::WARN),
    }
}

impl Shell {
    fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let focused_space = self.current_space().map(|space| space.path.clone());
        let spaces = self
            .snapshot
            .spaces
            .iter()
            .enumerate()
            .map(|(index, space)| {
                let selected = Some(&space.path) == focused_space.as_ref();
                let live = space.count(State::Live);
                let initial = space
                    .name
                    .chars()
                    .next()
                    .unwrap_or('?')
                    .to_uppercase()
                    .to_string();
                div()
                    .id(SharedString::from(format!("space-{index}")))
                    .mx(px(8.))
                    .px(px(8.))
                    .h(px(30.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .rounded(px(7.))
                    .cursor_pointer()
                    .when(selected, |row| row.bg(color(theme::SELECTED)))
                    .hover(|row| row.bg(color(theme::RAISED)))
                    .child(
                        div()
                            .size(px(18.))
                            .flex_none()
                            .rounded(px(5.))
                            .bg(theme::badge(&space.name))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(10.5))
                            .font_weight(FontWeight::BOLD)
                            .text_color(color(0xffffff))
                            .child(initial),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(color(if selected { theme::TEXT } else { theme::SUBTLE }))
                            .child(space.name.clone()),
                    )
                    .when(live > 0, |row| {
                        row.child(
                            div()
                                .font_family(theme::MONO)
                                .text_size(px(10.5))
                                .text_color(color(theme::MUTED))
                                .child(live.to_string()),
                        )
                    })
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.open_space(index, window, cx)),
                    )
            })
            .collect::<Vec<_>>();
        let core = match &self.snapshot.core_error {
            None => (theme::OK, "core".to_owned()),
            Some(_) => (theme::DANGER, "core unreachable".to_owned()),
        };
        div()
            .w(px(248.))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .border_r_1()
            .border_color(color(theme::BORDER))
            .child(
                div()
                    .h(px(46.))
                    .flex_none()
                    .px(px(16.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(
                                div()
                                    .size(px(20.))
                                    .rounded(px(6.))
                                    .bg(color(theme::ACCENT))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(11.))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(color(theme::APP))
                                    .child("L"),
                            )
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Limora"),
                            ),
                    )
                    .child(
                        self.icon_button("hide-sidebar", icon::SIDEBAR, cx, |this, _, cx| {
                            this.sidebar = false;
                            cx.notify();
                        }),
                    ),
            )
            .child(
                div()
                    .px(px(16.))
                    .pt(px(10.))
                    .pb(px(6.))
                    .child(mono_label("SPACES")),
            )
            .child(
                div()
                    .id("spaces")
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .overflow_y_scroll()
                    .max_h(px(360.))
                    .children(spaces)
                    .when(self.snapshot.spaces.is_empty(), |list| {
                        list.child(
                            div()
                                .px(px(16.))
                                .text_size(px(12.))
                                .text_color(color(theme::MUTED))
                                .child("No sessions yet"),
                        )
                    }),
            )
            .child(div().flex_1())
            .child(
                div()
                    .border_t_1()
                    .border_color(color(theme::BORDER))
                    .px(px(16.))
                    .pt(px(12.))
                    .pb(px(14.))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(mono_label("AGENTS"))
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .gap(px(10.))
                            .child(glyph(icon::AGENT, 16., color(theme::FAINT)))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.))
                                    .child(
                                        div()
                                            .text_size(px(12.5))
                                            .text_color(color(theme::SUBTLE))
                                            .child("No agents reporting"),
                                    )
                                    .child(
                                        div()
                                            .font_family(theme::MONO)
                                            .text_size(px(10.5))
                                            .text_color(color(theme::MUTED))
                                            .child("waiting for status reports"),
                                    ),
                            ),
                    ),
            )
            .child(
                div()
                    .h(px(36.))
                    .flex_none()
                    .px(px(16.))
                    .border_t_1()
                    .border_color(color(theme::BORDER))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .font_family(theme::MONO)
                    .text_size(px(10.5))
                    .text_color(color(theme::MUTED))
                    .child(
                        div()
                            .size(px(6.))
                            .flex_none()
                            .rounded_full()
                            .bg(color(core.0)),
                    )
                    .child(core.1)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(color(theme::FAINT))
                            .child(tilde(&self.root)),
                    ),
            )
    }

    fn icon_button(
        &self,
        id: &'static str,
        icon: &'static str,
        cx: &mut Context<Self>,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> impl IntoElement {
        div()
            .id(id)
            .size(px(26.))
            .flex_none()
            .rounded(px(6.))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(|button| button.bg(color(theme::RAISED)))
            .child(glyph(icon, 15., color(theme::MUTED)))
            .on_click(cx.listener(move |this, _, window, cx| action(this, window, cx)))
    }

    fn tabs(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let tabs = self
            .tab_sessions()
            .into_iter()
            .enumerate()
            .map(|(index, session)| {
                let active = session.selector == self.focus;
                let selector = session.selector.clone();
                div()
                    .id(SharedString::from(format!("tab-{}", session.selector)))
                    .h(px(28.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .rounded(px(7.))
                    .cursor_pointer()
                    .text_size(px(12.5))
                    .text_color(color(if active { theme::TEXT } else { theme::MUTED }))
                    .when(active, |tab| tab.bg(color(theme::SELECTED)))
                    .hover(|tab| tab.bg(color(theme::RAISED)))
                    .child(glyph(icon::TERMINAL, 14., state_tint(session.state)))
                    .child((index + 1).to_string())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open(selector.clone(), window, cx)
                    }))
            })
            .collect::<Vec<_>>();
        let files = self.files;
        div()
            .h(px(46.))
            .flex_none()
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(4.))
            .when(!self.sidebar, |strip| {
                strip.child(
                    self.icon_button("show-sidebar", icon::SIDEBAR, cx, |this, _, cx| {
                        this.sidebar = true;
                        cx.notify();
                    }),
                )
            })
            .children(tabs)
            .child(
                self.icon_button("new-tab", icon::PLUS, cx, |this, window, cx| {
                    this.new_tab(window, cx)
                }),
            )
            .child(div().flex_1())
            .child(
                div()
                    .id("files-toggle")
                    .h(px(28.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .rounded(px(7.))
                    .cursor_pointer()
                    .text_size(px(12.5))
                    .text_color(color(if files { theme::TEXT } else { theme::MUTED }))
                    .when(files, |button| button.bg(color(theme::SELECTED)))
                    .hover(|button| button.bg(color(theme::RAISED)))
                    .child(glyph(icon::FILE, 13., color(theme::MUTED)))
                    .child("Files")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.files = !this.files;
                        cx.notify();
                    })),
            )
    }

    fn pane(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.terminal.read(cx).focused(window);
        let program = self
            .snapshot
            .session(&self.focus)
            .map(|(_, session)| session.program.clone())
            .unwrap_or_else(|| "terminal".into());
        let (chip, tint) = match self.status.phase {
            Phase::Connecting => ("CONNECTING", theme::MUTED),
            Phase::Live => ("LIVE", theme::OK),
            Phase::Reconnecting => ("RECONNECTING", theme::WARN),
            Phase::Ended => ("ENDED", theme::MUTED),
            Phase::Offline => ("RECOVERED", theme::WARN),
            Phase::Failed => ("FAILED", theme::DANGER),
        };
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .rounded(px(10.))
            .border_1()
            .border_color(color(if focused {
                theme::ACCENT
            } else {
                theme::BORDER
            }))
            .bg(color(theme::PANE))
            .overflow_hidden()
            .child(
                div()
                    .h(px(34.))
                    .flex_none()
                    .px(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .border_b_1()
                    .border_color(color(theme::BORDER))
                    .child(glyph(icon::TERMINAL, 14., color(theme::MUTED)))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .child(program),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_family(theme::MONO)
                            .text_size(px(11.))
                            .text_color(color(theme::MUTED))
                            .child(self.cwd().map(|cwd| tilde(&cwd)).unwrap_or_default()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .h(px(20.))
                            .px(px(8.))
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .rounded_full()
                            .border_1()
                            .border_color(color(theme::BORDER))
                            .font_family(theme::MONO)
                            .text_size(px(9.5))
                            .text_color(color(theme::SUBTLE))
                            .child(div().size(px(6.)).rounded_full().bg(color(tint)))
                            .child(chip),
                    ),
            )
            .child(div().flex_1().min_h_0().child(self.terminal.clone()))
    }

    fn files_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let title = self.cwd().map(|cwd| folder_name(&cwd)).unwrap_or_default();
        let rows: Vec<_> = self
            .snapshot
            .files
            .iter()
            .enumerate()
            .map(|(index, entry)| self.file_row(index, entry, cx))
            .collect();
        div()
            .w(px(288.))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .rounded(px(10.))
            .border_1()
            .border_color(color(theme::BORDER))
            .bg(color(theme::PANE))
            .overflow_hidden()
            .child(
                div()
                    .px(px(14.))
                    .pt(px(10.))
                    .pb(px(10.))
                    .border_b_1()
                    .border_color(color(theme::BORDER))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(mono_label("FILES"))
                            .child(self.icon_button(
                                "refresh-files",
                                icon::REFRESH,
                                cx,
                                |this, _, cx| this.refresh(cx),
                            )),
                    )
                    .child(
                        div()
                            .font_family(theme::SERIF)
                            .text_size(px(19.))
                            .truncate()
                            .child(title),
                    ),
            )
            .child(
                div()
                    .id("file-tree")
                    .flex_1()
                    .min_h_0()
                    .py(px(6.))
                    .overflow_y_scroll()
                    .children(rows)
                    .when(self.snapshot.files.is_empty(), |tree| {
                        tree.child(
                            div()
                                .px(px(14.))
                                .text_size(px(12.))
                                .text_color(color(theme::MUTED))
                                .child("No folder to show"),
                        )
                    }),
            )
    }

    fn file_row(&self, index: usize, entry: &Entry, cx: &mut Context<Self>) -> AnyElement {
        let tint = color(if entry.ignored {
            theme::FAINT
        } else {
            theme::SUBTLE
        });
        let badge = entry.badge.map(|badge| {
            let tint = match badge {
                Badge::Modified => theme::WARM,
                Badge::Added | Badge::Untracked => theme::OK,
                Badge::Deleted | Badge::Conflicted => theme::DANGER,
            };
            div()
                .font_family(theme::MONO)
                .text_size(px(10.5))
                .text_color(color(tint))
                .child(badge.letter())
        });
        let row = div()
            .id(SharedString::from(format!("file-{index}")))
            .h(px(24.))
            .pl(px(10. + entry.depth as f32 * 14.))
            .pr(px(12.))
            .flex()
            .items_center()
            .gap(px(6.))
            .text_size(px(12.5))
            .text_color(tint)
            .hover(|row| row.bg(color(theme::RAISED)))
            .child(div().w(px(12.)).flex_none().when(entry.directory, |slot| {
                slot.child(glyph(
                    if entry.expanded {
                        icon::CHEVRON_DOWN
                    } else {
                        icon::CHEVRON_RIGHT
                    },
                    11.,
                    color(theme::FAINT),
                ))
            }))
            .child(glyph(
                if entry.directory {
                    icon::FOLDER
                } else {
                    icon::FILE
                },
                14.,
                color(if entry.ignored {
                    theme::FAINT
                } else {
                    theme::MUTED
                }),
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .when(entry.ignored, |name| name.italic())
                    .child(entry.name.clone()),
            )
            .children(badge);
        if entry.directory {
            let path = entry.path.clone();
            row.cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| this.toggle(path.clone(), cx)))
                .into_any_element()
        } else {
            row.into_any_element()
        }
    }

    fn status_bar(&self) -> impl IntoElement {
        let cwd = self.cwd();
        let git = &self.snapshot.git;
        let notice = self.error.clone().or_else(|| self.status.notice.clone());
        div()
            .h(px(30.))
            .flex_none()
            .px(px(14.))
            .flex()
            .items_center()
            .gap(px(16.))
            .border_t_1()
            .border_color(color(theme::BORDER))
            .text_size(px(11.5))
            .text_color(color(theme::MUTED))
            .when_some(cwd, |bar, cwd| {
                bar.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(glyph(icon::FOLDER, 13., color(theme::MUTED)))
                        .child(folder_name(&cwd)),
                )
            })
            .when_some(git.branch.clone(), |bar, branch| {
                bar.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(glyph(icon::BRANCH, 13., color(theme::MUTED)))
                        .child(branch),
                )
            })
            .when(git.changed > 0, |bar| {
                bar.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_color(color(theme::WARM))
                        .child(glyph(icon::PENCIL, 13., color(theme::WARM)))
                        .child(git.changed.to_string()),
                )
            })
            .child(div().flex_1())
            .when_some(notice, |bar, notice| {
                bar.child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(color(theme::SUBTLE))
                        .child(notice),
                )
            })
            .when_some(self.status.grid, |bar, grid| {
                bar.child(
                    div()
                        .flex_none()
                        .font_family(theme::MONO)
                        .text_size(px(10.5))
                        .child(format!("{} × {}", grid.cols, grid.rows)),
                )
            })
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .bg(color(theme::APP))
            .font_family(theme::SANS)
            .text_size(px(13.))
            .text_color(color(theme::TEXT))
            .when(self.sidebar, |root| root.child(self.sidebar(cx)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .child(self.tabs(cx))
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .px(px(10.))
                            .pb(px(10.))
                            .flex()
                            .gap(px(10.))
                            .child(self.pane(window, cx))
                            .when(self.files, |body| body.child(self.files_panel(cx))),
                    )
                    .child(self.status_bar()),
            )
    }
}
