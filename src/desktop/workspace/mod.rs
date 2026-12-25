//! What the workspace chrome shows: the saved spaces with the coordinator's
//! sessions inside them, and git and file state for the focused directory.
//! Gathered off the UI thread.
mod files;
mod sessions;
mod spaces;
mod worktrees;

use crate::coordinator::{self, wire::Request};
pub use files::Entry;
use files::files;
pub use limora_git::{Badge, Git, Summary as SpaceGit};
use limora_git::{summary as space_git, toplevel};
use sessions::settle;
pub use sessions::{
    Cwds, SETTLE, Session, State, foreground, foreground_leader, login_shell, process_cwd,
};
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
        self.spaces.iter().find_map(|space| {
            space
                .sessions
                .iter()
                .find(|session| session.selector == selector || session.id == selector)
                .map(|session| (space, session))
        })
    }
}

pub struct Query {
    pub root: PathBuf,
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
            snapshot.spaces = spaces(&request.root, &list, &gather);
            snapshot.replaced = sessions::replaced(&list);
        }
        Err(error) => {
            // Saved spaces still show while the core is down.
            snapshot.spaces = spaces(&request.root, &[], &gather);
            snapshot.core_error = Some(format!("{error:#}"));
        }
    }
    settle(&mut snapshot.spaces, &request.cwds);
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
