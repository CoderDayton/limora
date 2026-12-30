//! Opening, creating, and cycling sessions, and refreshing the workspace.
pub(crate) mod menu;
pub(crate) mod revive;
pub(crate) mod startup;

use super::tabs::{Axis, Mode, Tab, names};
use crate::{
    client::Phase,
    desktop::{
        files::tabs as file_tabs,
        shell::{Dialog, Pane, Shell},
        terminal::PaneCommand,
        workspace::{self, State},
    },
    worker::protocol::{self, Request},
};
use gpui::{Context, Window};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

impl Shell {
    pub(super) fn command(
        &mut self,
        command: PaneCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match command {
            PaneCommand::NewTab => self.new_session(None, window, cx),
            PaneCommand::Split { stacked } => {
                let axis = if stacked { Axis::Column } else { Axis::Row };
                self.new_session(Some(axis), window, cx);
            }
            PaneCommand::ClosePane => {
                if !self.focus.is_empty() {
                    self.end_session(self.focus.clone(), window, cx);
                }
            }
            PaneCommand::ToggleSidebar => self.sidebar = !self.sidebar,
            PaneCommand::ToggleFiles => self.files = !self.files,
            PaneCommand::CycleTab(step) => {
                let tabs = self.space_tabs();
                let active = self.active_tab();
                if let Some(index) = tabs.iter().position(|&tab| Some(tab) == active) {
                    let next = (index as isize + step).rem_euclid(tabs.len() as isize) as usize;
                    let selector = self.tabs[tabs[next]].focus.clone();
                    self.open(selector, window, cx);
                }
            }
            PaneCommand::CyclePane(step) => {
                if let Some(index) = self.active_tab() {
                    let next = self.tabs[index].neighbour(step).to_owned();
                    self.open(next, window, cx);
                }
            }
            PaneCommand::ToggleLayout => {
                if let Some(index) = self.active_tab() {
                    self.tabs[index].toggle_mode();
                    self.reveal_pane();
                }
            }
            PaneCommand::ZoomIn | PaneCommand::ZoomOut | PaneCommand::ZoomReset => {
                self.zoom(command, window, cx)
            }
            PaneCommand::ZoomTerminal(step) => self.zoom_terminal(step, window, cx),
            PaneCommand::OpenSettings => self.show_dialog(Dialog::Settings, window, cx),
            // The shell handles clicks where it knows which pane was hit.
            PaneCommand::Activate
            | PaneCommand::Hovered
            | PaneCommand::Bell
            | PaneCommand::Grab
            | PaneCommand::ShowSource(_) => {}
        }
        cx.notify();
    }

    /// The tab holding the focused pane.
    pub(super) fn active_tab(&self) -> Option<usize> {
        self.tabs.iter().position(|tab| tab.contains(&self.focus))
    }

    /// The focused space's tabs, by index into `tabs`, in strip order.
    pub(super) fn space_tabs(&self) -> Vec<usize> {
        let space = self.space_now();
        (0..self.tabs.len())
            .filter(|&index| {
                let tab = &self.tabs[index];
                // A tab whose space is not known yet shows where it was made.
                tab.space.is_none() || tab.space == space
            })
            .collect()
    }

    /// The tabs of the space at `path`, focused or not, in strip order.
    pub(super) fn tabs_of(&self, path: &Path) -> Vec<usize> {
        if self.space_now().as_deref() == Some(path) {
            return self.space_tabs();
        }
        (0..self.tabs.len())
            .filter(|&index| self.tabs[index].space.as_deref() == Some(path))
            .collect()
    }

    /// Focus is moving to the space at `entered`: its card opens, and the
    /// space left behind stays open unless it was folded.
    pub(super) fn leave_for(&mut self, entered: &Path) {
        let left = self.space_now();
        if left.as_deref() == Some(entered) {
            return;
        }
        if let Some(left) = left.filter(|left| !self.folded.contains(left)) {
            self.unfolded.insert(left);
        }
        self.folded.remove(entered);
        self.unfolded.insert(entered.to_owned());
    }

    /// The focused space's folder, before the snapshot knows its session too.
    pub(super) fn space_now(&self) -> Option<PathBuf> {
        self.current_space()
            .map(|space| space.path.clone())
            .or_else(|| self.space_path.clone())
    }

