//! The workspace window around the focused terminal.
//!
//! State lives here. Behaviour is split by concern (`display`, `zoom`,
//! `sessions`, `rename`); drawing is split by region (`layout` arranges
//! `sidebar`, `terminal_card`, `files`, and `status_bar`, with the
//! `add_space` dialog over them).
mod add_space;
mod display;
mod empty_pane;
mod files;
mod format;
mod layout;
mod panes;
mod rename;
mod sessions;
mod sidebar;
mod space_drag;
mod space_menu;
mod status_bar;
mod tabs;
mod terminal_card;
mod zoom;

use super::{
    PaneCommand, Status, TerminalView,
    monitors::Probe,
    names,
    settings::{self, Settings},
    theme,
    workspace::{Snapshot, Space},
};
use crate::terminal::Size;
use gpui::{
    AppContext, Context, Entity, FocusHandle, ScrollHandle, Subscription, Task, Window, px,
};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    time::Duration,
};

const REFRESH: Duration = Duration::from_secs(3);
/// How often to check the focused program's directory, so `cd` updates Files
/// without waiting for the full refresh (one /proc readlink per check).
const CWD_POLL: Duration = Duration::from_millis(250);
/// How often to look for a monitor change that came with no bounds change.
const DISPLAY_POLL: Duration = Duration::from_secs(1);

/// The open dialog; one at a time.
#[derive(Clone, Debug, PartialEq)]
enum Dialog {
    AddSpace,
    /// Confirm removing the space at this folder.
    RemoveSpace(PathBuf),
}

/// What an inline rename edits.
#[derive(Clone, Debug, PartialEq)]
enum Rename {
    Tab(String),
    Space(PathBuf),
}

/// A tab's terminal, kept attached while hidden so switching back is instant.
struct Pane {
    view: Entity<TerminalView>,
    _subscriptions: [Subscription; 2],
}

pub(super) struct Shell {
    root: PathBuf,
    focus: String,
    /// The visible pane; none once the last tab is closed.
    terminal: Option<Entity<TerminalView>>,
    status: Status,
    panes: HashMap<String, Pane>,
    /// Every space's tabs, each a layout of sessions. A session in no tab
    /// runs on in the sidebar; an ended agent keeps its pane until closed.
    tabs: Vec<tabs::Tab>,
    /// A scrolling tab's strip of panes.
    pane_scroll: ScrollHandle,
    /// The strip should bring the focused pane into view when next laid out.
    pane_reveal: std::rc::Rc<std::cell::Cell<bool>>,
    /// Sessions whose pane was closed; they run on in the sidebar only.
    /// Every other running session gets a tab of its own.
    closed: HashSet<String>,
    /// The pane whose place a dragged pane would take.
    pane_drop: Option<String>,
    /// A pane filling its tab, hiding the tab's other panes.
    maximized: Option<String>,
    /// The focused pane's grid; hidden panes and new sessions follow it.
    pane_size: Option<Size>,
    snapshot: Snapshot,
    expanded: HashSet<PathBuf>,
    sidebar: bool,
    files: bool,
    refreshes: u64,
    /// The focused space's folder at the last refresh. A just-opened session
    /// is not in the snapshot yet; its space stays shown meanwhile.
    space_path: Option<PathBuf>,
    /// The tab strip's scroll, and the tab it last brought into view.
    tab_scroll: ScrollHandle,
    scrolled_to: Option<String>,
    error: Option<String>,
    /// Last title each session's program set while it was open.
    titles: HashMap<String, String>,
    /// Custom tab names, saved under the root.
    names: HashMap<String, String>,
    /// The empty pane's start menu is open.
    launcher: bool,
    /// An ended shell's tab is about to close.
    closing_ended: bool,
    /// The focused program's directory that last triggered a refresh; stops
    /// [`Self::follow_cwd`] repeating it while that refresh runs.
    cwd_seen: Option<PathBuf>,
    dialog: Option<Dialog>,
    dialog_focus: FocusHandle,
    /// The space whose menu is open.
    space_menu: Option<PathBuf>,
    space_drag: Option<space_drag::SpaceDrag>,
    /// Each opened space's last git state (`None` outside git), so a space
    /// shows its branch at once when reopened. A space missing here is not
    /// read yet.
    space_git: HashMap<PathBuf, Option<crate::desktop::workspace::SpaceGit>>,
    /// The tab or space being renamed and its draft.
    renaming: Option<(Rename, String)>,
    rename_focus: FocusHandle,
    _rename_blur: Subscription,
    settings: Settings,
    /// Focus outside the terminal, where zoom keys apply.
    chrome_focus: FocusHandle,
    /// Re-sizes unset defaults when the window lands on another monitor.
    _screen: Subscription,
    monitors: Probe,
    /// The pending settled check after a bounds change; replacing it cancels it.
    screen_check: Task<()>,
    /// GPUI's display id at the last check.
    display_seen: Option<gpui::DisplayId>,
}

