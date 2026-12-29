//! The window's state in `<root>/state.json`, restored on the next start.
//! See `docs/plans/07-desktop-state.md`. The coordinator ignores this file.
//!
//! Writes go to a temporary file that is synced and renamed into place; the
//! previous file stays as `state.json.bak` for a write cut short. Fields this
//! build does not know are kept on save.
use crate::desktop::{float::Float, tabs::Tab};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::Write,
    path::{Component, Path, PathBuf},
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
};

const FILE: &str = "state.json";
const BACKUP: &str = "state.json.bak";
pub(crate) const VERSION: u32 = 1;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct State {
    pub version: u32,
    pub window: Option<WindowState>,
    /// The focused pane: a session's selector, or a file or diff tab's key.
    pub focus: Option<String>,
    /// The open space's folder, reopened by a launch that names no folder.
    pub space: Option<PathBuf>,
    /// Every space's tabs, in strip order.
    pub tabs: Vec<Tab>,
    /// Each space's last focused pane, so reopening a space returns to it.
    pub space_focus: BTreeMap<PathBuf, String>,
    /// Where each file and diff tab was left: caret and scroll.
    pub places: BTreeMap<String, crate::desktop::views::file::Place>,
    pub maximized: Option<String>,
    /// Sessions whose pane was closed; they stay in the sidebar only.
    pub closed: BTreeSet<String>,
    pub sidebar: bool,
    pub files: bool,
    /// Panel widths in design pixels, so they hold at any zoom.
    pub sidebar_width: f32,
    pub files_width: f32,
    /// Folders expanded in Files.
    pub expanded: BTreeSet<PathBuf>,
    /// How far Files was scrolled, per folder, in design pixels.
    pub files_scroll: BTreeMap<PathBuf, f32>,
    /// Sidebar spaces open as cards besides the focused one, and spaces
    /// that stay folded while focused.
    pub unfolded: BTreeSet<PathBuf>,
    pub folded: BTreeSet<PathBuf>,
    /// Per session, the newest finished agent report the user has seen
    /// (Unix milliseconds); a newer one is unread.
    pub seen: BTreeMap<String, u64>,
    pub approve: BTreeMap<String, bool>,
    pub agent: Option<String>,
    /// The floating space, until it is closed.
    pub float: Option<Float>,
    #[serde(flatten)]
    pub other: Map<String, Value>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            version: VERSION,
            window: None,
            focus: None,
            space: None,
            tabs: Vec::new(),
            space_focus: BTreeMap::new(),
            places: BTreeMap::new(),
            maximized: None,
            closed: BTreeSet::new(),
            sidebar: true,
            files: true,
            sidebar_width: crate::desktop::ui::theme::size::SIDEBAR,
            files_width: crate::desktop::ui::theme::size::FILES,
            expanded: BTreeSet::new(),
            files_scroll: BTreeMap::new(),
            unfolded: BTreeSet::new(),
            folded: BTreeSet::new(),
            seen: BTreeMap::new(),
            approve: BTreeMap::new(),
            agent: None,
            float: None,
            other: Map::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum WindowMode {
    #[default]
    Windowed,
    Maximized,
    Fullscreen,
}

/// Logical pixels; for a maximized window, the size it restores to.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct WindowState {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    #[serde(default)]
    pub mode: WindowMode,
}

impl WindowState {
    pub fn of(bounds: gpui::WindowBounds) -> Self {
        let (mode, rect) = match bounds {
            gpui::WindowBounds::Windowed(rect) => (WindowMode::Windowed, rect),
            gpui::WindowBounds::Maximized(rect) => (WindowMode::Maximized, rect),
            gpui::WindowBounds::Fullscreen(rect) => (WindowMode::Fullscreen, rect),
        };
        Self {
            x: rect.origin.x.into(),
            y: rect.origin.y.into(),
            width: rect.size.width.into(),
            height: rect.size.height.into(),
            mode,
        }
    }

    /// The bounds to open with. A window whose place is on no current display,
    /// such as an unplugged monitor, keeps its size and opens centred.
    pub fn bounds(self, cx: &gpui::App) -> gpui::WindowBounds {
        use gpui::{Bounds, point, px, size};
        let rect = Bounds::new(
            point(px(self.x), px(self.y)),
            size(px(self.width.max(MIN_SIDE)), px(self.height.max(MIN_SIDE))),
        );
        let visible = cx
            .displays()
            .iter()
            .any(|display| display.bounds().intersects(&rect));
        let rect = if visible {
            rect
        } else {
            Bounds::centered(None, rect.size, cx)
        };
        match self.mode {
            WindowMode::Windowed => gpui::WindowBounds::Windowed(rect),
            WindowMode::Maximized => gpui::WindowBounds::Maximized(rect),
            WindowMode::Fullscreen => gpui::WindowBounds::Fullscreen(rect),
        }
    }
}

