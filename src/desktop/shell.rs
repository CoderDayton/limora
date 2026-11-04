//! Workspace state around the focused terminal; `chrome` draws it.
mod chrome;

use super::{
    PaneCommand, Status, TerminalView, names,
    settings::{self, Settings},
    theme::zoom,
    workspace::{self, Query, Snapshot, Space, State},
};
use gpui::{AppContext, Context, Entity, FocusHandle, KeyDownEvent, Subscription, Window, px};
use std::{
    collections::{HashMap, HashSet},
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
    /// Last title each session's program set while it was open.
    titles: HashMap<String, String>,
    /// Custom tab names, saved under the root.
    names: HashMap<String, String>,
    /// The tab being renamed and its draft.
    renaming: Option<(String, String)>,
    rename_focus: FocusHandle,
    _rename_blur: Subscription,
    settings: Settings,
    /// Focus outside the terminal, where zoom keys apply.
    chrome_focus: FocusHandle,
}

impl Shell {
    pub(super) fn new(
        root: PathBuf,
        focus: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let settings = settings::load();
        window.set_rem_size(px(zoom::rem(settings.ui_zoom)));
        let (terminal, subscriptions) = Self::attach(&root, &focus, settings, window, cx);
        let status = terminal.read(cx).status();
        let rename_focus = cx.focus_handle();
        let rename_blur = cx.on_blur(&rename_focus, window, |this, window, cx| {
            this.finish_rename(true, false, window, cx)
        });
        let names = names::load(&root);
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
            titles: HashMap::new(),
            names,
            renaming: None,
            rename_focus,
            _rename_blur: rename_blur,
            settings,
            chrome_focus: cx.focus_handle(),
        }
    }

    fn attach(
        root: &Path,
        selector: &str,
        settings: Settings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Entity<TerminalView>, [Subscription; 2]) {
        let terminal = cx.new(|cx| TerminalView::new(root, selector, settings, window, cx));
        // Output re-renders only the pane; the chrome follows status changes.
        let observe = cx.observe(&terminal, |this, terminal, cx| {
            let status = terminal.read(cx).status();
            if status != this.status {
                if let Some(title) = &status.title {
                    this.titles.insert(this.focus.clone(), title.clone());
                }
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
        let (terminal, subscriptions) =
            Self::attach(&self.root, &selector, self.settings, window, cx);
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

    fn tab_label(&self, session: &workspace::Session) -> String {
        names::label(
            self.names.get(&session.selector).map(String::as_str),
            self.titles.get(&session.selector).map(String::as_str),
            &session.program,
        )
        .to_owned()
    }

    fn start_rename(
        &mut self,
        session: &workspace::Session,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.renaming = Some((session.selector.clone(), self.tab_label(session)));
        window.focus(&self.rename_focus);
        cx.notify();
    }

    /// Commit or drop the draft. An empty name restores the automatic label.
    fn finish_rename(
        &mut self,
        commit: bool,
        refocus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((selector, draft)) = self.renaming.take() else {
            return;
        };
        let current = self
            .snapshot
            .session(&selector)
            .map(|(_, session)| self.tab_label(session));
        // An untouched draft must not freeze the automatic label as a custom name.
        if commit && current.as_deref() != Some(draft.trim()) {
            let draft = draft.trim();
            if draft.is_empty() {
                self.names.remove(&selector);
            } else {
                self.names.insert(selector, draft.to_owned());
            }
            if let Err(error) = names::save(&self.root, &self.names) {
                self.error = Some(format!("Rename not saved: {error:#}"));
            }
        }
        if refocus {
            self.terminal.read(cx).focus(window);
        }
        cx.notify();
    }

    fn rename_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        match keystroke.key.as_str() {
            "enter" => self.finish_rename(true, true, window, cx),
            "escape" => self.finish_rename(false, true, window, cx),
            key => {
                if let Some((_, draft)) = &mut self.renaming
                    && !keystroke.modifiers.control
                    && !keystroke.modifiers.platform
                    && names::edit(draft, key, keystroke.key_char.as_deref())
                {
                    cx.notify();
                }
            }
        }
        cx.stop_propagation();
    }

    /// Ctrl+= / Ctrl+- / Ctrl+0 outside the terminal, which owns those keys.
    fn zoom_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        // The terminal can let keys bubble (e.g. during IME composition).
        if !keystroke.modifiers.control
            || keystroke.modifiers.alt
            || self.terminal.read(cx).focused(window)
        {
            return;
        }
        let zoom = match keystroke.key.as_str() {
            "=" | "+" => self.settings.ui_zoom + zoom::STEP,
            "-" => self.settings.ui_zoom - zoom::STEP,
            "0" => 1.,
            _ => return,
        };
        self.set_zoom(zoom, window, cx);
        cx.stop_propagation();
    }

    fn set_zoom(&mut self, value: f32, window: &mut Window, cx: &mut Context<Self>) {
        let value = zoom::clamp(value);
        if value == self.settings.ui_zoom {
            return;
        }
        self.settings.ui_zoom = value;
        window.set_rem_size(px(zoom::rem(self.settings.ui_zoom)));
        if let Err(error) = settings::save(&self.settings) {
            self.error = Some(format!("Zoom not saved: {error:#}"));
        }
        cx.notify();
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
