//! What the workspace chrome shows: the saved spaces with the coordinator's
//! sessions inside them, and git and file state for the focused directory.
//! Gathered off the UI thread.
mod details;
mod files;
mod makers;
mod sessions;
mod spaces;
mod worktrees;

use crate::coordinator::{self, wire::Request};
pub use details::{Detail, Details};
pub use files::Entry;
use files::files;
pub use limora_git::{Badge, Git, Summary as SpaceGit};
use limora_git::{summary as space_git, toplevel};
use sessions::settle;
pub use sessions::{Cwds, SETTLE, Session, State, foreground, login_shell};
use spaces::spaces;
pub use spaces::{Space, folder_name};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    time::Duration,
};
pub(crate) use worktrees::clear_cache;
pub use worktrees::{Signals, Worktree};

#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub spaces: Vec<Space>,
    /// The floating space's sessions; no saved space lists them.
    pub floating: Space,
    /// The open space's folder and its git state, `None` outside a
    /// repository. Only the open space is read, each refresh.
    pub space_git: Option<(PathBuf, Option<SpaceGit>)>,
    pub cwd_git: Option<SpaceGit>,
    pub core_error: Option<String>,
    /// Sessions the core continued in another, and which.
    pub replaced: HashMap<String, String>,
    /// The focused session's current directory.
    pub cwd: Option<PathBuf>,
    pub git: Git,
    pub files: Vec<Entry>,
    /// The directory's commit history, newest first.
    pub commits: Vec<limora_git::log::Commit>,
    pub commits_read: bool,
}

impl Snapshot {
    pub fn session(&self, selector: &str) -> Option<(&Space, &Session)> {
        if selector.is_empty() {
            return None;
        }
        self.spaces
            .iter()
            .chain(std::iter::once(&self.floating))
            .find_map(|space| {
                space
                    .sessions
                    .iter()
                    .find(|session| session.selector == selector || session.id == selector)
                    .map(|session| (space, session))
            })
    }
}

/// The sessions of the floating space. One stays here once closed, so it
/// never shows in a space while it ends.
#[derive(Default)]
pub struct Floating {
    sessions: std::sync::Mutex<HashSet<String>>,
    /// Held while one starts, so no refresh lists it before it is known here.
    starting: std::sync::Mutex<()>,
}

fn hold<T>(lock: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    lock.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl Floating {
    pub fn new(sessions: impl IntoIterator<Item = String>) -> Self {
        Self {
            sessions: std::sync::Mutex::new(sessions.into_iter().collect()),
            ..Self::default()
        }
    }

    /// Run `start`, whose session belongs here.
    pub fn start<E>(&self, start: impl FnOnce() -> Result<String, E>) -> Result<String, E> {
        let _starting = hold(&self.starting);
        let selector = start()?;
        hold(&self.sessions).insert(selector.clone());
        Ok(selector)
    }

    pub fn holds(&self, selector: &str) -> bool {
        hold(&self.sessions).contains(selector)
    }

    /// The sessions here, with those that continue a replaced one.
    fn known(&self, replaced: &HashMap<String, String>) -> HashSet<String> {
        drop(hold(&self.starting));
        let mut sessions = hold(&self.sessions);
        let continued: Vec<String> = sessions
            .iter()
            .map(|old| crate::desktop::tabs::names::successor(replaced, old).to_owned())
            .collect();
        sessions.extend(continued);
        sessions.clone()
    }
}

pub struct Query {
    pub root: PathBuf,
    pub floating: std::sync::Arc<Floating>,
    pub focus: String,
    /// OSC 7 directory from the focused terminal, used when /proc is unavailable.
    pub reported: Option<PathBuf>,
    /// The focused space's folder, shown when no tab is open.
    pub space: Option<PathBuf>,
    pub expanded: HashSet<PathBuf>,
    pub cwds: std::sync::Arc<std::sync::Mutex<Cwds>>,
    /// How many commits to read, newest first; none when 0.
    pub commits: usize,
    pub lines: bool,
    pub listed: Signals,
    pub show_new: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Target {
    pub open: Option<PathBuf>,
    pub cwd: Option<PathBuf>,
}

impl Target {
    pub fn folders(&self) -> impl Iterator<Item = &PathBuf> {
        self.open.iter().chain(&self.cwd)
    }
}

pub fn sessions(request: &Query) -> Snapshot {
    let mut snapshot = Snapshot::default();
    let gather = worktrees::Gather {
        signals: request.listed.clone(),
        show_new: request.show_new,
    };
    match coordinator::request_within(&request.root, Request::List, Duration::from_secs(2))
        .and_then(limora_core::api::entries)
    {
        Ok(list) => {
            snapshot.replaced = sessions::replaced(&list);
            let floating = request.floating.known(&snapshot.replaced);
            let (floating, list): (Vec<_>, Vec<_>) = list.into_iter().partition(|entry| {
                entry
                    .name
                    .as_ref()
                    .is_some_and(|name| floating.contains(name))
            });
            snapshot.spaces = spaces(&request.root, &list, &gather);
            snapshot.floating.sessions = floating.iter().filter_map(sessions::session).collect();
        }
        Err(error) => {
            // Saved spaces still show while the core is down.
            snapshot.spaces = spaces(&request.root, &[], &gather);
            snapshot.core_error = Some(format!("{error:#}"));
        }
    }
    let shown = snapshot.spaces.iter_mut().chain([&mut snapshot.floating]);
    settle(shown, &request.cwds);
    snapshot
}

pub fn target(request: &Query, snapshot: &Snapshot) -> Target {
    let open = snapshot
        .session(&request.focus)
        .map(|(space, _)| space.path.clone())
        .or_else(|| request.space.clone());
    let focused = snapshot.session(&request.focus).map(|(_, s)| s.clone());
    let cwd = match &focused {
        Some(session) if session.state == State::Live => Some(session.cwd.clone()),
        Some(session) => request.reported.clone().or(Some(session.cwd.clone())),
        None => request.reported.clone().or(request.space.clone()),
    };
    Target { open, cwd }
}

pub fn read(request: &Query, target: &Target) -> Snapshot {
    let mut snapshot = Snapshot {
        space_git: target.open.clone().map(|path| {
            let git = space_git(&path);
            (path, git)
        }),
        cwd: target.cwd.clone(),
        ..Snapshot::default()
    };
    snapshot.cwd_git =
        snapshot
            .cwd
            .as_deref()
            .and_then(toplevel)
            .and_then(|top| match &snapshot.space_git {
                Some((path, git)) if *path == top => git.clone(),
                _ => space_git(&top),
            });
    if let Some(cwd) = snapshot.cwd.clone().filter(|cwd| cwd.is_dir()) {
        snapshot.git = limora_git::status(&cwd, request.lines);
        snapshot.files = files(&cwd, &snapshot.git, &request.expanded);
        if request.commits > 0 && snapshot.git.repository {
            snapshot.commits = limora_git::log::log(&cwd, request.commits);
        }
        snapshot.commits_read = request.commits > 0;
    }
    snapshot
}