/// The smallest saved window side restored, in logical pixels.
const MIN_SIDE: f32 = 320.;
/// The range a side panel is dragged within, in design pixels.
pub(crate) const MIN_PANEL: f32 = 200.;
/// The files panel needs a little more for its toolbar.
pub(crate) const MIN_FILES: f32 = crate::desktop::ui::theme::size::FILES;
pub(crate) const MAX_PANEL: f32 = 640.;

/// `width` kept from `min` to the panel maximum; `default` when it is not a
/// number.
pub(crate) fn panel_width(width: f32, default: f32, min: f32) -> f32 {
    match width.is_finite() {
        true => width.clamp(min, MAX_PANEL),
        false => default,
    }
}

/// The saved state, else its backup, else defaults. Never fails.
pub(crate) fn load(root: &Path) -> State {
    for name in [FILE, BACKUP] {
        let Ok(bytes) = fs::read(root.join(name)) else {
            continue;
        };
        match serde_json::from_slice(&bytes) {
            Ok(state) => return state,
            Err(error) => eprintln!("limora: ignoring {name}: {error}"),
        }
    }
    State::default()
}

pub(crate) fn encode(state: &State) -> Result<Vec<u8>> {
    Ok(serde_json::to_vec_pretty(state)?)
}

/// Replace the saved state with `bytes` from [`encode`].
pub(crate) fn write(root: &Path, bytes: &[u8]) -> Result<()> {
    let temporary = root.join(format!("{FILE}.tmp"));
    let mut file = File::create(&temporary).context("create state")?;
    file.write_all(bytes).context("write state")?;
    file.sync_all().context("sync state")?;
    let current = root.join(FILE);
    if current.exists() {
        fs::rename(&current, root.join(BACKUP)).context("keep the previous state")?;
    }
    fs::rename(&temporary, &current).context("replace state")?;
    // The renames are durable once the folder is synced.
    File::open(root)
        .and_then(|folder| folder.sync_all())
        .context("sync state folder")
}

/// Drop what refers to sessions whose recording under `root` is gone, so a
/// restored window never attaches to them. `keep`, the pane the window opens
/// on, stays even unrecorded: it may be a session id rather than a folder.
/// Damaged tabs go first.
pub(crate) fn prune(state: &mut State, root: &Path, keep: &str) {
    // A file tab stays while its file does, a diff while its folder does.
    let exists = |pane: &str| {
        pane == keep
            || recorded(root, pane)
            || crate::desktop::files::tabs::file_path(pane).is_some_and(Path::is_file)
            || crate::desktop::views::diff::parse_key(pane).is_some_and(|(cwd, _)| cwd.is_dir())
            || crate::desktop::views::pull::parse_key(pane).is_some_and(|(cwd, _)| cwd.is_dir())
    };
    state.tabs.retain(Tab::sound);
    state.tabs.retain_mut(|tab| tab.retain(exists));
    state.space_focus.retain(|_, pane| exists(pane));
    state.places.retain(|pane, _| exists(pane));
    state.maximized = state.maximized.take().filter(|pane| exists(pane));
    state.closed.retain(|pane| recorded(root, pane));
    state.seen.retain(|pane, _| exists(pane));
    state.approve.retain(|pane, _| recorded(root, pane));
    // The pane the window opens on is a tab of its own.
    state.float = state
        .float
        .take()
        .and_then(|float| float.keep(|pane| pane != keep && recorded(root, pane)));
}

/// Whether `pane` names a recording folder directly under `root`.
fn recorded(root: &Path, pane: &str) -> bool {
    let mut parts = Path::new(pane).components();
    matches!(
        (parts.next(), parts.next()),
        (Some(Component::Normal(_)), None)
    ) && root.join(pane).is_dir()
}

/// Writes the state off the UI thread, one write at a time. Only the newest
/// bytes are written; older ones still waiting are skipped.
pub(crate) struct Writer {
    shared: Arc<Shared>,
    /// Without a thread, writes happen in [`Writer::submit`].
    threaded: bool,
    root: PathBuf,
}

