//! The workspace window around the focused terminal.
pub(crate) mod chrome;
mod display;
pub(crate) mod format;
pub(crate) mod handoff;
pub(crate) mod layout;
mod reads;
pub(crate) mod state;
mod zoom;

use crate::{
    desktop::{
        agents, files,
        git::{self, history},
        github,
        platform::monitors::Probe,
        sessions,
        settings::{self, Settings},
        spaces, status_bar,
        tabs::{self, names, panes},
        terminal::{OpenFile, PaneCommand, ProgramNotice, Status, TerminalView},
        ui::{components::InputState, theme},
        workspace::{Floating, Snapshot, Space},
    },
    terminal::Size,
};
use gpui::{
    AppContext, Context, Entity, FocusHandle, ScrollHandle, SharedString, Subscription, Task,
    Window, px,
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
/// The longest a change waits before `state.json` is written.
const SAVE_DELAY: Duration = Duration::from_millis(300);

/// The open dialog; one at a time.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Dialog {
    AddSpace,
    NewProject,
    Clone,
    /// Confirm removing the space at this folder.
    RemoveSpace(PathBuf),
    Settings,
    /// Edit the name and icon of the space at this folder.
    EditSpace(PathBuf),
    /// Save or drop these files' edits before their pane or tab closes.
    Unsaved(Vec<String>, files::tabs::Closing),
    /// Stop these running programs, by name, as their pane or tab closes.
    Running(Vec<String>, files::tabs::Closing),
    NewWorktree,
    RemoveWorktree,
    DeleteFile(PathBuf),
    Git(git::panel::GitAsk),
    Pull(git::pulls::PullAsk),
}

/// What an inline rename edits.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Rename {
    Tab(String),
}

/// A tab's terminal, kept attached while hidden so switching back is instant.
pub(crate) struct Pane {
    pub(crate) view: Entity<TerminalView>,
    /// The agent status last shown, so only a change re-renders the chrome.
    pub(crate) status: crate::terminal::status::Records,
    /// When the pane opened, in Unix milliseconds: older records never chime.
    pub(crate) opened: u64,
    /// The view's focus and whether its first frame is out, kept here
    /// because the chrome reading the view would be built again with
    /// every frame the terminal draws.
    pub(crate) focus: FocusHandle,
    pub(crate) revealed: bool,
    pub(crate) _subscriptions: [Subscription; 4],
}

impl Pane {
    pub(crate) fn new(
        view: Entity<TerminalView>,
        subscriptions: [Subscription; 4],
        cx: &gpui::App,
    ) -> Self {
        let (focus, revealed) = {
            let terminal = view.read(cx);
            (terminal.focus.clone(), terminal.revealed())
        };
        let opened = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_millis() as u64);
        Self {
            view,
            status: Default::default(),
            opened,
            focus,
            revealed,
            _subscriptions: subscriptions,
        }
    }
}

