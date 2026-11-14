//! What the workspace chrome shows: the saved spaces with the coordinator's
//! sessions inside them, and git and file state for the focused directory.
//! Gathered off the UI thread.
use super::spaces as store;
use crate::core::agents;
use crate::core::coordinator::{self, wire::Request};
use crate::terminal::status::Records;
use git2::{DiffOptions, Repository, Status, StatusOptions};
use limora_core::api::{Recording, RecordingState};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    hash::{DefaultHasher, Hash, Hasher},
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex, OnceLock, PoisonError},
    time::{Duration, SystemTime},
};

type LineTotals = ((usize, usize), (usize, usize));

static LINE_TOTALS: LazyLock<Mutex<HashMap<PathBuf, (u64, LineTotals)>>> =
    LazyLock::new(Default::default);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// The worker answers and the program runs.
    Live,
    /// The program exited; the recording stays readable.
    Ended,
    /// The worker is gone but its recording survives (for example after reboot).
    Recovered,
}

#[derive(Clone, Debug)]
pub struct Session {
    /// Recording directory name; unique even when recordings share an id.
    pub selector: String,
    /// Session id; a selector is unique even where ids repeat.
    pub id: String,
    pub program: String,
    pub cwd: PathBuf,
    /// Where the session started.
    start: PathBuf,
    pub state: State,
    /// An interactive shell rather than a program or script run through one.
    shell: bool,
    /// The live program's local process id.
    pub pid: Option<u32>,
    /// The program in front on its terminal, such as `claude` inside `zsh`.
    pub foreground: Option<String>,
    /// What programs in it report through OSC 7501.
    pub status: Records,
    /// The window title the program last set, such as an agent's
    /// conversation title; empty when none.
    pub title: String,
    created: SystemTime,
}

#[derive(Clone, Debug)]
pub struct Space {
    pub name: String,
    /// The saved icon's name, when the user picked one.
    pub icon: Option<String>,
    pub path: PathBuf,
    pub sessions: Vec<Session>,
}

impl Session {
    /// Time since the session was created.
    pub fn age(&self) -> Duration {
        self.created.elapsed().unwrap_or_default()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Badge {
    Modified,
    Added,
    Deleted,
    Untracked,
    Conflicted,
}

impl Badge {
    pub fn letter(self) -> &'static str {
        match self {
            Badge::Modified => "M",
            Badge::Added => "A",
            Badge::Deleted => "D",
            Badge::Untracked => "U",
            Badge::Conflicted => "!",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub path: PathBuf,
    pub name: String,
    pub depth: usize,
    pub directory: bool,
    pub expanded: bool,
    pub ignored: bool,
    pub badge: Option<Badge>,
}

#[derive(Clone, Debug, Default)]
pub struct Git {
    pub repository: bool,
    pub changed: usize,
    pub staged: usize,
    pub modified: usize,
    pub untracked: usize,
    pub conflicted: usize,
    pub staged_lines: (usize, usize),
    pub unstaged_lines: (usize, usize),
    badges: HashMap<PathBuf, Badge>,
    staged_badges: HashMap<PathBuf, Badge>,
    unstaged_badges: HashMap<PathBuf, Badge>,
    ignored: Vec<PathBuf>,
}

/// The open space's branch and uncommitted edits to files git tracks, as
/// `git diff HEAD` counts them; new files are not counted.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SpaceGit {
    pub branch: Option<String>,
    /// Tracked files with edits, and the lines added and removed in them.
    pub files: usize,
    pub added: usize,
    pub removed: usize,
    pub stashes: usize,
    pub ahead: usize,
    pub behind: usize,
}

#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub spaces: Vec<Space>,
    /// The open space's folder and its git state, `None` outside a
    /// repository. Only the open space is read, each refresh.
    pub space_git: Option<(PathBuf, Option<SpaceGit>)>,
    pub cwd_git: Option<SpaceGit>,
    pub core_error: Option<String>,
    /// The focused session's current directory.
    pub cwd: Option<PathBuf>,
    pub git: Git,
    pub files: Vec<Entry>,
    /// The directory's commit history, newest first.
    pub commits: Vec<super::git_log::Commit>,
    pub commits_read: bool,
}

impl Session {
    /// Whether the session is an interactive shell. An ended shell has
    /// nothing worth reviewing, unlike an agent's finished run.
    pub fn is_shell(&self) -> bool {
        self.shell
    }
}

/// A shell with only options, none of them `-c` (see the core's rule).
fn interactive_shell(program: &str, args: &[&str]) -> bool {
    agents::interactive_shell(program, args, login_shell())
}

/// The login shell's name (`$SHELL`'s file name), read once.
pub fn login_shell() -> Option<&'static str> {
    static LOGIN: OnceLock<Option<String>> = OnceLock::new();
    LOGIN
        .get_or_init(|| {
            let shell = std::env::var("SHELL").ok()?;
            Some(Path::new(&shell).file_name()?.to_str()?.to_owned())
        })
        .as_deref()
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

/// Where each live shell is shown to be. A shell passes through other
/// folders while it starts or runs a script (zinit `cd`s into each plugin),
/// so a folder shows once the shell has stayed there for [`SETTLE`]. Shared
/// across refreshes.
#[derive(Default)]
pub struct Cwds {
    seen: HashMap<String, Seen>,
}

struct Seen {
    shown: PathBuf,
    next: PathBuf,
    since: SystemTime,
}

pub const SETTLE: Duration = Duration::from_millis(500);
/// A shell this young may still be starting up.
const YOUNG: Duration = Duration::from_secs(10);

impl Cwds {
    /// The folder to show for session `selector`, now in `cwd`.
    pub fn observe(
        &mut self,
        selector: &str,
        start: &Path,
        cwd: &Path,
        created: SystemTime,
        now: SystemTime,
    ) -> PathBuf {
        let seen = self.seen.entry(selector.to_owned()).or_insert_with(|| {
            let young = now.duration_since(created).map_or(true, |age| age < YOUNG);
            Seen {
                shown: if young { start } else { cwd }.to_owned(),
                next: cwd.to_owned(),
                since: now,
            }
        });
        if seen.next != cwd {
            seen.next = cwd.to_owned();
            seen.since = now;
        }
        let held = now.duration_since(seen.since).unwrap_or_default();
        if seen.next != seen.shown && held >= SETTLE {
            seen.shown = seen.next.clone();
        }
        seen.shown.clone()
    }