#[derive(Default)]
struct Shared {
    slot: Mutex<Slot>,
    changed: Condvar,
}

#[derive(Default)]
struct Slot {
    pending: Option<Vec<u8>>,
    busy: bool,
    closed: bool,
}

impl Shared {
    fn slot(&self) -> MutexGuard<'_, Slot> {
        self.slot.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wait<'a>(&self, slot: MutexGuard<'a, Slot>) -> MutexGuard<'a, Slot> {
        self.changed
            .wait(slot)
            .unwrap_or_else(PoisonError::into_inner)
    }
}

impl Writer {
    pub(crate) fn new(root: PathBuf) -> Self {
        let shared = Arc::new(Shared::default());
        let worker = (shared.clone(), root.clone());
        let threaded = std::thread::Builder::new()
            .name("limora-state".into())
            .spawn(move || write_loop(&worker.0, &worker.1))
            .inspect_err(|error| eprintln!("limora: state written inline: {error}"))
            .is_ok();
        Self {
            shared,
            threaded,
            root,
        }
    }

    pub(crate) fn submit(&self, bytes: Vec<u8>) {
        if !self.threaded {
            return report(write(&self.root, &bytes));
        }
        self.shared.slot().pending = Some(bytes);
        self.shared.changed.notify_all();
    }

    /// Wait until everything submitted is on disk.
    pub(crate) fn flush(&self) {
        let mut slot = self.shared.slot();
        while slot.pending.is_some() || slot.busy {
            slot = self.shared.wait(slot);
        }
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        self.shared.slot().closed = true;
        self.shared.changed.notify_all();
    }
}

fn write_loop(shared: &Shared, root: &Path) {
    let mut slot = shared.slot();
    loop {
        if let Some(bytes) = slot.pending.take() {
            slot.busy = true;
            drop(slot);
            report(write(root, &bytes));
            slot = shared.slot();
            slot.busy = false;
            shared.changed.notify_all();
        } else if slot.closed {
            return;
        } else {
            slot = shared.wait(slot);
        }
    }
}