pub(super) struct Shell {
    pub(crate) root: PathBuf,
    pub(crate) window: gpui::AnyWindowHandle,
    pub(crate) focus: String,
    /// The visible pane; none once the last tab is closed.
    pub(crate) terminal: Option<Entity<TerminalView>>,
    pub(crate) status: Status,
    pub(crate) panes: HashMap<String, Pane>,
    /// Files open in tabs, by pane key (`files::tabs::file_key`).
    pub(crate) editors: HashMap<String, files::tabs::FileTab>,
    /// Every space's tabs, each a layout of sessions. A session in no tab
    /// runs on in the sidebar; an ended agent keeps its pane until closed.
    pub(crate) tabs: Vec<tabs::Tab>,
    /// A scrolling tab's strip of panes.
    pub(crate) pane_scroll: ScrollHandle,
    /// The strip should bring the focused pane into view when next laid out.
    pub(crate) pane_reveal: std::rc::Rc<std::cell::Cell<bool>>,
    /// Sessions whose pane was closed; they run on in the sidebar only.
    /// Every other running session gets a tab of its own.
    pub(crate) closed: HashSet<String>,
    /// The pane whose place a dragged pane would take.
    pub(crate) pane_drop: Option<panes::PaneDrop>,
    /// The floating space, until it is closed, and its sessions as the
    /// refresh knows them.
    pub(crate) float: Option<crate::desktop::float::Float>,
    pub(crate) floating: std::sync::Arc<Floating>,
    /// The floating window was used last, so it gets the keyboard back.
    pub(crate) float_focused: bool,
    pub(crate) float_starting: bool,
    pub(crate) float_grab: Option<crate::desktop::float::Grab>,
    pub(crate) float_scroll: ScrollHandle,
    pub(crate) float_preview: Option<Entity<crate::desktop::terminal::preview::Preview>>,
    /// A pane filling its tab, hiding the tab's other panes.
    pub(crate) maximized: Option<String>,
    /// The focused pane's grid; hidden panes and new sessions follow it.
    pub(crate) pane_size: Option<Size>,
    pub(crate) snapshot: Snapshot,
    pub(crate) expanded: HashSet<PathBuf>,
    /// The Files tree's scroll and the folder it shows; saved offsets per
    /// folder in design pixels; an offset waiting for the tree's next
    /// render, and the rem size it last drew at.
    pub(crate) files_scroll: gpui::UniformListScrollHandle,
    pub(crate) files_scrolled_for: Option<PathBuf>,
    pub(crate) files_offsets: std::collections::BTreeMap<PathBuf, f32>,
    pub(crate) files_pending: std::cell::Cell<Option<f32>>,
    pub(crate) files_rem: std::cell::Cell<gpui::Pixels>,
    /// Changes, or file search results.
    pub(crate) list_scroll: gpui::ScrollHandle,
    pub(crate) spinners: crate::desktop::ui::components::Spinners,
    pub(crate) pulses: crate::desktop::ui::components::Pulses,
    pub(crate) shimmers: crate::desktop::ui::components::Shimmers,
    pub(crate) glows: crate::desktop::ui::components::Glows,
    pub(crate) agent_marks: crate::desktop::ui::components::AgentMarks,
    /// Spaces shown as open cards besides the focused one, and the focused
    /// space when folded; any number can be open at once.
    pub(crate) unfolded: HashSet<PathBuf>,
    pub(crate) folded: HashSet<PathBuf>,
    pub(crate) sidebar: bool,
    pub(crate) files: bool,
    /// Side panel widths in design pixels.
    pub(crate) sidebar_width: f32,
    pub(crate) files_width: f32,
    pub(crate) refreshes: u64,
    /// The focused space's folder at the last refresh. A just-opened session
    /// is not in the snapshot yet; its space stays shown meanwhile.
    pub(crate) space_path: Option<PathBuf>,
    /// The tab strip's scroll, and the tab it last brought into view.
    pub(crate) tab_scroll: ScrollHandle,
    pub(crate) scrolled_to: Option<String>,
    pub(crate) error: Option<String>,
    /// Last title each session's program set while it was open.
    pub(crate) titles: HashMap<String, String>,
    /// The program last in front of each session, to notice one exiting.
    pub(crate) fronts: HashMap<String, String>,
    /// A title left behind by a program that has exited; shells rarely clear
    /// it, so it stops naming the session until something else is set.
    pub(crate) stale_titles: HashMap<String, String>,
    /// Custom tab names, saved under the root.
    pub(crate) names: HashMap<String, String>,
    /// The empty pane's start menu is open.
    pub(crate) launcher: bool,
    /// An ended shell's tab is about to close.
    pub(crate) closing_ended: bool,
    /// The focused program's directory that last triggered a refresh; stops
    /// [`Self::follow_cwd`] repeating it while that refresh runs.
    pub(crate) cwd_seen: Option<PathBuf>,
    pub(crate) dialog: Option<Dialog>,
    pub(crate) space_edit: Option<spaces::edit::SpaceEdit>,
    pub(crate) worktree_draft: Option<git::worktrees::Draft>,
    pub(crate) project_draft: Option<crate::desktop::spaces::project::Draft>,
    pub(crate) clones: spaces::clone::Clones,
    pub(crate) worktree_removal: Option<git::worktrees::Removal>,
    pub(crate) new_tab_menu: bool,
    pub(crate) agents_probing: bool,
    pub(crate) last_agent: Option<String>,
    pub(crate) settings_ui: settings::view::SettingsUi,
    pub(crate) dialog_focus: FocusHandle,
    /// The space whose menu is open.
    pub(crate) space_menu: Option<PathBuf>,
    pub(crate) files_menu: bool,
    pub(crate) file_menu: Option<files::menu::FileMenu>,
    pub(crate) file_edit: Option<files::menu::FileEdit>,
    pub(crate) files_error: Option<String>,
    pub(crate) history_input: Entity<InputState>,
    pub(crate) _history_changes: Subscription,
    pub(crate) history_search: bool,
    pub(crate) git_panel: git::panel::GitPanel,
    pub(crate) github: github::Account,
    pub(crate) pulls: git::pulls::PullPanel,
    /// The tab whose right-click menu is open.
    pub(crate) tab_menu: Option<tabs::menu::TabMenu>,
    /// The session whose right-click menu is open.
    pub(crate) session_menu: Option<sessions::menu::SessionMenu>,
    pub(crate) worktree_menu: Option<PathBuf>,
    pub(crate) menu_point: Option<gpui::Point<gpui::Pixels>>,
    pub(crate) tab_drop: Option<tabs::drag::TabDrop>,
    pub(crate) space_drag: Option<spaces::drag::SpaceDrag>,
    /// Each opened space's last git state (`None` outside git), so a space
    /// shows its branch at once when reopened. A space missing here is not
    /// read yet.
    pub(crate) space_git: HashMap<PathBuf, Option<crate::desktop::workspace::SpaceGit>>,
    /// The tab or space being renamed and its draft.
    pub(crate) renaming: Option<(Rename, Entity<InputState>)>,
    /// Whether the Files card shows the tree or the changes.
    pub(crate) files_view: files::FilesView,
    /// The Files card's search.
    pub(crate) find: files::search::Find,
    pub(crate) find_inputs: files::search::FindInputs,
    pub(crate) _rename_blur: Option<Subscription>,
    pub(crate) settings: Settings,
    /// Focus outside the terminal, where zoom keys apply.
    pub(crate) chrome_focus: FocusHandle,
    /// Re-sizes unset defaults when the window lands on another monitor.
    pub(crate) _screen: Subscription,
    pub(crate) monitors: Probe,
    /// The pending settled check after a bounds change; replacing it cancels it.
    pub(crate) screen_check: Task<()>,
    /// GPUI's display id at the last check.
    pub(crate) display_seen: Option<gpui::DisplayId>,
    /// Each space's last focused session.
    pub(crate) space_focus: HashMap<PathBuf, String>,
    /// Where each file and diff tab was left, as of the last save.
    pub(crate) places: std::collections::BTreeMap<String, crate::desktop::views::file::Place>,
    pub(crate) sources: std::collections::HashSet<String>,
    /// The last space shown, kept until the first refresh knows the current one.
    pub(crate) last_space: Option<PathBuf>,
    /// The window's size and place, kept for the saved state.
    pub(crate) window_state: Option<state::WindowState>,
    /// The saved state's version and fields this build does not know.
    pub(crate) state_other: serde_json::Map<String, serde_json::Value>,
    /// Where each live shell has settled, kept across refreshes.
    pub(crate) cwds: std::sync::Arc<std::sync::Mutex<super::workspace::Cwds>>,
    /// The bytes last handed to `writer`, and whether a write is due.
    pub(crate) saved: Vec<u8>,
    pub(crate) writer: state::Writer,
    pub(crate) save_pending: bool,
    pub(crate) _persist: [Subscription; 3],
    /// Per session, the newest finished agent report the user has seen.
    pub(crate) seen: HashMap<String, u64>,
    pub(crate) approve: HashMap<String, bool>,
    /// Panes whose bell rang while the user was looking elsewhere.
    pub(crate) rang: std::collections::HashSet<String>,
    pub(crate) chimed: HashMap<String, std::time::Instant>,
    pub(crate) notices: agents::Notices,
    /// The popup still up for each pane. Replacing one closes it.
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    pub(crate) popups: HashMap<String, async_channel::Sender<()>>,
    /// Results count as seen only while the window is in front.
    pub(crate) _activation: Subscription,
    /// The System theme follows the desktop's light or dark mode.
    pub(crate) _appearance: Subscription,
    /// Plan usage per signed-in provider, as last read.
    pub(crate) usage: Vec<crate::desktop::usage::Usage>,
    /// Every theme there is, the user's own included.
    pub(crate) themes: settings::themes::Themes,
    /// A newer release found by an update check.
    pub(crate) update: Option<crate::desktop::updates::Release>,
    pub(crate) usage_loading: bool,
    pub(crate) usage_open: bool,
    /// Where the language server menu opened, while it is open.
    pub(crate) server_open: bool,
    pub(crate) server_at: status_bar::Spot,
    pub(crate) branch_menu: Option<status_bar::BranchMenu>,
    pub(crate) branch_switching: Option<String>,
    pub(crate) branch_at: status_bar::Spot,
    pub(crate) changes_menu: Option<status_bar::ChangesMenu>,
    pub(crate) changes_running: Option<status_bar::ChangeAction>,
    pub(crate) changes_at: status_bar::Spot,
    /// The sidebar's help menu is open.
    pub(crate) help_menu: bool,
    pub(crate) sidebar_menu: bool,
    /// The sidebar row under the pointer, by element id, for its fill.
    pub(crate) row_hover: Option<SharedString>,
    /// The provider whose limits the usage popover lists in full.
    pub(crate) usage_detail: Option<crate::desktop::usage::Provider>,
    pub(crate) usage_focus: gpui::FocusHandle,
    pub(crate) reads: reads::Reads,
    pub(crate) worktree_details: HashMap<PathBuf, crate::desktop::workspace::Detail>,
    /// Spaces whose temporary worktrees show instead of folding into a line.
    pub(crate) temporary_open: HashSet<PathBuf>,
}