    pub fn retain(&mut self, keep: impl Fn(&str) -> bool) {
        self.seen.retain(|selector, _| keep(selector));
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
    pub commits: bool,
    pub lines: bool,
}

/// Show each live session's settled folder rather than where it is passing.
fn settle(spaces: &mut [Space], cwds: &std::sync::Mutex<Cwds>) {
    let mut cwds = cwds
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let now = SystemTime::now();
    let mut live = HashSet::new();
    for session in spaces.iter_mut().flat_map(|space| &mut space.sessions) {
        if session.state == State::Live {
            session.cwd = cwds.observe(
                &session.selector,
                &session.start,
                &session.cwd,
                session.created,
                now,
            );
            live.insert(session.selector.clone());
        }
    }
    cwds.retain(|selector| live.contains(selector));
}

pub fn gather(request: Query) -> Snapshot {
    let mut snapshot = Snapshot::default();
    match coordinator::request_within(&request.root, Request::List, Duration::from_secs(2))
        .and_then(limora_core::api::entries)
    {
        Ok(list) => snapshot.spaces = spaces(&request.root, &list),
        Err(error) => {
            // Saved spaces still show while the core is down.
            snapshot.spaces = spaces(&request.root, &[]);
            snapshot.core_error = Some(format!("{error:#}"));
        }
    }
    settle(&mut snapshot.spaces, &request.cwds);
    let open = snapshot
        .session(&request.focus)
        .map(|(space, _)| space.path.clone())
        .or_else(|| request.space.clone());
    snapshot.space_git = open.map(|path| {
        let git = space_git(&path);
        (path, git)
    });
    let focused = snapshot.session(&request.focus).map(|(_, s)| s.clone());
    snapshot.cwd = match &focused {
        Some(session) if session.state == State::Live => Some(session.cwd.clone()),
        Some(session) => request.reported.or(Some(session.cwd.clone())),
        None => request.reported.or(request.space),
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
        snapshot.git = git(&cwd, request.lines);
        snapshot.files = files(&cwd, &snapshot.git, &request.expanded);
        if request.commits && snapshot.git.repository {
            snapshot.commits = super::git_log::log(&cwd);
        }
        snapshot.commits_read = request.commits;
    }
    snapshot
}

/// The saved spaces in order, each with the sessions started inside it. A
/// running session started outside every space saves its git project (or
/// folder) as a new space, so nothing running is hidden; old ended
/// recordings never add spaces.
fn spaces(root: &Path, list: &[Recording]) -> Vec<Space> {
    let started: Vec<(PathBuf, Session)> = list
        .iter()
        .filter_map(|entry| {
            // Empty when unreported: such a session joins no space and adds none.
            let start = PathBuf::from(entry.last_process["cwd"].as_str().unwrap_or(""));
            // Saved spaces are canonical; a symlinked start must match them.
            let start = start.canonicalize().unwrap_or(start);
            Some((start, session(entry)?))
        })
        .collect();
    let saved = store::load(root);
    let paths = saved.paths();
    let mut tops: HashMap<&Path, PathBuf> = HashMap::new();
    for (start, session) in &started {
        if session.state != State::Ended
            && start.is_absolute()
            && store::owner(&paths, start).is_none()
            && !saved.dismissed(start, session.created)
        {
            tops.entry(start)
                .or_insert_with(|| toplevel(start).unwrap_or_else(|| start.clone()));
        }
    }
    let saved = if tops.is_empty() {
        saved
    } else {
        // Deepest first, so a nested project is not swallowed by an outer
        // folder adopted earlier; sorted, so the saved order is stable.
        let mut adopted: Vec<&PathBuf> = tops.values().collect();
        adopted.sort_by(|a, b| (b.components().count(), a).cmp(&(a.components().count(), b)));
        let adopt = |spaces: &mut store::Spaces| {
            for &top in &adopted {
                if store::owner(&spaces.paths(), top).is_none() {
                    spaces.insert(top.clone());
                }
            }
        };
        // Unsaved, the new spaces still show for this refresh.
        store::update(root, adopt).unwrap_or_else(|_| {
            let mut spaces = saved;
            adopt(&mut spaces);
            spaces
        })
    };
    let paths = saved.paths();
    let mut spaces: Vec<Space> = saved
        .spaces
        .iter()
        .map(|space| Space {
            name: space
                .name
                .clone()
                .unwrap_or_else(|| folder_name(&space.path)),
            icon: space.icon.clone(),
            path: space.path.clone(),
            sessions: Vec::new(),
        })
        .collect();
    for (start, session) in started {
        if let Some(owner) = store::owner(&paths, &start)
            && let Some(space) = spaces.iter_mut().find(|space| &space.path == owner)
        {
            space.sessions.push(session);
        }
    }
    for space in &mut spaces {
        space
            .sessions
            .sort_by(|a, b| a.created.cmp(&b.created).then(a.selector.cmp(&b.selector)));
    }
    spaces
}

fn session(entry: &Recording) -> Option<Session> {
    let selector = entry.name.clone()?;
    let process = &entry.last_process;
    let state = match entry.state() {
        RecordingState::Live => State::Live,
        RecordingState::Lost => State::Recovered,
        RecordingState::Ended | RecordingState::Broken => State::Ended,
        // Continued in another session, which stands in for it everywhere.
        RecordingState::Replaced => return None,
    };
    let start = PathBuf::from(process["cwd"].as_str().unwrap_or("/"));
    // A live local child's directory follows `cd`; the start directory does not.
    let pid = process["child_pid"]
        .as_u64()
        .filter(|_| state == State::Live)
        .and_then(|pid| u32::try_from(pid).ok());
    let cwd = pid.and_then(process_cwd).unwrap_or_else(|| start.clone());
    let foreground = pid.and_then(foreground);
    let program = process["command"][0]
        .as_str()
        .map(|command| {
            Path::new(command)
                .file_name()
                .map_or(command.to_owned(), |name| name.to_string_lossy().into())
        })
        .unwrap_or_else(|| "terminal".into());
    let args: Vec<&str> = process["command"]
        .as_array()
        .into_iter()
        .flatten()
        .skip(1)
        .filter_map(Value::as_str)
        .collect();
    let shell = interactive_shell(&program, &args);
    let mut status: Records = serde_json::from_value(process["status"].clone()).unwrap_or_default();
    // Nothing still works or waits in a session whose program is gone.
    if state != State::Live {
        status.program_ended();
    }
    let created = entry
        .directory
        .as_ref()
        .and_then(|directory| std::fs::metadata(directory).ok())
        .and_then(|metadata| metadata.created().ok())
        .unwrap_or(SystemTime::UNIX_EPOCH);
    Some(Session {
        selector,
        id: entry.session_id.clone().unwrap_or_default(),
        program,
        cwd,
        start,
        state,
        shell,
        pid,
        foreground,
        status,
        title: process["title"].as_str().unwrap_or_default().to_owned(),
        created,
    })
}

/// The program in front on `pid`'s terminal: its foreground process group's
/// leader, by name.
pub fn foreground(pid: u32) -> Option<String> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let group = foreground_group(&stat)?;
    let cmdline = std::fs::read(format!("/proc/{group}/cmdline")).ok()?;
    agents::program_name(&cmdline)
}

/// `tpgid` from `/proc/PID/stat`, the sixth field after the bracketed name
/// (which may itself hold spaces and brackets).
fn foreground_group(stat: &str) -> Option<u32> {
    let group: i64 = agents::stat_field(stat, 5)?.parse().ok()?;
    u32::try_from(group).ok().filter(|group| *group > 0)
}

/// A folder's own name, the default name of a space.
pub fn folder_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into(),
    )
}