fn report(result: Result<()>) {
    if let Err(error) = result {
        eprintln!("limora: state not saved: {error:#}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::tabs::Axis;

    fn sample() -> State {
        let mut tab = Tab::new("a".into(), Some("/src".into()));
        tab.split("b".into(), Axis::Row);
        tab.layout.resize(&[], 0, 0.3, 0.1);
        State {
            window: Some(WindowState {
                x: 10.,
                y: 20.,
                width: 1440.,
                height: 880.,
                mode: WindowMode::Maximized,
            }),
            focus: Some("b".into()),
            space: Some("/src".into()),
            tabs: vec![tab],
            space_focus: BTreeMap::from([("/src".into(), "b".into())]),
            places: BTreeMap::from([(
                "b".into(),
                crate::desktop::views::file::Place {
                    line: 40,
                    column: 7,
                    top: 31.5,
                },
            )]),
            closed: BTreeSet::from(["c".into()]),
            sidebar: false,
            sidebar_width: 300.,
            expanded: BTreeSet::from(["/src/docs".into()]),
            files_scroll: BTreeMap::from([("/src".into(), 240.)]),
            unfolded: BTreeSet::from(["/other".into()]),
            folded: BTreeSet::from(["/src".into()]),
            ..State::default()
        }
    }

    #[test]
    fn a_written_state_loads_back() -> Result<()> {
        let root = tempfile::tempdir()?;
        let state = sample();
        write(root.path(), &encode(&state)?)?;
        let loaded = load(root.path());
        // Tab ids are per run; everything else round-trips.
        assert_eq!(loaded.tabs[0].layout, state.tabs[0].layout);
        assert_eq!(
            State {
                tabs: Vec::new(),
                ..loaded
            },
            State {
                tabs: Vec::new(),
                ..state
            }
        );
        Ok(())
    }

    #[test]
    fn damaged_files_and_no_files_give_defaults() -> Result<()> {
        let root = tempfile::tempdir()?;
        write(root.path(), &encode(&sample())?)?;
        write(root.path(), &encode(&sample())?)?;
        fs::write(root.path().join(FILE), b"{ cut short")?;
        fs::write(root.path().join(BACKUP), b"not json")?;
        assert_eq!(load(root.path()), State::default());
        let empty = tempfile::tempdir()?;
        assert_eq!(load(empty.path()), State::default());
        Ok(())
    }

    #[test]
    fn the_backup_is_the_previous_write() -> Result<()> {
        let root = tempfile::tempdir()?;
        write(root.path(), &encode(&sample())?)?;
        write(root.path(), &encode(&State::default())?)?;
        fs::write(root.path().join(FILE), b"{ cut short")?;
        assert_eq!(load(root.path()).focus.as_deref(), Some("b"));
        Ok(())
    }

    #[test]
    fn panes_whose_recording_is_gone_are_dropped() -> Result<()> {
        let root = tempfile::tempdir()?;
        fs::create_dir(root.path().join("a"))?;
        let mut state = sample();
        let mut lone = Tab::new("c".into(), Some("/src".into()));
        lone.split("b".into(), Axis::Column);
        state.tabs.push(lone);
        state.tabs.push(Tab::new("../escape".into(), None));
        state.space_focus.insert("/other".into(), "b".into());
        state.maximized = Some("b".into());
        // "c" is the pane the window opens on; it stays without a recording.
        prune(&mut state, root.path(), "c");
        let panes: Vec<Vec<&str>> = state.tabs.iter().map(Tab::panes).collect();
        assert_eq!(panes, [vec!["a"], vec!["c"]]);
        assert_eq!(state.tabs[0].focus, "a");
        assert!(state.space_focus.is_empty() && state.maximized.is_none());
        assert!(state.closed.is_empty());
        Ok(())
    }

    #[test]
    fn the_floating_space_keeps_only_recorded_sessions() -> Result<()> {
        let root = tempfile::tempdir()?;
        fs::create_dir(root.path().join("a"))?;
        fs::create_dir(root.path().join("b"))?;
        let float = |tabs: &[&str], active: &str| Float {
            tabs: tabs.iter().map(|tab| (*tab).to_owned()).collect(),
            active: active.into(),
            ..Float::default()
        };
        let mut state = State {
            float: Some(float(&["a", "gone", "b"], "gone")),
            ..State::default()
        };
        write(root.path(), &encode(&state)?)?;
        assert_eq!(load(root.path()).float, state.float);
        prune(&mut state, root.path(), "b");
        assert_eq!(state.float, Some(float(&["a"], "a")));
        state.float = Some(float(&["gone"], "gone"));
        prune(&mut state, root.path(), "");
        assert_eq!(state.float, None);
        Ok(())
    }

    #[test]
    fn the_writer_keeps_the_newest_bytes() -> Result<()> {
        let root = tempfile::tempdir()?;
        let writer = Writer::new(root.path().to_owned());
        for focus in ["a", "b", "c"] {
            let state = State {
                focus: Some(focus.into()),
                ..State::default()
            };
            writer.submit(encode(&state)?);
        }
        writer.flush();
        assert_eq!(load(root.path()).focus.as_deref(), Some("c"));
        Ok(())
    }

    #[test]
    fn panel_widths_stay_in_range() {
        assert_eq!(panel_width(300., 272., MIN_PANEL), 300.);
        assert_eq!(panel_width(20., 272., MIN_PANEL), MIN_PANEL);
        assert_eq!(panel_width(205., 312., MIN_FILES), MIN_FILES);
        assert_eq!(panel_width(5000., 272., MIN_PANEL), MAX_PANEL);
        assert_eq!(panel_width(f32::NAN, 272., MIN_PANEL), 272.);
        let state: State = serde_json::from_str(r#"{"sidebar_width": 10}"#).unwrap();
        assert_eq!(state.sidebar_width, 10.);
        assert_eq!(state.files_width, State::default().files_width);
    }

    #[test]
    fn a_state_saved_before_the_open_space_was_kept_still_loads() {
        let state: State =
            serde_json::from_str(r#"{"focus": "a", "space_focus": {"/p": "a"}}"#).unwrap();
        assert_eq!(state.space, None);
        assert_eq!(state.focus.as_deref(), Some("a"));
        assert_eq!(state.space_focus.len(), 1);
    }

    #[test]
    fn unknown_fields_survive_a_save() -> Result<()> {
        let root = tempfile::tempdir()?;
        fs::write(
            root.path().join(FILE),
            br#"{"version": 9, "panels": {"width": 300}, "sidebar": false}"#,
        )?;
        let state = load(root.path());
        assert!(!state.sidebar);
        write(root.path(), &encode(&state)?)?;
        let saved: Value = serde_json::from_slice(&fs::read(root.path().join(FILE))?)?;
        assert_eq!(saved["panels"]["width"], 300);
        assert_eq!(saved["version"], 9);
        Ok(())
    }
}