impl Shell {
    pub(super) fn new(
        root: PathBuf,
        focus: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut monitors = Probe::new();
        let (factor, display) = display::screen(&mut monitors, window, cx);
        let settings = settings::load().on_screen(factor, display);
        window.set_rem_size(px(theme::zoom::rem(settings.ui_zoom())));
        let (terminal, subscriptions) = Self::attach(&root, &focus, &settings, window, cx);
        let status = terminal.read(cx).status();
        let rename_focus = cx.focus_handle();
        let rename_blur = cx.on_blur(&rename_focus, window, |this, window, cx| {
            this.finish_rename(true, false, window, cx)
        });
        let names = names::load(&root);
        Self::watch(window, cx);
        let display_seen = window.display(cx).map(|display| display.id());
        let tabs = vec![tabs::Tab::new(focus.clone(), None)];
        let panes = HashMap::from([(
            focus.clone(),
            Pane {
                view: terminal.clone(),
                _subscriptions: subscriptions,
            },
        )]);
        Self {
            root,
            focus,
            terminal: Some(terminal),
            status,
            panes,
            tabs,
            pane_scroll: ScrollHandle::new(),
            pane_reveal: Default::default(),
            pane_drop: None,
            maximized: None,
            closed: HashSet::new(),
            pane_size: None,
            snapshot: Snapshot::default(),
            expanded: HashSet::new(),
            sidebar: true,
            files: true,
            refreshes: 0,
            space_path: None,
            tab_scroll: ScrollHandle::new(),
            scrolled_to: None,
            error: None,
            titles: HashMap::new(),
            names,
            launcher: false,
            closing_ended: false,
            cwd_seen: None,
            dialog: None,
            dialog_focus: cx.focus_handle(),
            space_menu: None,
            space_drag: None,
            space_git: HashMap::new(),
            renaming: None,
            rename_focus,
            _rename_blur: rename_blur,
            settings,
            chrome_focus: cx.focus_handle(),
            _screen: cx
                .observe_window_bounds(window, |this, window, cx| this.settle_screen(window, cx)),
            monitors,
            screen_check: Task::ready(()),
            display_seen,
        }
    }