/// A local process's current directory, from /proc.
pub fn process_cwd(pid: u32) -> Option<PathBuf> {
    std::fs::read_link(format!("/proc/{pid}/cwd")).ok()
}

/// The repository whose work tree holds `cwd`; none for a bare one.
fn repository(cwd: &Path) -> Option<Repository> {
    let repo = Repository::discover(cwd).ok()?;
    repo.workdir()?;
    Some(repo)
}

/// The work tree's top folder, without libgit2's trailing slash.
fn workdir(repo: &Repository) -> Option<PathBuf> {
    Some(repo.workdir()?.components().collect())
}

fn toplevel(cwd: &Path) -> Option<PathBuf> {
    workdir(&repository(cwd)?)
}

fn git(cwd: &Path, lines: bool) -> Git {
    let Some(repo) = repository(cwd) else {
        return Git::default();
    };
    let Some(top) = workdir(&repo) else {
        return Git::default();
    };
    let mut git = Git {
        repository: true,
        ..Git::default()
    };
    // Like `git status --ignored=matching --untracked-files=normal`: an
    // untracked or ignored folder is one entry, not its contents.
    let mut options = StatusOptions::new();
    options
        .include_untracked(true)
        .recurse_untracked_dirs(false)
        .include_ignored(true)
        .recurse_ignored_dirs(false)
        .renames_head_to_index(true);
    let Ok(statuses) = repo.statuses(Some(&mut options)) else {
        return git;
    };
    let mut state = DefaultHasher::new();
    for entry in statuses.iter() {
        let path = top.join(String::from_utf8_lossy(entry.path_bytes()).trim_end_matches('/'));
        if lines && !entry.status().is_ignored() {
            (entry.path_bytes(), entry.status().bits()).hash(&mut state);
            stamp(&path).hash(&mut state);
        }
        git.count(entry.status());
        let (staged, unstaged) = split_badges(entry.status());
        if let Some(badge) = staged {
            git.staged_badges.insert(path.clone(), badge);
        }
        if let Some(badge) = unstaged {
            git.unstaged_badges.insert(path.clone(), badge);
        }
        match status_badge(entry.status()) {
            Some(badge) => {
                git.changed += 1;
                git.badges.insert(path, badge);
            }
            None => git.ignored.push(path),
        }
    }
    if lines {
        let head = repo.head().ok().and_then(|head| head.peel_to_tree().ok());
        head.as_ref().map(|tree| tree.id()).hash(&mut state);
        stamp(&repo.path().join("index")).hash(&mut state);
        let state = state.finish();
        let cached = LINE_TOTALS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&top)
            .filter(|(seen, _)| *seen == state)
            .map(|(_, totals)| *totals);
        let totals = cached.unwrap_or_else(|| {
            let mut untracked = DiffOptions::new();
            untracked
                .include_untracked(true)
                .recurse_untracked_dirs(false)
                .show_untracked_content(true);
            let totals = (
                line_counts(repo.diff_tree_to_index(head.as_ref(), None, None)),
                line_counts(repo.diff_index_to_workdir(None, Some(&mut untracked))),
            );
            LINE_TOTALS
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(top.clone(), (state, totals));
            totals
        });
        (git.staged_lines, git.unstaged_lines) = totals;
    }
    git
}