pub(super) use handoff::{Message, folder_session, launch_space, send as hand_off};

/// The root's saved state, read once at start for the window and its shell.
pub(super) struct Saved(state::State);

impl Saved {
    pub(super) fn load(root: &Path) -> Self {
        Self(state::load(root))
    }

    /// The space this launch opens, which the saved one may not be.
    pub(super) fn opening(mut self, folder: &Path) -> Self {
        self.0.space = Some(folder.to_owned());
        self
    }

    /// Where the window was last.
    pub(super) fn bounds(&self, cx: &gpui::App) -> Option<gpui::WindowBounds> {
        self.0.window.map(|window| window.bounds(cx))
    }
}

impl Shell {
    pub(super) fn new(
        root: PathBuf,
        focus: String,
        saved: Saved,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut saved = saved.0;
        // The file or diff the window was closed on; the launch names a session.
        let document = saved
            .focus
            .clone()
            .filter(|pane| files::tabs::is_document(pane));
        // Nothing restored may point at a session that is gone.
        state::prune(&mut saved, &root, &focus);
        let writer = state::Writer::new(root.clone());
        let mut monitors = Probe::new(cx);
        let (factor, display) = display::screen(&mut monitors, window, cx);
        let settings = settings::load().on_screen(factor, display);
        window.set_rem_size(px(theme::zoom::rem(settings.ui_zoom())));
        crate::desktop::terminal::input::set_keys(&settings, cx);
        theme::look::set(settings.look());
        theme::look::apply(window, cx);
        let themes = settings::themes::Themes::load();
        let light = settings::view::system_light(window);
        settings::themes::paint(&settings, &themes.library, light);
        settings::themes::save_ground(&root);
        let (terminal, subscriptions) = Self::attach(&root, &focus, &settings, window, cx);
        let status = terminal.read(cx).status();
        let names = names::load(&root);
        Self::watch(window, cx);
        Self::check_updates_on_launch(cx);
        Self::leave_on_close_request(window, cx);
        let display_seen = window.display(cx).map(|display| display.id());
        let mut tabs = saved.tabs;
        if !tabs.iter().any(|tab| tab.contains(&focus)) {
            tabs.push(tabs::Tab::new(focus.clone(), None));
        }
        let tab_mates: Vec<String> = tabs
            .iter()
            .find(|tab| tab.contains(&focus))
            .map(|tab| tab.panes().into_iter().map(str::to_owned).collect())
            .unwrap_or_default();
        // A pane maximized beside the focused one would hide it.
        let maximized = saved
            .maximized
            .filter(|pane| *pane == focus || !tab_mates.contains(pane));
        let persist = [
            cx.observe_self(|this, cx| this.persist_soon(cx)),
            cx.on_app_quit(|this, cx| {
                this.persist(cx);
                this.writer.flush();
                async {}
            }),
            // Closing the window releases the shell before the app quits.
            cx.on_release(|this, cx| {
                this.persist(cx);
                this.writer.flush();
            }),
        ];
        let panes = HashMap::from([(
            focus.clone(),
            Pane::new(terminal.clone(), subscriptions, cx),
        )]);
        let (history_input, history_changes) = history::history_input(window, cx);
        let float = saved.float;
        let floating = Floating::new(float.iter().flat_map(|float| float.tabs.clone()));
        let mut shell = Self {
            float,
            floating: std::sync::Arc::new(floating),
            float_focused: false,
            float_starting: false,
            float_grab: None,
            float_scroll: ScrollHandle::new(),
            float_preview: None,
            root,
            focus,
            terminal: Some(terminal),
            status,
            panes,
            editors: HashMap::new(),
            tabs,
            pane_scroll: ScrollHandle::new(),
            pane_reveal: Default::default(),
            pane_drop: None,
            maximized,
            closed: saved.closed.into_iter().collect(),
            pane_size: None,
            snapshot: Snapshot::default(),
            expanded: saved.expanded.into_iter().collect(),
            files_scroll: gpui::UniformListScrollHandle::new(),
            list_scroll: gpui::ScrollHandle::new(),
            files_scrolled_for: None,
            files_offsets: saved.files_scroll,
            files_pending: Default::default(),
            files_rem: std::cell::Cell::new(gpui::px(theme::zoom::BASE)),
            spinners: Default::default(),
            pulses: Default::default(),
            shimmers: Default::default(),
            glows: Default::default(),
            agent_marks: Default::default(),
            sidebar: saved.sidebar,
            // "Open on launch" off starts with the panel closed.
            files: saved.files && settings.flag("files.open"),
            sidebar_width: state::panel_width(
                saved.sidebar_width,
                theme::size::SIDEBAR,
                state::MIN_PANEL,
            ),
            files_width: state::panel_width(
                saved.files_width,
                theme::size::FILES,
                state::MIN_FILES,
            ),
            window: window.window_handle(),
            refreshes: 0,
            space_path: None,
            unfolded: saved.unfolded.into_iter().collect(),
            folded: saved.folded.into_iter().collect(),
            tab_scroll: ScrollHandle::new(),
            scrolled_to: None,
            error: None,
            titles: HashMap::new(),
            fronts: HashMap::new(),
            stale_titles: HashMap::new(),
            names,
            launcher: false,
            closing_ended: false,
            cwd_seen: None,
            dialog: None,
            dialog_focus: cx.focus_handle(),
            space_menu: None,
            files_menu: false,
            file_menu: None,
            file_edit: None,
            files_error: None,
            history_input,
            _history_changes: history_changes,
            history_search: false,
            git_panel: git::panel::GitPanel::new(window, cx),
            github: github::Account::new(window, cx),
            pulls: git::pulls::PullPanel::new(window, cx),
            tab_menu: None,
            session_menu: None,
            worktree_menu: None,
            menu_point: None,
            tab_drop: None,
            space_drag: None,
            space_git: HashMap::new(),
            renaming: None,
            files_view: match settings.text("files.tab").as_str() {
                "changes" => files::FilesView::Changes,
                "history" => files::FilesView::History,
                "pulls" => files::FilesView::Pulls,
                _ => files::FilesView::default(),
            },
            find: files::search::Find::default(),
            find_inputs: files::search::find_inputs(window, cx),
            _rename_blur: None,
            settings,
            chrome_focus: cx.focus_handle(),
            _screen: cx.observe_window_bounds(window, |this, window, cx| {
                this.window_state = Some(state::WindowState::of(window.window_bounds()));
                this.persist_soon(cx);
                this.settle_screen(window, cx)
            }),
            monitors,
            screen_check: Task::ready(()),
            display_seen,
            space_focus: saved.space_focus.into_iter().collect(),
            places: saved.places,
            sources: Default::default(),
            last_space: saved.space,
            window_state: Some(state::WindowState::of(window.window_bounds())),
            state_other: saved.other,
            saved: Vec::new(),
            writer,
            cwds: Default::default(),
            save_pending: false,
            _persist: persist,
            seen: saved.seen.into_iter().collect(),
            approve: saved.approve.into_iter().collect(),
            rang: Default::default(),
            chimed: Default::default(),
            notices: Default::default(),
            #[cfg(any(target_os = "linux", target_os = "freebsd"))]
            popups: Default::default(),
            _activation: cx.observe_window_activation(window, |this, window, cx| {
                this.see_focus(window, cx);
                this.check_themes(window, cx);
            }),
            _appearance: cx.observe_window_appearance(window, |this, window, cx| {
                this.apply_look(window, cx);
                this.restyle_files(window, cx);
                cx.notify();
            }),
            usage: Vec::new(),
            themes,
            update: None,
            usage_loading: false,
            usage_open: false,
            server_open: false,
            server_at: Default::default(),
            branch_menu: None,
            branch_switching: None,
            branch_at: Default::default(),
            changes_menu: None,
            changes_running: None,
            changes_at: Default::default(),
            help_menu: false,
            sidebar_menu: false,
            row_hover: None,
            space_edit: None,
            worktree_draft: None,
            project_draft: None,
            clones: Default::default(),
            worktree_removal: None,
            new_tab_menu: false,
            agents_probing: false,
            last_agent: saved.agent,
            settings_ui: settings::view::SettingsUi::new(window, cx),
            usage_detail: None,
            usage_focus: cx.focus_handle(),
            reads: Default::default(),
            worktree_details: HashMap::new(),
            temporary_open: HashSet::new(),
        };
        // A tiled tab shows all its panes at once.
        for pane in tab_mates {
            shell.mount(&pane, window, cx);
        }
        shell.mount_float(window, cx);
        // Each new view takes the keyboard.
        shell.focus_pane(window, cx);
        shell.listen(window, cx);
        shell.listen_for_changes(cx);
        shell.listen_for_themes(window, cx);
        shell.watch_pulls(cx);
        shell.resume_clones(cx);
        shell.poll_usage(cx);
        // Closed on a file or diff of this space: open there, not on the session.
        if let Some(pane) = document {
            let space = |pane: &str| {
                let tab = shell.tabs.iter().find(|tab| tab.contains(pane))?;
                tab.space.clone()
            };
            // A session just started has no tab space yet: the launch's.
            let here = space(&shell.focus).or_else(|| shell.last_space.clone());
            if here.is_some() && here == space(&pane) {
                // A document names no space; the first refresh has not run.
                shell.space_path = here;
                shell.open(pane, window, cx);
            }
        }
        shell
    }

