//! Opening, creating, and cycling sessions, and refreshing the workspace.
use super::{Pane, Shell};
use crate::{
    core::worker::protocol::{self, Request},
    desktop::{
        PaneCommand,
        workspace::{self, Query, State},
    },
};
use gpui::{Context, Window};
use std::path::{Path, PathBuf};

impl Shell {
    pub(super) fn command(
        &mut self,
        command: PaneCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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

    /// Scroll the focused tab into view once each time focus moves, so the
    /// periodic refresh never fights a manual scroll. A tab already in view
    /// leaves the strip alone; scrolling it would nudge every tab by the
    /// strip's sub-pixel overflow.
    fn reveal_tab(&mut self) {
        if self.scrolled_to.as_ref() == Some(&self.focus) {
            return;
        }
        let tabs = self.tab_sessions();
        let Some(index) = tabs.iter().position(|s| s.selector == self.focus) else {
            return;
        };
        // Before the tab is laid out GPUI cannot place it; retry then.
        let Some(item) = self.tab_scroll.bounds_for_item(index) else {
            return;
        };
        let view = self.tab_scroll.bounds();
        let offset = self.tab_scroll.offset().x;
        let slack = gpui::px(1.);
        if item.left() + offset < view.left() - slack
            || item.right() + offset > view.right() + slack
        {
            self.tab_scroll.scroll_to_item(index);
        }
        self.scrolled_to = Some(self.focus.clone());
    }

    /// Live and recovered sessions of the focused space, plus ended ones
    /// already shown this run.
    pub(super) fn tab_sessions(&self) -> Vec<workspace::Session> {
        self.current_space()
            .map(|space| {
                space
                    .sessions
                    .iter()
                    .filter(|s| {
                        s.state != State::Ended
                            || s.selector == self.focus
                            || self.kept.contains(&s.selector)
                    })
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    }

    pub(super) fn refresh(&mut self, cx: &mut Context<Self>) {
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
                    this.apply(snapshot);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn apply(&mut self, snapshot: workspace::Snapshot) {
        self.snapshot = snapshot;
        // A session id from the command line becomes its selector.
        if let Some((space, session)) = self.snapshot.session(&self.focus) {
            self.space_path = Some(space.path.clone());
            let selector = session.selector.clone();
            if let Some(pane) = self.panes.remove(&self.focus) {
                self.panes.insert(selector.clone(), pane);
            }
            if self.kept.remove(&self.focus) {
                self.kept.insert(selector.clone());
            }
            self.focus = selector;
        }
        self.drop_ended_panes();
        self.reveal_tab();
    }

    /// Show another session. Its pane is attached on first open and stays
    /// attached while hidden, at the visible pane's size.
    pub(super) fn open(&mut self, selector: String, window: &mut Window, cx: &mut Context<Self>) {
        if selector == self.focus {
            return;
        }
        let terminal = match self.panes.get(&selector) {
            Some(pane) => pane.view.clone(),
            None => {
                let (view, subscriptions) =
                    Self::attach(&self.root, &selector, &self.settings, window, cx);
                let pane = Pane {
                    view: view.clone(),
                    _subscriptions: subscriptions,
                };
                self.panes.insert(selector.clone(), pane);
                view
            }
        };
        terminal.read(cx).focus(window);
        self.kept.insert(selector.clone());
        self.focus = selector;
        self.status = terminal.read(cx).status();
        self.terminal = terminal;
        self.error = None;
        self.refresh(cx);
        cx.notify();
    }

    /// Detach panes whose session has ended or gone, except the visible one.
    fn drop_ended_panes(&mut self) {
        let snapshot = &self.snapshot;
        let focus = &self.focus;
        self.panes.retain(|selector, _| {
            selector == focus
                || snapshot
                    .session(selector)
                    .is_some_and(|(_, session)| session.state != State::Ended)
        });
    }

    pub(super) fn open_space(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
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

    pub(super) fn new_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let cwd = self
            .current_space()
            .map(|space| space.path.clone())
            .or_else(|| self.snapshot.cwd.clone());
        let root = self.root.clone();
        let size = self.pane_size;
        cx.spawn_in(window, async move |this, cx| {
            let started = cx
                .background_executor()
                .spawn(async move {
                    // Starting at the pane's grid spares the shell a redraw.
                    let size = match size {
                        Some(size) => size,
                        None => crate::terminal::Size::new(80, 24)?,
                    };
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

    /// End a tab's session if it is still live. Closing the focused tab moves
    /// to its neighbour, or to a new tab when it was the last one.
    pub(super) fn close_tab(
        &mut self,
        selector: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if selector == self.focus {
            let tabs = self.tab_sessions();
            let index = tabs.iter().position(|s| s.selector == selector);
            let neighbour = index
                .and_then(|index| {
                    tabs.get(index + 1)
                        .or(index.checked_sub(1).and_then(|i| tabs.get(i)))
                })
                .map(|s| s.selector.clone());
            match neighbour {
                Some(next) => self.open(next, window, cx),
                None => self.new_tab(window, cx),
            }
        }
        self.kept.remove(&selector);
        let live = self
            .snapshot
            .session(&selector)
            .is_some_and(|(_, session)| session.state == State::Live);
        if !live {
            cx.notify();
            return;
        }
        let directory = self.root.join(&selector);
        cx.spawn(async move |this, cx| {
            let ended = cx
                .background_executor()
                .spawn(async move { protocol::request(&directory, Request::Terminate) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Err(error) = ended {
                    this.error = Some(format!("Close tab failed: {error:#}"));
                }
                this.refresh(cx);
            });
        })
        .detach();
    }

    /// Expand or collapse a folder in Files.
    pub(super) fn toggle(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if !self.expanded.remove(&path) {
            self.expanded.insert(path);
        }
        self.refresh(cx);
    }
}