fn stamp(path: &Path) -> Option<(u64, SystemTime)> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    Some((meta.len(), meta.modified().ok()?))
}

fn line_counts(diff: Result<git2::Diff<'_>, git2::Error>) -> (usize, usize) {
    diff.ok()
        .and_then(|diff| diff.stats().ok())
        .map(|stats| (stats.insertions(), stats.deletions()))
        .unwrap_or_default()
}

fn sorted(badges: &HashMap<PathBuf, Badge>) -> Vec<(PathBuf, Badge)> {
    let mut changes: Vec<_> = badges
        .iter()
        .map(|(path, badge)| (path.clone(), *badge))
        .collect();
    changes.sort_by(|a, b| a.0.cmp(&b.0));
    changes
}

fn split_badges(status: Status) -> (Option<Badge>, Option<Badge>) {
    if status.is_ignored() {
        return (None, None);
    }
    if status.is_conflicted() {
        return (None, Some(Badge::Conflicted));
    }
    let staged = if status.is_index_new() {
        Some(Badge::Added)
    } else if status.is_index_deleted() {
        Some(Badge::Deleted)
    } else if status
        .intersects(Status::INDEX_MODIFIED | Status::INDEX_RENAMED | Status::INDEX_TYPECHANGE)
    {
        Some(Badge::Modified)
    } else {
        None
    };
    let unstaged = if status.is_wt_new() {
        Some(Badge::Untracked)
    } else if status.is_wt_deleted() {
        Some(Badge::Deleted)
    } else if status.intersects(Status::WT_MODIFIED | Status::WT_RENAMED | Status::WT_TYPECHANGE) {
        Some(Badge::Modified)
    } else {
        None
    };
    (staged, unstaged)
}

/// A changed file's badge, or `None` when git ignores it.
fn status_badge(status: Status) -> Option<Badge> {
    Some(if status.is_ignored() {
        return None;
    } else if status.is_conflicted() {
        Badge::Conflicted
    } else if status.intersects(Status::INDEX_NEW | Status::INDEX_RENAMED) {
        Badge::Added
    } else if status.is_wt_new() {
        Badge::Untracked
    } else if status.intersects(Status::INDEX_DELETED | Status::WT_DELETED) {
        Badge::Deleted
    } else {
        Badge::Modified
    })
}