    /// Refresh the workspace periodically, and follow the window's monitor.
    fn watch(window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                if this.update(cx, |this, cx| this.refresh(cx)).is_err() {
                    break;
                }
                cx.background_executor().timer(REFRESH).await;
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(CWD_POLL).await;
                if this.update(cx, |this, cx| this.follow_cwd(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        // Wayland moves a window between same-scale monitors without a bounds
        // event, so also watch GPUI's display id (an in-process lookup).
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(DISPLAY_POLL).await;
                let changed = this.update_in(cx, |this, window, cx| {
                    let display = window.display(cx).map(|display| display.id());
                    if display != this.display_seen {
                        this.follow_screen(window, cx);
                    }
                });
                if changed.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// A pane on `selector`, re-rendering the chrome when its status changes.
    fn attach(
        root: &Path,
        selector: &str,
        settings: &Settings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Entity<TerminalView>, [Subscription; 2]) {
        let terminal = cx.new(|cx| TerminalView::new(root, selector, settings, window, cx));
        // Output re-renders only the pane; the chrome follows the focused
        // pane's status, and hidden panes follow its size.
        let key = selector.to_owned();
        let observe = cx.observe_in(&terminal, window, move |this, terminal, window, cx| {
            if this.terminal.as_ref() != Some(&terminal) {
                // A split's other panes still name their headers.
                this.note_title(&key, &terminal, cx);
                return;
            }
            this.share_size(terminal.read(cx).size(), cx);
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
                this.close_ended_shell(window, cx);
                cx.notify();
            }
        });
        let commands = cx.subscribe_in(&terminal, window, |this, terminal, command, window, cx| {
            match command {
                // A click in a split's other pane focuses it.
                PaneCommand::Activate => {
                    if let Some(selector) = this.selector_of(terminal) {
                        this.open(selector, window, cx);
                        // Scrolling the strip mid-press would move the cells
                        // under the pointer and break a selection started there.
                        this.pane_reveal.set(false);
                    }
                }
                command => this.command(*command, window, cx),
            }
        });
        (terminal, [observe, commands])
    }

    fn share_size(&mut self, size: Option<Size>, cx: &mut Context<Self>) {
        let Some(size) = size.filter(|size| self.pane_size != Some(*size)) else {
            return;
        };
        // Visible panes size themselves; only hidden ones follow, and only a
        // whole-tab pane, so focus moving within a split resizes nothing.
        let shown: Vec<String> = self.shown_panes();
        if shown.len() > 1 {
            return;
        }
        self.pane_size = Some(size);
        for (selector, pane) in &self.panes {
            if !shown.contains(selector) {
                pane.view.update(cx, |view, _| view.match_size(size));
            }
        }
    }

    /// The session a pane's view shows.
    fn selector_of(&self, view: &Entity<TerminalView>) -> Option<String> {
        self.panes
            .iter()
            .find(|(_, pane)| &pane.view == view)
            .map(|(selector, _)| selector.clone())
    }

    /// Keep an unfocused pane's program title for its header.
    /// `key` is the selector the pane was attached under; only a session id
    /// renamed to its selector since then needs the search.
    fn note_title(&mut self, key: &str, view: &Entity<TerminalView>, cx: &mut Context<Self>) {
        let Some(title) = view.read(cx).title() else {
            return;
        };
        let selector = match self.panes.get(key) {
            Some(pane) if &pane.view == view => Some(key.to_owned()),
            _ => self.selector_of(view),
        };
        if let Some(selector) = selector
            && self.titles.get(&selector) != Some(&title)
        {
            self.titles.insert(selector, title);
            cx.notify();
        }
    }

    /// Whether the visible terminal has keyboard focus.
    fn terminal_focused(&self, window: &Window, cx: &gpui::App) -> bool {
        self.terminal
            .as_ref()
            .is_some_and(|terminal| terminal.read(cx).focused(window))
    }

    fn current_space(&self) -> Option<&Space> {
        self.snapshot
            .session(&self.focus)
            .map(|(space, _)| space)
            .or_else(|| {
                let path = self.space_path.as_ref()?;
                self.snapshot
                    .spaces
                    .iter()
                    .find(|space| &space.path == path)
            })
    }

    /// Refresh when the focused program changed directory since the last
    /// snapshot, so Files follows `cd` even from shells that do not report it.
    fn follow_cwd(&mut self, cx: &mut Context<Self>) {
        let Some(pid) = self
            .snapshot
            .session(&self.focus)
            .and_then(|(_, session)| session.pid)
        else {
            return;
        };
        let now = super::workspace::process_cwd(pid);
        if now.is_some() && now != self.snapshot.cwd && now != self.cwd_seen {
            self.cwd_seen = now;
            self.refresh(cx);
        }
    }

    fn cwd(&self) -> Option<PathBuf> {
        self.snapshot
            .cwd
            .clone()
            .or_else(|| self.status.reported.clone())
    }
}