    /// The window's state as saved in `state.json`.
    fn state(&self) -> state::State {
        state::State {
            version: state::VERSION,
            window: self.window_state,
            focus: Some(self.focus.clone()).filter(|focus| !focus.is_empty()),
            space: self.last_space.clone(),
            tabs: self.tabs.clone(),
            space_focus: self.space_focus.clone().into_iter().collect(),
            places: self.places.clone(),
            maximized: self.maximized.clone(),
            closed: self.closed.iter().cloned().collect(),
            sidebar: self.sidebar,
            files: self.files,
            sidebar_width: self.sidebar_width,
            files_width: self.files_width,
            expanded: self.expanded.iter().cloned().collect(),
            files_scroll: self.files_offsets.clone(),
            unfolded: self.unfolded.iter().cloned().collect(),
            folded: self.folded.iter().cloned().collect(),
            seen: self.seen.clone().into_iter().collect(),
            approve: self.approve.clone().into_iter().collect(),
            agent: self.last_agent.clone(),
            float: self.float.clone(),
            other: self.state_other.clone(),
        }
    }

    /// Save within [`SAVE_DELAY`] of a change. A burst of changes saves once,
    /// and a steady stream still saves every [`SAVE_DELAY`].
    pub(crate) fn persist_soon(&mut self, cx: &mut Context<Self>) {
        if self.save_pending {
            return;
        }
        self.save_pending = true;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_DELAY).await;
            let _ = this.update(cx, |this, cx| this.persist(cx));
        })
        .detach();
    }

    /// Write the state now if it changed since the last write.
    fn persist(&mut self, cx: &gpui::App) {
        self.save_pending = false;
        for (key, tab) in &self.editors {
            if let Some(place) = tab.view.place(cx) {
                self.places.insert(key.clone(), place);
            }
        }
        self.remember_files_scroll();
        let tabs = &self.tabs;
        self.places
            .retain(|pane, _| tabs.iter().any(|tab| tab.contains(pane)));
        if let Some(space) = self.space_now() {
            if files::tabs::remembered(&self.focus) {
                self.space_focus.insert(space.clone(), self.focus.clone());
            }
            self.last_space = Some(space);
        }
        let bytes = match state::encode(&self.state()) {
            Ok(bytes) if bytes != self.saved => bytes,
            Ok(_) => return,
            Err(error) => return eprintln!("limora: state not saved: {error:#}"),
        };
        self.writer.submit(bytes.clone());
        self.saved = bytes;
    }

    pub(crate) fn leave(&mut self, cx: &gpui::App) -> ! {
        self.persist(cx);
        self.writer.flush();
        unsafe { nix::libc::_exit(0) }
    }

    fn leave_on_close_request(window: &mut Window, cx: &mut Context<Self>) {
        let shell = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            shell
                .update(cx, |shell, cx| shell.close_window(window, cx))
                .is_err()
        });
    }

    /// Refresh the workspace periodically, and follow the window's monitor.
    fn watch(window: &mut Window, cx: &mut Context<Self>) {
        crate::desktop::bench::watch(window, cx);
        cx.spawn(async move |this, cx| {
            let _ = this.update(cx, |this, cx| this.look_for_agents(cx));
        })
        .detach();
        cx.spawn(async move |this, cx| {
            loop {
                if this
                    .update(cx, |this, cx| {
                        this.refresh_sessions(cx);
                        this.recheck_find(cx);
                    })
                    .is_err()
                {
                    break;
                }
                cx.background_executor().timer(REFRESH).await;
            }
        })
        .detach();
        // A commit's diff closes once a rebase or amend drops the commit.
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(REFRESH).await;
                let Ok(diffs) = this.update(cx, |this, _| this.due_commit_diffs()) else {
                    break;
                };
                if diffs.is_empty() {
                    continue;
                }
                let gone: Vec<String> = cx
                    .background_executor()
                    .spawn(async move {
                        diffs
                            .into_iter()
                            .filter(|(_, cwd, id)| !crate::desktop::git::diff::in_history(cwd, id))
                            .map(|(key, ..)| key)
                            .collect()
                    })
                    .await;
                let closed = this.update_in(cx, |this, window, cx| {
                    for key in gone {
                        this.close_pane(&key, window, cx);
                    }
                });
                if closed.is_err() {
                    break;
                }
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
    pub(crate) fn attach(
        root: &Path,
        selector: &str,
        settings: &Settings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Entity<TerminalView>, [Subscription; 4]) {
        let terminal = cx.new(|cx| TerminalView::new(root, selector, settings, window, cx));
        // Output re-renders only the pane; the chrome follows the focused
        // pane's status, and hidden panes follow its size.
        let key = selector.to_owned();
        let observe = cx.observe_in(&terminal, window, move |this, terminal, window, cx| {
            let revealed = terminal.read(cx).revealed();
            if let Some(pane) = this.panes.get_mut(&key)
                && pane.revealed != revealed
            {
                pane.revealed = revealed;
                cx.notify();
            }
            this.follow_agent(&key, &terminal, window, cx);
            if this.terminal.as_ref() != Some(&terminal) {
                // A split's other panes still name their headers.
                this.note_title(&key, &terminal, cx);
                if this.floats(&key) {
                    if this.float_front() == Some(&key) {
                        this.see_focus(window, cx);
                    }
                    this.close_ended_floating(cx);
                }
                return;
            }
            this.see_focus(window, cx);
            this.share_size(terminal.read(cx).size(), cx);
            let mut status = terminal.read(cx).status();
            // Codex turns a spinner in its title; the chrome must not follow.
            if let Some(title) = &mut status.title {
                *title = names::without_spinner(title).to_owned();
            }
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
                        this.mark_read(cx);
                        // Scrolling the strip mid-press would move the cells
                        // under the pointer and break a selection started there.
                        this.pane_reveal.set(false);
                    }
                }
                // Only moves focus between panes, never out of a text field,
                // and doesn't count as reading the pane's results.
                PaneCommand::Hovered => {
                    let free = window.focused(cx).is_none()
                        || this.chrome_focus.is_focused(window)
                        || this
                            .panes
                            .values()
                            .any(|pane| pane.view.read(cx).focused(window));
                    if free && let Some(selector) = this.selector_of(terminal) {
                        terminal.update(cx, |terminal, cx| terminal.focus(window, cx));
                        this.open(selector, window, cx);
                        this.pane_reveal.set(false);
                    }
                }
                PaneCommand::Bell => {
                    if let Some(selector) = this.selector_of(terminal) {
                        this.ring(&selector, window, cx);
                    }
                }
                command => {
                    let selector = this.selector_of(terminal);
                    if selector.is_some_and(|selector| this.floats(&selector)) {
                        this.float_command(*command, window, cx);
                    } else {
                        this.command(*command, window, cx);
                    }
                }
            }
        });
        let links = cx.subscribe_in(&terminal, window, |this, _, link: &OpenFile, window, cx| {
            this.edit_file(link.clone(), window, cx)
        });
        let key = selector.to_owned();
        let notices = cx.subscribe_in(
            &terminal,
            window,
            move |this, _, notice: &ProgramNotice, window, cx| {
                this.program_notice(&key, notice, window, cx)
            },
        );
        (terminal, [observe, commands, links, notices])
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
            if !shown.contains(selector) && !self.floats(selector) {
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
        let title = names::without_spinner(&title).to_owned();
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
    pub(crate) fn terminal_focused(&self, window: &Window, cx: &gpui::App) -> bool {
        self.shown()
            .is_some_and(|pane| pane.focus.is_focused(window))
            || self.file_focused(window, cx)
    }

    /// The visible terminal's pane.
    pub(crate) fn shown(&self) -> Option<&Pane> {
        let terminal = self.terminal.as_ref()?;
        self.panes.values().find(|pane| &pane.view == terminal)
    }

    pub(crate) fn current_space(&self) -> Option<&Space> {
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
        let now = limora_core::process::cwd(pid);
        if now.is_some() && now != self.snapshot.cwd && now != self.cwd_seen {
            self.cwd_seen = now;
            self.refresh_sessions(cx);
            // A folder shows once it has held; look again when it would have.
            cx.spawn(async move |this, cx| {
                let settle = super::workspace::SETTLE + Duration::from_millis(50);
                cx.background_executor().timer(settle).await;
                let _ = this.update(cx, |this, cx| this.refresh_sessions(cx));
            })
            .detach();
        }
    }

    pub(crate) fn cwd(&self) -> Option<PathBuf> {
        self.snapshot
            .cwd
            .clone()
            .or_else(|| self.status.reported.clone())
    }
}