/// The current branch, the short commit on a detached HEAD, or the branch
/// the first commit will start.
fn branch(repo: &Repository) -> Option<String> {
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    match repo.head() {
        Ok(head) if head.is_branch() => Some(text(head.shorthand_bytes())),
        Ok(head) => {
            let commit = head.peel_to_commit().ok()?;
            Some(text(&commit.as_object().short_id().ok()?))
        }
        Err(_) => {
            let head = repo.find_reference("HEAD").ok()?;
            let target = head.symbolic_target_bytes()?;
            Some(text(target.strip_prefix(b"refs/heads/")?))
        }
    }
}

/// The branch and the changes since the last commit inside `path`, which
/// may be a folder within a larger repository.
fn space_git(path: &Path) -> Option<SpaceGit> {
    let mut repo = repository(path)?;
    let mut stashes = 0;
    let _ = repo.stash_foreach(|_, _, _| {
        stashes += 1;
        true
    });
    let (ahead, behind) = ahead_behind(&repo).unwrap_or((0, 0));
    let top = workdir(&repo)?;
    let mut options = DiffOptions::new();
    if let Ok(inside) = path.strip_prefix(&top)
        && !inside.as_os_str().is_empty()
    {
        options.pathspec(inside);
    }
    // Without a commit everything counts as added.
    let head = repo.head().ok().and_then(|head| head.peel_to_tree().ok());
    let mut git = SpaceGit {
        branch: branch(&repo),
        stashes,
        ahead,
        behind,
        ..SpaceGit::default()
    };
    let Ok(diff) = repo.diff_tree_to_workdir_with_index(head.as_ref(), Some(&mut options)) else {
        return Some(git);
    };
    if let Ok(stats) = diff.stats() {
        (git.files, git.added, git.removed) =
            (stats.files_changed(), stats.insertions(), stats.deletions());
    }
    Some(git)
}

fn ahead_behind(repo: &Repository) -> Option<(usize, usize)> {
    let head = repo.head().ok().filter(git2::Reference::is_branch)?;
    let local = repo
        .find_branch(head.shorthand().ok()?, git2::BranchType::Local)
        .ok()?;
    let upstream = local.upstream().ok()?.get().target()?;
    repo.graph_ahead_behind(head.target()?, upstream).ok()
}

impl Git {
    fn count(&mut self, status: Status) {
        if status.is_ignored() {
            return;
        }
        if status.is_conflicted() {
            self.conflicted += 1;
            return;
        }
        let staged = Status::INDEX_NEW
            | Status::INDEX_MODIFIED
            | Status::INDEX_DELETED
            | Status::INDEX_RENAMED
            | Status::INDEX_TYPECHANGE;
        let modified =
            Status::WT_MODIFIED | Status::WT_DELETED | Status::WT_RENAMED | Status::WT_TYPECHANGE;
        self.staged += usize::from(status.intersects(staged));
        self.modified += usize::from(status.intersects(modified));
        self.untracked += usize::from(status.is_wt_new());
    }

    /// The changed files and their badges, in path order.
    pub fn staged_changes(&self) -> Vec<(PathBuf, Badge)> {
        sorted(&self.staged_badges)
    }

    pub fn unstaged_changes(&self) -> Vec<(PathBuf, Badge)> {
        sorted(&self.unstaged_badges)
    }

    fn badge(&self, path: &Path, directory: bool) -> Option<Badge> {
        if let Some(badge) = self.badges.get(path) {
            return Some(*badge);
        }
        if !directory {
            return None;
        }
        let mut inside = self
            .badges
            .iter()
            .filter(|(changed, _)| changed.starts_with(path));
        let first = inside.next()?.1;
        Some(if inside.all(|(_, badge)| badge == first) {
            *first
        } else {
            Badge::Modified
        })
    }

    fn ignored(&self, path: &Path) -> bool {
        self.ignored.iter().any(|ignored| path.starts_with(ignored))
    }
}