    /// The panes on screen: the active tab's, or only its maximized one.
    pub(super) fn shown_panes(&self) -> Vec<String> {
        let Some(tab) = self.active_tab().map(|index| &self.tabs[index]) else {
            return Vec::new();
        };
        match self.maximized.as_deref().filter(|pane| tab.contains(pane)) {
            Some(pane) => vec![pane.to_owned()],
            None => tab.panes().into_iter().map(str::to_owned).collect(),
        }
    }

    /// Bring the focused pane into view on a scrolling tab's strip, once the
    /// strip is next laid out.
    pub(super) fn reveal_pane(&self) {
        self.pane_reveal.set(true);
    }

    /// Scroll the focused tab into view once each time focus moves, so the
    /// periodic refresh never fights a manual scroll. A tab already in view
    /// leaves the strip alone; scrolling it would nudge every tab by the
    /// strip's sub-pixel overflow.
    fn reveal_tab(&mut self) {
        if self.scrolled_to.as_ref() == Some(&self.focus) {
            return;
        }
        let active = self.active_tab();
        let Some(index) = self
            .space_tabs()
            .iter()
            .position(|&tab| Some(tab) == active)
        else {
            return;
        };
        // Before the tab is laid out GPUI cannot place it; retry then.
        if reveal_item(&self.tab_scroll, index) {
            self.scrolled_to = Some(self.focus.clone());
        }
    }

    pub(super) fn refresh(&mut self, cx: &mut Context<Self>) {
        self.refresh_sessions(cx);
        self.read_soon(cx);
    }

