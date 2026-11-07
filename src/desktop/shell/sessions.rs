//! Opening, creating, and cycling sessions, and refreshing the workspace.
use super::Shell;
use crate::desktop::{
    PaneCommand,
    workspace::{self, Query, State},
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

    /// Live and recovered sessions of the focused space, plus the focused one.
    pub(super) fn tab_sessions(&self) -> Vec<workspace::Session> {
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
                    this.snapshot = snapshot;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Attach the pane to another session. The previous one detaches and keeps running.
    pub(super) fn open(&mut self, selector: String, window: &mut Window, cx: &mut Context<Self>) {
        if selector == self.focus {
            return;
        }
        let (terminal, subscriptions) =
            Self::attach(&self.root, &selector, &self.settings, window, cx);
        self.focus = selector;
        self.status = terminal.read(cx).status();
        self.terminal = terminal;
        self._subscriptions = subscriptions;
        self.error = None;
        self.refresh(cx);
        cx.notify();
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

    /// Expand or collapse a folder in Files.
    pub(super) fn toggle(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if !self.expanded.remove(&path) {
            self.expanded.insert(path);
        }
        self.refresh(cx);
    }
}
