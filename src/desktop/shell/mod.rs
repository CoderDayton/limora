//! The workspace window around the focused terminal.
//!
//! State lives here. Behaviour is split by concern (`display`, `zoom`,
//! `sessions`, `rename`); drawing is split by region (`layout` arranges
//! `sidebar`, `terminal_card`, `files`, and `status_bar`).
mod display;
mod files;
mod format;
mod layout;
mod rename;
mod sessions;
mod sidebar;
mod status_bar;
mod terminal_card;
mod zoom;

use super::{
    Status, TerminalView,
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
/// How often to look for a monitor change that came with no bounds change.
const DISPLAY_POLL: Duration = Duration::from_secs(1);

/// A tab's terminal, kept attached while hidden so switching back is instant.
struct Pane {
    view: Entity<TerminalView>,
    _subscriptions: [Subscription; 2],
}

pub(super) struct Shell {
    root: PathBuf,
    focus: String,
    /// The visible pane.
    terminal: Entity<TerminalView>,
    status: Status,
    panes: HashMap<String, Pane>,
    /// Tabs shown this run. An ended one keeps its place until closed, so
    /// the strip never shifts when focus leaves it.
    kept: HashSet<String>,
    /// The visible pane's grid; hidden panes and new tabs follow it.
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
    /// The tab being renamed and its draft.
    renaming: Option<(String, String)>,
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
        cx.spawn(async move |this, cx| {
            loop {
                if this.update(cx, |this, cx| this.refresh(cx)).is_err() {
                    break;
                }
                cx.background_executor().timer(REFRESH).await;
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
        let display_seen = window.display(cx).map(|display| display.id());
        let kept = HashSet::from([focus.clone()]);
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
            terminal,
            status,
            panes,
            kept,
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

    /// A pane on `selector`, re-rendering the chrome when its status changes.
    fn attach(
        root: &Path,
        selector: &str,
        settings: &Settings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Entity<TerminalView>, [Subscription; 2]) {
        let terminal = cx.new(|cx| TerminalView::new(root, selector, settings, window, cx));
        // Output re-renders only the pane; the chrome follows the visible
        // pane's status, and hidden panes follow its size.
        let observe = cx.observe(&terminal, |this, terminal, cx| {
            if terminal != this.terminal {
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
                cx.notify();
            }
        });
        let commands = cx.subscribe_in(&terminal, window, |this, _, command, window, cx| {
            this.command(*command, window, cx)
        });
        (terminal, [observe, commands])
    }

    fn share_size(&mut self, size: Option<Size>, cx: &mut Context<Self>) {
        let Some(size) = size.filter(|size| self.pane_size != Some(*size)) else {
            return;
        };
        self.pane_size = Some(size);
        for pane in self.panes.values() {
            if pane.view != self.terminal {
                pane.view.update(cx, |view, _| view.match_size(size));
            }
        }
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

    fn cwd(&self) -> Option<PathBuf> {
        self.snapshot
            .cwd
            .clone()
            .or_else(|| self.status.reported.clone())
    }
}