/// Directories first, then files, each alphabetically; expanded folders inline.
fn files(cwd: &Path, git: &Git, expanded: &HashSet<PathBuf>) -> Vec<Entry> {
    const LIMIT: usize = 2000;
    let mut entries = Vec::new();
    let mut stack = vec![(cwd.to_path_buf(), 0usize)];
    while let Some((directory, depth)) = stack.pop() {
        let mut children: Vec<(String, PathBuf, bool)> = std::fs::read_dir(&directory)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| entry.file_name() != ".git")
            .map(|entry| {
                let dir = entry.file_type().is_ok_and(|kind| kind.is_dir());
                (
                    entry.file_name().to_string_lossy().into_owned(),
                    entry.path(),
                    dir,
                )
            })
            .collect();
        children.sort_by(|a, b| {
            b.2.cmp(&a.2)
                .then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase()))
        });
        // Insert after the parent so the stack walk keeps tree order.
        let at = entries
            .iter()
            .position(|entry: &Entry| entry.path == directory)
            .map_or(0, |index| index + 1);
        let block: Vec<Entry> = children
            .into_iter()
            .map(|(name, path, directory)| Entry {
                expanded: directory && expanded.contains(&path),
                // Outside a repository, dotfiles stand in for ignored entries.
                ignored: git.ignored(&path) || !git.repository && name.starts_with('.'),
                badge: git.badge(&path, directory),
                name,
                path,
                depth,
                directory,
            })
            .collect();
        for entry in block.iter().filter(|entry| entry.expanded) {
            stack.push((entry.path.clone(), depth + 1));
        }
        entries.splice(at..at, block);
        if entries.len() > LIMIT {
            entries.truncate(LIMIT);
            break;
        }
    }
    entries
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_folder_shows_once_the_shell_stays_in_it() {
        let at = |ms: u64| SystemTime::UNIX_EPOCH + Duration::from_millis(1_000_000 + ms);
        let (start, plugin, src) = (Path::new("/a"), Path::new("/zinit/p"), Path::new("/src"));
        let mut cwds = Cwds::default();
        // A new shell passing through a plugin folder keeps its start folder.
        assert_eq!(cwds.observe("s", start, plugin, at(0), at(100)), start);
        assert_eq!(cwds.observe("s", start, start, at(0), at(300)), start);
        assert_eq!(cwds.observe("s", start, start, at(0), at(3_000)), start);
        // A cd shows once it has held.
        assert_eq!(cwds.observe("s", start, src, at(0), at(4_000)), start);
        assert_eq!(cwds.observe("s", start, src, at(0), at(4_600)), src);
        // A shell first seen long after it started shows where it is.
        assert_eq!(cwds.observe("old", start, src, at(0), at(60_000)), src);
        cwds.retain(|selector| selector == "old");
        assert_eq!(cwds.observe("s", start, plugin, at(0), at(5_000)), start);
    }

    /// A repository on `head` in a fresh folder, with `files` committed
    /// when there are any.
    fn repo_with(
        head: &str,
        files: &[(&str, &str)],
    ) -> anyhow::Result<(tempfile::TempDir, PathBuf)> {
        let dir = tempfile::tempdir()?;
        let top = dir.path().canonicalize()?;
        let mut init = git2::RepositoryInitOptions::new();
        init.initial_head(head);
        let repo = git2::Repository::init_opts(&top, &init)?;
        if files.is_empty() {
            return Ok((dir, top));
        }
        let mut index = repo.index()?;
        for (path, text) in files {
            write(&top.join(path), text)?;
            index.add_path(Path::new(path))?;
        }
        index.write()?;
        let tree = repo.find_tree(index.write_tree()?)?;
        let me = git2::Signature::now("test", "test@example.com")?;
        repo.commit(Some("HEAD"), &me, &me, "first", &tree, &[])?;
        Ok((dir, top))
    }

    fn write(path: &Path, text: &str) -> anyhow::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, text)?;
        Ok(())
    }

    #[test]
    fn foreground_group_reads_past_a_name_with_brackets() {
        let stat = "1234 (my (odd) prog) S 1 1234 1234 34816 5678 4194560 0 0";
        assert_eq!(foreground_group(stat), Some(5678));
        assert_eq!(foreground_group("1 (init) S 0 1 1 0 -1 4194560"), None);
    }

    #[test]
    fn status_marks_changes_untracked_and_ignored_paths() -> anyhow::Result<()> {
        let (_dir, top) = repo_with(
            "main",
            &[
                (".gitignore", "target/\n"),
                ("src/a.rs", "a\n"),
                ("b.rs", "b\n"),
            ],
        )?;
        write(&top.join("src/a.rs"), "changed\n")?;
        write(&top.join("new.txt"), "new\n")?;
        write(&top.join("target/debug/out"), "built\n")?;
        write(&top.join("c.rs"), "c\n")?;
        let repo = git2::Repository::open(&top)?;
        let mut index = repo.index()?;
        index.add_path(Path::new("c.rs"))?;
        index.write()?;

        let git = git(&top.join("src"), false);
        assert!(git.repository);
        assert_eq!(git.changed, 3);
        assert_eq!(
            git.badge(&top.join("src/a.rs"), false),
            Some(Badge::Modified)
        );
        assert_eq!(git.badge(&top.join("src"), true), Some(Badge::Modified));
        assert_eq!(
            git.badge(&top.join("new.txt"), false),
            Some(Badge::Untracked)
        );
        assert_eq!(git.badge(&top.join("c.rs"), false), Some(Badge::Added));
        assert_eq!(git.badge(&top.join("b.rs"), false), None);
        assert!(git.ignored(&top.join("target/debug")));
        assert!(!git.ignored(&top.join("src")));
        assert_eq!(toplevel(&top.join("src")), Some(top));
        Ok(())
    }

    #[test]
    fn space_counts_tracked_edits_apart_from_new_files() -> anyhow::Result<()> {
        let (_dir, top) = repo_with("main", &[("a.txt", "1\n2\n3\n")])?;
        write(&top.join("a.txt"), "1\nX\n3\n")?;
        write(&top.join("new.txt"), "a\nb\n")?;
        write(&top.join("sub/s.txt"), "x\ny\nz\n")?;

        let whole = space_git(&top).expect("a repository");
        assert_eq!(whole.branch.as_deref(), Some("main"));
        assert_eq!((whole.added, whole.removed), (1, 1));
        assert_eq!(whole.files, 1);
        // A space inside the repository counts only its own folder.
        let sub = space_git(&top.join("sub")).expect("a repository");
        assert_eq!((sub.added, sub.removed), (0, 0));
        assert_eq!(sub.files, 0);
        Ok(())
    }

    #[test]
    fn space_without_commits_names_its_branch_and_counts_new_files() -> anyhow::Result<()> {
        let (_dir, top) = repo_with("trunk", &[])?;
        write(&top.join("notes.md"), "one\ntwo\n")?;
        let git = space_git(&top).expect("a repository");
        assert_eq!(git.branch.as_deref(), Some("trunk"));
        assert_eq!((git.added, git.removed), (0, 0));
        assert_eq!(git.files, 0);
        Ok(())
    }

    #[test]
    fn the_status_bar_counts_are_read() -> anyhow::Result<()> {
        let (_dir, top) = repo_with("main", &[("a.txt", "1\n"), ("b.txt", "2\n")])?;
        let mut repo = git2::Repository::open(&top)?;
        let me = git2::Signature::now("test", "test@example.com")?;
        for text in ["x\n", "y\n"] {
            write(&top.join("a.txt"), text)?;
            repo.stash_save(&me, "wip", None)?;
        }
        let mut index = repo.index()?;
        let entry = index.get_path(Path::new("b.txt"), 0).expect("b.txt");
        index.remove(Path::new("b.txt"), 0)?;
        for stage in 1..=3u16 {
            let staged = git2::IndexEntry {
                flags: (entry.flags & !0x3000) | (stage << 12),
                path: entry.path.clone(),
                ..entry
            };
            index.add(&staged)?;
        }
        index.write()?;
        drop(index);
        let head = repo.head()?.peel_to_commit()?;
        repo.branch("base", &head, false)?;
        repo.find_branch("main", git2::BranchType::Local)?
            .set_upstream(Some("base"))?;
        let tree = head.tree()?;
        repo.commit(Some("HEAD"), &me, &me, "two", &tree, &[&head])?;
        write(&top.join("new.txt"), "n\n")?;
        write(&top.join("c.txt"), "c\n")?;
        let mut index = repo.index()?;
        index.add_path(Path::new("c.txt"))?;
        index.write()?;
        write(&top.join("c.txt"), "c2\n")?;

        let space = space_git(&top).expect("a repository");
        assert_eq!((space.stashes, space.ahead, space.behind), (2, 1, 0));
        let status = git(&top, false);
        assert_eq!(
            (
                status.conflicted,
                status.staged,
                status.modified,
                status.untracked
            ),
            (1, 1, 1, 1)
        );
        Ok(())
    }

    #[test]
    fn changes_split_into_staged_and_unstaged_with_their_lines() -> anyhow::Result<()> {
        let (_dir, top) = repo_with("main", &[("a.txt", "1\n2\n"), ("b.txt", "b\n")])?;
        let repo = git2::Repository::open(&top)?;
        write(&top.join("a.txt"), "1\nchanged\nmore\n")?;
        write(&top.join("c.txt"), "c\n")?;
        let mut index = repo.index()?;
        index.add_path(Path::new("a.txt"))?;
        index.add_path(Path::new("c.txt"))?;
        index.write()?;
        write(&top.join("a.txt"), "1\nchanged\n")?;
        std::fs::remove_file(top.join("b.txt"))?;
        write(&top.join("new.txt"), "n\n")?;

        let status = git(&top, true);
        let names = |changes: Vec<(PathBuf, Badge)>| -> Vec<(String, Badge)> {
            changes
                .into_iter()
                .map(|(path, badge)| (path.file_name().unwrap().to_string_lossy().into(), badge))
                .collect()
        };
        assert_eq!(
            names(status.staged_changes()),
            [
                ("a.txt".into(), Badge::Modified),
                ("c.txt".into(), Badge::Added)
            ]
        );
        assert_eq!(
            names(status.unstaged_changes()),
            [
                ("a.txt".into(), Badge::Modified),
                ("b.txt".into(), Badge::Deleted),
                ("new.txt".into(), Badge::Untracked)
            ]
        );
        assert_eq!(status.staged_lines, (3, 1));
        assert_eq!(status.unstaged_lines, (1, 2));
        assert_eq!(git(&top, false).staged_lines, (0, 0));
        write(&top.join("new.txt"), "n\nm\n")?;
        assert_eq!(git(&top, true).unstaged_lines, (2, 2));
        Ok(())
    }

    #[test]
    fn folders_outside_git_have_no_git_state() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        assert!(space_git(dir.path()).is_none());
        assert!(!git(dir.path(), false).repository);
        Ok(())
    }

    fn typed(list: &Value) -> Vec<Recording> {
        serde_json::from_value(list.clone()).unwrap()
    }

    #[test]
    fn sessions_join_saved_spaces_and_unknown_folders_become_spaces() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let project = root.path().join("project");
        let other = root.path().join("other");
        let empty = root.path().join("empty");
        for folder in [&project, &other, &empty] {
            std::fs::create_dir(folder)?;
        }
        let (project, other, empty) = (
            project.canonicalize()?,
            other.canonicalize()?,
            empty.canonicalize()?,
        );
        store::add(root.path(), &empty)?;
        store::add(root.path(), &project)?;
        let entry = |name: &str, cwd: &Path| {
            json!({ "name": name, "connected": true, "last_process":
                { "phase": "running", "cwd": cwd, "command": ["/usr/bin/zsh"] } })
        };
        let mut old = entry("c", &root.path().join("gone"));
        old["last_process"]["phase"] = json!("exited");
        let list = typed(&json!([
            entry("a", &project.join("src")),
            entry("b", &other),
            old
        ]));
        let found = spaces(root.path(), &list);
        let summary: Vec<_> = found
            .iter()
            .map(|space| (space.path.clone(), space.sessions.len()))
            .collect();
        // Saved order first, empty spaces kept, the stray running folder
        // appended; the old ended recording adds nothing.
        assert_eq!(
            summary,
            [(empty, 0), (project.clone(), 1), (other.clone(), 1)]
        );
        assert_eq!(store::load(root.path()).paths().last(), Some(&other));
        // A removed space stays removed while its old session still runs.
        store::remove(root.path(), &other)?;
        let found = spaces(root.path(), &list);
        assert!(found.iter().all(|space| space.path != other));
        // A custom name replaces the folder's.
        store::edit(root.path(), &project, Some("api".into()), None)?;
        let found = spaces(root.path(), &list);
        assert_eq!(found[1].name, "api");
        Ok(())
    }

    #[test]
    fn only_shells_without_a_command_count_as_interactive() {
        assert!(interactive_shell("zsh", &[]));
        assert!(interactive_shell("bash", &["-l", "--norc"]));
        assert!(!interactive_shell("sh", &["-c", "agent run"]));
        assert!(!interactive_shell("bash", &["-lc", "agent"]));
        assert!(!interactive_shell("bash", &["script.sh"]));
        assert!(!interactive_shell("claude", &[]));
    }

    #[test]
    fn sessions_distinguish_live_ended_and_recovered() {
        let entry = |connected: bool, phase: &str| {
            json!({ "name": "s", "connected": connected,
                "last_process": { "phase": phase, "cwd": "/tmp", "command": ["/usr/bin/zsh"] } })
        };
        let session = |value: Value| session(&serde_json::from_value(value).unwrap());
        assert_eq!(session(entry(true, "running")).unwrap().state, State::Live);
        assert_eq!(
            session(entry(false, "running")).unwrap().state,
            State::Recovered
        );
        assert_eq!(session(entry(true, "exited")).unwrap().state, State::Ended);
        assert_eq!(session(entry(false, "failed")).unwrap().state, State::Ended);
        assert_eq!(session(entry(true, "running")).unwrap().program, "zsh");
    }

    #[test]
    fn only_a_live_session_keeps_working_statuses() {
        let entry = |connected: bool| {
            json!({ "name": "s", "connected": connected, "last_process": {
                "phase": "running", "cwd": "/tmp", "command": ["/usr/bin/zsh"],
                "status": { "": { "state": "working", "at": 1 },
                            "review": { "state": "done", "at": 2 } } } })
        };
        let ids = |connected| -> Vec<String> {
            let session = session(&serde_json::from_value(entry(connected)).unwrap()).unwrap();
            session.status.iter().map(|(id, _)| id.to_owned()).collect()
        };
        assert_eq!(ids(true), ["", "review"]);
        // After a reboot nothing can still be working; the result stays.
        assert_eq!(ids(false), ["review"]);
    }

    #[test]
    fn file_tree_lists_folders_first_and_nests_expanded_ones() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        std::fs::create_dir(root.path().join("src"))?;
        std::fs::write(root.path().join("src/lib.rs"), "")?;
        std::fs::write(root.path().join("README.md"), "")?;
        std::fs::write(root.path().join(".env"), "")?;
        let expanded = HashSet::from([root.path().join("src")]);
        let names: Vec<_> = files(root.path(), &Git::default(), &expanded)
            .into_iter()
            .map(|entry| (entry.name, entry.depth, entry.ignored))
            .collect();
        assert_eq!(
            names,
            [
                ("src".into(), 0, false),
                ("lib.rs".into(), 1, false),
                (".env".into(), 0, true),
                ("README.md".into(), 0, false),
            ]
        );
        Ok(())
    }
}