    pub(super) fn refresh_sessions(&mut self, cx: &mut Context<Self>) {
        self.refreshes += 1;
        let generation = self.refreshes;
        let query = self.query();
        cx.spawn(async move |this, cx| {
            let snapshot = cx
                .background_executor()
                .spawn(async move { workspace::sessions(&query) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.refreshes == generation {
                    this.apply(snapshot, cx);
                    this.share_cwds(cx);
                    this.read_if_moved(cx);
                    this.read_worktrees(cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Give each pane its session's folder and process, so relative paths
    /// and Claude Code's pasted images in its text resolve as links.
    fn share_cwds(&self, cx: &mut Context<Self>) {
        for (selector, pane) in &self.panes {
            if let Some((_, session)) = self.snapshot.session(selector) {
                let (cwd, pid) = (session.cwd.clone(), session.pid);
                pane.view.update(cx, |view, _| view.set_session(cwd, pid));
            }
        }
    }

    /// When a program leaves the front of its shell, the title it set no
    /// longer names the session.
    fn note_exited_programs(&mut self) {
        for session in self
            .snapshot
            .spaces
            .iter()
            .chain([&self.snapshot.floating])
            .flat_map(|space| &space.sessions)
        {
            let front = crate::desktop::shell::format::front_program(session);
            let was = self
                .fronts
                .insert(session.selector.clone(), front.to_owned());
            if front != session.program {
                self.stale_titles.remove(&session.selector);
            } else if was.is_some_and(|was| was != session.program) {
                let title = self.titles.get(&session.selector).unwrap_or(&session.title);
                self.stale_titles
                    .insert(session.selector.clone(), title.clone());
            }
        }
    }

    fn apply(&mut self, snapshot: workspace::Snapshot, cx: &mut Context<Self>) {
        self.snapshot.spaces = snapshot.spaces;
        self.snapshot.floating = snapshot.floating;
        self.watch_repositories(cx);
        self.snapshot.core_error = snapshot.core_error;
        self.note_exited_programs();
        // A session id from the command line becomes its selector.
        if let Some((space, session)) = self.snapshot.session(&self.focus) {
            self.space_path = Some(space.path.clone());
            let selector = session.selector.clone();
            if let Some(pane) = self.panes.remove(&self.focus) {
                self.panes.insert(selector.clone(), pane);
            }
            for tab in &mut self.tabs {
                tab.rename(&self.focus, &selector);
            }
            self.focus = selector;
        }
        // A session the snapshot never lists keeps the space it was made in,
        // instead of showing in every space.
        let here = self.space_now();
        for tab in &mut self.tabs {
            if tab.space.is_none() {
                tab.space = self
                    .snapshot
                    .session(&tab.focus)
                    .map(|(space, _)| space.path.clone())
                    .or_else(|| here.clone());
            }
        }
        self.follow_replaced(&snapshot.replaced, cx);
        self.drop_ended_shells();
        self.close_ended_floating(cx);
        self.tab_new_sessions();
        self.drop_ended_panes();
        self.reveal_tab();
    }

    /// A running session in no tab, such as one started outside the window,
    /// gets a tab of its own unless its pane was closed.
    fn tab_new_sessions(&mut self) {
        let loose: Vec<Tab> = self
            .snapshot
            .spaces
            .iter()
            .flat_map(|space| space.sessions.iter().map(move |s| (space, s)))
            .filter(|(_, s)| s.state != State::Ended && !self.closed.contains(&s.selector))
            .filter(|(_, s)| !self.tabs.iter().any(|tab| tab.contains(&s.selector)))
            .map(|(space, s)| Tab::new(s.selector.clone(), Some(space.path.clone())))
            .collect();
        self.tabs.extend(loose);
    }

    /// Ended shells leave their tabs; the focused one leaves through
    /// [`Self::close_ended_shell`], which can move focus.
    /// Open commit diff tabs: key, folder and commit.
    pub(super) fn commit_diffs(&self) -> Vec<(String, PathBuf, String)> {
        self.tabs
            .iter()
            .flat_map(Tab::panes)
            .filter_map(|pane| match crate::desktop::views::diff::parse_key(pane)? {
                (cwd, crate::desktop::git::diff::Source::Commit(id)) => {
                    Some((pane.to_owned(), cwd.to_owned(), id))
                }
                _ => None,
            })
            .collect()
    }

    fn drop_ended_shells(&mut self) {
        if !self.settings.flag("panes.close_on_exit") {
            return;
        }
        let ended: Vec<String> = self
            .tabs
            .iter()
            .flat_map(Tab::panes)
            .filter(|pane| *pane != self.focus)
            .filter(|pane| {
                self.snapshot
                    .session(pane)
                    .is_some_and(|(_, s)| s.is_shell() && s.state == State::Ended)
            })
            .map(str::to_owned)
            .collect();
        for selector in ended {
            self.forget(&selector);
        }
    }

    /// Focus a session: its pane in the tab that holds it, or a new tab for a
    /// session in none. Its pane is attached on first open and stays attached
    /// while hidden, at the focused pane's size.
    pub(super) fn open(&mut self, selector: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.floats(&selector) {
            self.show_floating(selector, window, cx);
            return;
        }
        let floated = std::mem::take(&mut self.float_focused);
        if selector == self.focus {
            if floated {
                self.focus_pane(window, cx);
                self.see_focus(window, cx);
                cx.notify();
            }
            return;
        }
        // Opening a session of another space must not fold the one left.
        let entered = self
            .snapshot
            .session(&selector)
            .map(|(space, _)| space.path.clone())
            .or_else(|| {
                let tab = self.tabs.iter().find(|tab| tab.contains(&selector))?;
                tab.space.clone()
            });
        if let Some(entered) = entered {
            self.leave_for(&entered);
        }
        let index = match self.tabs.iter().position(|tab| tab.contains(&selector)) {
            Some(index) => {
                self.tabs[index].focus = selector.clone();
                index
            }
            None => {
                // A just-started session is not in the snapshot yet; it
                // belongs to the space being shown, not the focused pane's.
                let space = self
                    .snapshot
                    .session(&selector)
                    .map(|(space, _)| space.path.clone())
                    .or_else(|| self.space_path.clone())
                    .or_else(|| self.space_now());
                let mut tab = Tab::new(selector.clone(), space);
                // Panes & layout picks how a new tab lays out its panes.
                if self.settings.text("panes.layout") == "scrolling" {
                    tab.mode = Mode::Scrolling;
                }
                self.tabs.push(tab);
                self.tabs.len() - 1
            }
        };
        // Focus moving off a maximized pane in its tab restores the tab, so
        // the focused pane is never hidden behind it.
        if self
            .maximized
            .as_ref()
            .is_some_and(|pane| *pane != selector && self.tabs[index].contains(pane))
        {
            self.maximized = None;
        }
        self.closed.remove(&selector);
        if file_tabs::remembered(&selector)
            && let Some(space) = self.tabs[index].space.clone()
        {
            self.space_focus.insert(space, selector.clone());
        }
        // A restored tab's panes attach when it is first shown.
        let mates: Vec<String> = self.tabs[index]
            .panes()
            .into_iter()
            .map(str::to_owned)
            .collect();
        for pane in mates.iter().filter(|pane| **pane != selector) {
            self.mount(pane, window, cx);
        }
        if let Some(file) = self.file_tab(&selector, window, cx) {
            // A file has no program: the bar and Files follow the space.
            file.focus(window, cx);
            self.focus = selector;
            self.status.notice = None;
            self.status.title = None;
            self.status.reported = None;
            self.terminal = None;
        } else {
            let terminal = self.attached(&selector, window, cx);
            terminal.update(cx, |terminal, cx| terminal.focus(window, cx));
            self.focus = selector;
            self.status = terminal.read(cx).status();
            self.terminal = Some(terminal);
        }
        self.launcher = false;
        self.error = None;
        self.see_focus(window, cx);
        self.reveal_pane();
        self.refresh(cx);
        // A kept pane may already show its shell's exit.
        self.close_ended_shell(window, cx);
        cx.notify();
    }

    /// A session's pane view, attaching it on first use.
    pub(super) fn attached(
        &mut self,
        selector: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Entity<crate::desktop::terminal::TerminalView> {
        match self.panes.get(selector) {
            Some(pane) => pane.view.clone(),
            None => {
                let (view, subscriptions) =
                    Self::attach(&self.root, selector, &self.settings, window, cx);
                let floating = self.floats(selector);
                view.update(cx, |view, _| view.floating = floating);
                let pane = Pane::new(view.clone(), subscriptions, cx);
                self.panes.insert(selector.to_owned(), pane);
                view
            }
        }
    }

    /// An ended shell has nothing to come back to, so its pane closes itself,
    /// moving to a neighbour or the empty pane. Runs after the current update,
    /// since opening a neighbour needs the window.
    pub(super) fn close_ended_shell(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.closing_ended || !self.focus_is_ended_shell() {
            return;
        }
        self.closing_ended = true;
        cx.defer_in(window, |this, window, cx| {
            this.closing_ended = false;
            if this.focus_is_ended_shell() {
                // The session is already over; only its pane goes.
                let selector = this.focus.clone();
                this.close_pane(&selector, window, cx);
                cx.notify();
            }
        });
    }

    fn focus_is_ended_shell(&self) -> bool {
        if !self.settings.flag("panes.close_on_exit") {
            return false;
        }
        // Offline is a recovered screen the user chose to view, not an exit.
        let ended = self.status.phase == Phase::Ended;
        self.snapshot
            .session(&self.focus)
            .is_some_and(|(_, s)| s.is_shell() && (ended || s.state == State::Ended))
    }

    /// No tab open: the pane shows the empty state, Files shows the space's
    /// folder, and keys go to the chrome.
    pub(super) fn show_empty(&mut self, window: &mut Window, cx: &mut gpui::App) {
        self.terminal = None;
        self.focus.clear();
        self.status.notice = None;
        self.status.title = None;
        self.status.reported = None;
        window.focus(&self.chrome_focus, cx);
    }

    /// Detach panes whose session has ended or gone, unless a tab shows them.
    fn drop_ended_panes(&mut self) {
        let snapshot = &self.snapshot;
        let (focus, tabs, float) = (&self.focus, &self.tabs, &self.float);
        self.panes.retain(|selector, _| {
            selector == focus
                || float.as_ref().is_some_and(|float| float.contains(selector))
                || tabs.iter().any(|tab| tab.contains(selector))
                || snapshot
                    .session(selector)
                    .is_some_and(|(_, session)| session.state != State::Ended)
        });
    }

    /// Fold an open space's card, or open a folded one's.
    pub(super) fn toggle_space(&mut self, path: &Path) {
        let selected = self.current_space().is_some_and(|space| space.path == path);
        let open = if selected {
            !self.folded.contains(path)
        } else {
            self.unfolded.contains(path)
        };
        if open {
            self.unfolded.remove(path);
            if selected {
                self.folded.insert(path.to_owned());
            }
        } else {
            self.folded.remove(path);
            self.unfolded.insert(path.to_owned());
        }
    }

    pub(super) fn new_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.new_session(None, window, cx);
    }

    /// Start a shell in `folder`, in a new tab.
    pub(super) fn start_in(
        &mut self,
        folder: PathBuf,
        beside: Option<(u64, bool)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let space = self.space_path.clone();
        self.start_typed(Some(folder), space, Place::Tab(beside), None, window, cx);
    }

    /// Start a session in the focused space: in a new tab, or beside the
    /// focused pane along `split`.
    fn new_session(&mut self, split: Option<Axis>, window: &mut Window, cx: &mut Context<Self>) {
        let current = self
            .snapshot
            .session(&self.focus)
            .map(|(_, session)| session.cwd.clone());
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let cwd = start_dir(
            &self.settings.text("panes.start_in"),
            self.space_cwd(),
            current,
            home,
        );
        let place = split.map_or(Place::Tab(None), Place::Split);
        self.start_typed(cwd, None, place, None, window, cx);
    }

    pub(super) fn space_cwd(&self) -> Option<PathBuf> {
        self.current_space()
            .map(|space| space.path.clone())
            .or_else(|| self.snapshot.cwd.clone())
    }

    pub(super) fn start_typed(
        &mut self,
        cwd: Option<PathBuf>,
        space: Option<PathBuf>,
        place: Place,
        typed: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (split, beside) = match place {
            Place::Tab(beside) => (None, beside),
            Place::Split(axis) => (Some(axis), None),
        };
        if let Some(axis) = split
            && let Some(index) = self.active_tab()
        {
            let tab = &self.tabs[index];
            let room = tab.mode != Mode::Tiled
                || tab
                    .split_rect(axis)
                    .is_none_or(|rect| self.pane_fits(tab, rect, window, cx));
            if !room {
                self.error = Some("No room for another pane there".into());
                cx.notify();
                return;
            }
        }
        let root = self.root.clone();
        let size = self.pane_size;
        let command = new_pane_command(&self.settings);
        // The tab to split, fixed now: focus may move while the session starts.
        let split = split.and_then(|axis| Some((self.tabs[self.active_tab()?].id, axis)));
        cx.spawn_in(window, async move |this, cx| {
            let started = cx
                .background_executor()
                .spawn(async move {
                    // Starting at the pane's grid spares the shell a redraw.
                    let size = match size {
                        Some(size) => size,
                        None => crate::terminal::Size::new(80, 24)?,
                    };
                    match typed {
                        Some(typed) => {
                            limora_core::cli::start_typing(&root, cwd, size, command, typed)
                        }
                        None => crate::app::start_session(&root, cwd, size, None, command),
                    }
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| match started {
                Ok(value) => {
                    let selector = limora_core::api::Started::parse(value)
                        .and_then(|started| started.selector())
                        .ok();
                    if let Some(selector) = selector {
                        let pane = selector.clone();
                        this.place_new(selector, space, split, window, cx);
                        this.put_tab_beside(&pane, beside);
                    }
                }
                Err(error) => {
                    this.error = Some(format!("New session failed: {error:#}"));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Open a just-started session in a new tab, or beside the focused pane.
    fn place_new(
        &mut self,
        selector: String,
        space: Option<PathBuf>,
        split: Option<(u64, Axis)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if space.is_some() {
            self.space_path = space;
        }
        if let Some((id, axis)) = split
            && self.tabs.iter().any(|tab| tab.id == id)
        {
            // A refresh may have given it a tab of its own already.
            if self.tabs.iter().any(|tab| tab.contains(&selector)) {
                self.forget(&selector);
            }
            if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == id) {
                tab.split(selector.clone(), axis);
            }
        }
        self.open(selector, window, cx);
    }

    /// End a session and close its pane.
    pub(super) fn end_session(
        &mut self,
        selector: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let closing = file_tabs::Closing::Pane(selector.clone());
        if self.ask_unsaved(std::slice::from_ref(&selector), closing, window, cx) {
            return;
        }
        self.close_pane(&selector, window, cx);
        self.terminate(&[selector], cx);
        cx.notify();
    }

    /// End the tabs with these ids and their sessions, asking once about
    /// unsaved files among them.
    pub(super) fn end_tabs(&mut self, ids: Vec<u64>, window: &mut Window, cx: &mut Context<Self>) {
        let panes: Vec<String> = self
            .tabs
            .iter()
            .filter(|tab| ids.contains(&tab.id))
            .flat_map(|tab| tab.panes().into_iter().map(str::to_owned))
            .collect();
        if self.ask_unsaved(&panes, file_tabs::Closing::Tabs(ids.clone()), window, cx) {
            return;
        }
        self.drop_tabs(&ids, window, cx);
    }

    /// Close the tabs with these ids and stop their sessions.
    pub(super) fn drop_tabs(&mut self, ids: &[u64], window: &mut Window, cx: &mut Context<Self>) {
        for &id in ids {
            let Some(index) = self.tabs.iter().position(|tab| tab.id == id) else {
                continue;
            };
            let panes: Vec<String> = self.tabs[index]
                .panes()
                .into_iter()
                .map(str::to_owned)
                .collect();
            self.close_tab(index, window, cx);
            self.terminate(&panes, cx);
        }
    }

    /// Stop the live sessions among `selectors`, then refresh.
    pub(super) fn terminate(&mut self, selectors: &[String], cx: &mut Context<Self>) {
        let directories: Vec<PathBuf> = selectors
            .iter()
            .filter(|selector| match self.snapshot.session(selector) {
                Some((_, session)) => session.state == State::Live,
                // A floating tab closed before a refresh has listed it.
                None => self.floating.holds(selector) && self.root.join(selector).is_dir(),
            })
            .map(|selector| self.root.join(selector))
            .collect();
        if directories.is_empty() {
            return;
        }
        cx.spawn(async move |this, cx| {
            let ended = cx
                .background_executor()
                .spawn(async move {
                    directories.iter().try_for_each(|directory| {
                        protocol::request(directory, Request::Terminate).map(drop)
                    })
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Err(error) = ended {
                    this.error = Some(format!("End session failed: {error:#}"));
                }
                this.refresh(cx);
            });
        })
        .detach();
    }

    /// Close a session's pane; the session runs on in the sidebar. Focus
    /// moves to the pane that takes its place, or to a neighbouring tab when
    /// it was the tab's last.
    pub(super) fn close_pane(
        &mut self,
        selector: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A closed file or diff has no session to keep running.
        if !file_tabs::is_document(selector) {
            self.closed.insert(selector.to_owned());
        }
        let Some(index) = self.tabs.iter().position(|tab| tab.contains(selector)) else {
            self.panes.remove(selector);
            self.editors.remove(selector);
            return;
        };
        if !self.tabs[index].remove(selector) {
            self.close_tab(index, window, cx);
            return;
        }
        if selector == self.focus {
            let next = self.tabs[index].focus.clone();
            self.open(next, window, cx);
        }
        self.panes.remove(selector);
        self.editors.remove(selector);
    }

    /// Close a tab; its sessions run on in the sidebar. Closing the active
    /// tab moves to its neighbour, or leaves the pane empty.
    pub(super) fn close_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let strip = self.space_tabs();
        let place = strip.iter().position(|&tab| tab == index);
        let tab = self.tabs.remove(index);
        self.closed.extend(
            tab.panes()
                .into_iter()
                .filter(|pane| !file_tabs::is_document(pane))
                .map(str::to_owned),
        );
        if tab.contains(&self.focus) {
            let neighbour = place
                .map_or_else(
                    // A tab missing from the strip falls back to its last.
                    || strip.last(),
                    |place| {
                        strip
                            .get(place + 1)
                            .or(place.checked_sub(1).and_then(|before| strip.get(before)))
                    },
                )
                .map(|&other| {
                    self.tabs[if other > index { other - 1 } else { other }]
                        .focus
                        .clone()
                });
            match neighbour {
                Some(next) => self.open(next, window, cx),
                None => {
                    self.show_empty(window, cx);
                    // Files and git follow the space's folder now.
                    self.refresh(cx);
                }
            }
        }
        for pane in tab.panes() {
            if pane != self.focus {
                self.panes.remove(pane);
                self.editors.remove(pane);
            }
        }
        cx.notify();
    }

    /// Panes of sessions the core brought back while the window was open go
    /// on with the sessions that continue them.
    fn follow_replaced(&mut self, replaced: &HashMap<String, String>, cx: &mut Context<Self>) {
        let snapshot = &self.snapshot;
        // Also those of sessions the launch brought back.
        if names::follow(&mut self.names, replaced, |new| {
            snapshot.session(new).is_some()
        }) && let Err(error) = names::save(&self.root, &self.names)
        {
            eprintln!("limora: names of restored sessions not saved: {error:#}");
        }
        let held: Vec<String> = self
            .tabs
            .iter()
            .flat_map(Tab::panes)
            .map(str::to_owned)
            .chain(self.closed.iter().cloned())
            .chain(self.float.iter().flat_map(|float| float.tabs.clone()))
            .filter(|pane| replaced.contains_key(pane))
            .collect();
        let mut moved = false;
        for old in held {
            let new = names::successor(replaced, &old);
            // An earlier refresh may have seen it before the old one was
            // marked, and given it a tab; one the user moved to stays there.
            if self.snapshot.session(new).is_none() || self.focus == new {
                continue;
            }
            let new = new.to_owned();
            if self.closed.remove(&old) {
                self.closed.insert(new);
                continue;
            }
            self.forget(&new);
            self.rename_session(&old, &new);
            moved = true;
        }
        if !moved {
            return;
        }
        // Attaching needs the window, which a refresh does not have.
        let (shell, handle) = (cx.entity().downgrade(), self.window);
        cx.defer(move |cx| {
            let _ = handle.update(cx, |_, window, cx| {
                let _ = shell.update(cx, |this, cx| this.attach_shown(window, cx));
            });
        });
    }

    fn rename_session(&mut self, old: &str, new: &str) {
        for tab in &mut self.tabs {
            tab.rename(old, new);
        }
        if let Some(float) = &mut self.float {
            float.rename(old, new);
        }
        for pane in std::iter::once(&mut self.focus)
            .chain(self.maximized.as_mut())
            .chain(self.space_focus.values_mut())
        {
            if pane == old {
                *pane = new.to_owned();
            }
        }
        if let Some(seen) = self.seen.remove(old) {
            self.seen.insert(new.to_owned(), seen);
        }
        self.panes.remove(old);
    }

    /// Attach the panes on screen that lost their view to [`Self::rename_session`].
    /// The keyboard stays where it was, or moves on with the pane that had it.
    fn attach_shown(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let held = window.focused(cx);
        let typing = self
            .terminal
            .as_ref()
            .is_some_and(|view| view.read(cx).focus.contains_focused(window, cx));
        for pane in self.shown_panes() {
            self.mount(&pane, window, cx);
        }
        let float_typing = self
            .float_front()
            .is_some_and(|tab| !self.panes.contains_key(tab));
        self.mount_float(window, cx);
        if let Some(view) = self.panes.get(&self.focus).map(|pane| pane.view.clone())
            && self.terminal.as_ref() != Some(&view)
        {
            self.status = view.read(cx).status();
            self.terminal = Some(view);
            if typing || held.is_none() {
                self.focus_pane(window, cx);
                cx.notify();
                return;
            }
        }
        if float_typing {
            self.focus_pane(window, cx);
        } else if let Some(held) = held {
            held.focus(window, cx);
        }
        cx.notify();
    }

    /// Take a session out of its tab without moving focus, dropping a tab it
    /// leaves empty. For sessions that are not focused.
    pub(super) fn forget(&mut self, selector: &str) {
        if let Some(index) = self.tabs.iter().position(|tab| tab.contains(selector))
            && !self.tabs[index].remove(selector)
        {
            self.tabs.remove(index);
        }
        self.panes.remove(selector);
        self.editors.remove(selector);
    }

    /// Quit the app. With Keep sessions alive off, every live session ends
    /// first instead of staying with the background service.
    pub(crate) fn quit(&mut self, cx: &gpui::App) -> ! {
        if !self.settings.flag("advanced.keep_sessions") {
            end_live_sessions(&self.root);
        }
        self.leave(cx)
    }

    /// Expand or collapse a folder in Files.
    pub(super) fn toggle(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if !self.expanded.remove(&path) {
            self.expanded.insert(path);
        }
        self.refresh(cx);
    }
}

#[derive(Clone, Copy)]
pub(super) enum Place {
    Tab(Option<(u64, bool)>),
    Split(Axis),
}

/// Ask every live session under `root` to end, side by side.
fn end_live_sessions(root: &Path) {
    use limora_core::coordinator::{self, wire};
    let Ok(list) =
        coordinator::request(root, wire::Request::List).and_then(limora_core::api::entries)
    else {
        return;
    };
    std::thread::scope(|scope| {
        for entry in &list {
            if entry.state() != limora_core::api::RecordingState::Live {
                continue;
            }
            let Some(name) = entry.name.as_deref() else {
                continue;
            };
            scope.spawn(move || {
                if let Err(error) = protocol::request(&root.join(name), Request::Terminate) {
                    eprintln!("limora: {name} not ended: {error:#}");
                }
            });
        }
    });
}

/// What a new pane runs, per `settings`.
pub(crate) fn new_pane_command(settings: &crate::desktop::settings::Settings) -> Vec<String> {
    shell_command(
        &settings.text("panes.shell"),
        &settings.text("panes.shell_args"),
        std::env::var("SHELL").ok(),
    )
}

/// What a new pane runs, from New terminals' shell and arguments. Empty
/// leaves it to the core (its `$SHELL`); `login` is this process's `$SHELL`,
/// for arguments to the system shell.
fn shell_command(shell: &str, args: &str, login: Option<String>) -> Vec<String> {
    let args = args.split_whitespace().map(str::to_owned);
    let program = match shell.trim() {
        "" | "System shell" if args.clone().next().is_none() => return Vec::new(),
        "" | "System shell" => login.unwrap_or_else(|| "/bin/sh".into()),
        named => named.to_owned(),
    };
    std::iter::once(program).chain(args).collect()
}

/// Scroll a tab strip to its tab at `index` unless that already shows;
/// false before the tab is laid out.
pub(super) fn reveal_item(strip: &gpui::ScrollHandle, index: usize) -> bool {
    let Some(item) = strip.bounds_for_item(index) else {
        return false;
    };
    let (view, offset) = (strip.bounds(), strip.offset().x);
    let slack = gpui::px(1.);
    if item.left() + offset < view.left() - slack || item.right() + offset > view.right() + slack {
        strip.scroll_to_item(index);
    }
    true
}

/// Where a new pane starts, per New terminals' Start in: the space's folder,
/// the focused pane's folder, or home. Each falls back to the space's.
pub(super) fn start_dir(
    choice: &str,
    space: Option<PathBuf>,
    current: Option<PathBuf>,
    home: Option<PathBuf>,
) -> Option<PathBuf> {
    let picked = match choice {
        "current" => current,
        "home" => home,
        _ => None,
    };
    picked.or(space)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_system_shell_without_arguments_is_left_to_the_core() {
        assert!(shell_command("System shell", "  ", Some("/bin/zsh".into())).is_empty());
        assert_eq!(
            shell_command("System shell", "--login -i", Some("/bin/zsh".into())),
            ["/bin/zsh", "--login", "-i"]
        );
        assert_eq!(shell_command("System shell", "-l", None), ["/bin/sh", "-l"]);
    }

    #[test]
    fn a_named_shell_runs_with_its_arguments() {
        assert_eq!(shell_command("fish", "", None), ["fish"]);
        assert_eq!(
            shell_command("bash", " --login  --norc ", Some("/bin/zsh".into())),
            ["bash", "--login", "--norc"]
        );
    }

    #[test]
    fn a_new_pane_starts_where_start_in_says() {
        let (space, current, home) = (
            Some(PathBuf::from("/space")),
            Some(PathBuf::from("/space/src")),
            Some(PathBuf::from("/home/u")),
        );
        let dir = |choice, current: &Option<PathBuf>, home: &Option<PathBuf>| {
            start_dir(choice, space.clone(), current.clone(), home.clone())
        };
        assert_eq!(dir("space", &current, &home), space);
        assert_eq!(dir("current", &current, &home), current);
        assert_eq!(dir("home", &current, &home), home);
        // No focused session or no home: the space's folder.
        assert_eq!(dir("current", &None, &home), space);
        assert_eq!(dir("home", &current, &None), space);
    }
}
