//! What the workspace chrome shows: spaces built from the coordinator's sessions,
//! and git and file state for the focused directory. Gathered off the UI thread.
use crate::core::coordinator::{self, wire::Request};
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, SystemTime},
};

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
    /// Session id, which `gui ROOT SESSION_ID` may name instead of the selector.
    pub id: String,
    pub program: String,
    pub cwd: PathBuf,
    pub state: State,
    created: SystemTime,
}

#[derive(Clone, Debug)]
pub struct Space {
    pub name: String,
    pub path: PathBuf,
    pub sessions: Vec<Session>,
}

impl Session {
    /// Time since the session was created.
    pub fn age(&self) -> Duration {
        self.created.elapsed().unwrap_or_default()
    }
}

impl Space {
    pub fn count(&self, state: State) -> usize {
        self.sessions.iter().filter(|s| s.state == state).count()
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
    repository: bool,
    pub branch: Option<String>,
    pub changed: usize,
    badges: HashMap<PathBuf, Badge>,
    ignored: Vec<PathBuf>,
}

#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub spaces: Vec<Space>,
    pub core_error: Option<String>,
    /// The focused session's current directory.
    pub cwd: Option<PathBuf>,
    pub git: Git,
    pub files: Vec<Entry>,
}

impl Snapshot {
    pub fn session(&self, selector: &str) -> Option<(&Space, &Session)> {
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
    pub expanded: HashSet<PathBuf>,
}

pub fn gather(request: Query) -> Snapshot {
    let mut snapshot = Snapshot::default();
    match coordinator::request_within(&request.root, Request::List, Duration::from_secs(2)) {
        Ok(value) => snapshot.spaces = spaces(&value),
        Err(error) => snapshot.core_error = Some(format!("{error:#}")),
    }
    let focused = snapshot.session(&request.focus).map(|(_, s)| s.clone());
    snapshot.cwd = match &focused {
        Some(session) if session.state == State::Live => Some(session.cwd.clone()),
        _ => request.reported.or(focused.map(|s| s.cwd)),
    };
    if let Some(cwd) = snapshot.cwd.clone().filter(|cwd| cwd.is_dir()) {
        snapshot.git = git(&cwd);
        snapshot.files = files(&cwd, &snapshot.git, &request.expanded);
    }
    snapshot
}

fn spaces(list: &Value) -> Vec<Space> {
    let mut tops: HashMap<PathBuf, PathBuf> = HashMap::new();
    let mut grouped: BTreeMap<PathBuf, Vec<Session>> = BTreeMap::new();
    for entry in list.as_array().into_iter().flatten() {
        let Some(session) = session(entry) else {
            continue;
        };
        let start = PathBuf::from(entry["last_process"]["cwd"].as_str().unwrap_or("/"));
        let top = tops
            .entry(start.clone())
            .or_insert_with(|| toplevel(&start).unwrap_or(start))
            .clone();
        grouped.entry(top).or_default().push(session);
    }
    let mut spaces: Vec<Space> = grouped
        .into_iter()
        .map(|(path, mut sessions)| {
            sessions.sort_by(|a, b| a.created.cmp(&b.created).then(a.selector.cmp(&b.selector)));
            Space {
                name: path.file_name().map_or_else(
                    || path.display().to_string(),
                    |name| name.to_string_lossy().into(),
                ),
                path,
                sessions,
            }
        })
        .collect();
    spaces.sort_by_key(|space| space.name.to_lowercase());
    spaces
}

fn session(entry: &Value) -> Option<Session> {
    let selector = entry["name"].as_str()?.to_owned();
    let process = &entry["last_process"];
    let phase = process["phase"].as_str().unwrap_or("");
    let running = matches!(phase, "starting" | "running");
    let state = match (entry["connected"].as_bool().unwrap_or(false), running) {
        (true, true) => State::Live,
        (_, false) => State::Ended,
        (false, true) => State::Recovered,
    };
    let start = PathBuf::from(process["cwd"].as_str().unwrap_or("/"));
    // A live local child's directory follows `cd`; the start directory does not.
    let cwd = process["child_pid"]
        .as_u64()
        .filter(|_| state == State::Live)
        .and_then(|pid| std::fs::read_link(format!("/proc/{pid}/cwd")).ok())
        .unwrap_or(start);
    let program = process["command"][0]
        .as_str()
        .map(|command| {
            Path::new(command)
                .file_name()
                .map_or(command.to_owned(), |name| name.to_string_lossy().into())
        })
        .unwrap_or_else(|| "terminal".into());
    let created = entry["directory"]
        .as_str()
        .and_then(|directory| std::fs::metadata(directory).ok())
        .and_then(|metadata| metadata.created().ok())
        .unwrap_or(SystemTime::UNIX_EPOCH);
    Some(Session {
        selector,
        id: entry["session_id"].as_str().unwrap_or_default().to_owned(),
        program,
        cwd,
        state,
        created,
    })
}

fn run_git(cwd: &Path, args: &[&str]) -> Option<Vec<u8>> {
    let output = Command::new("git")
        .arg("-C")
        .arg(cwd)
        .args(args)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .output()
        .ok()?;
    output.status.success().then_some(output.stdout)
}

fn toplevel(cwd: &Path) -> Option<PathBuf> {
    let out = run_git(cwd, &["rev-parse", "--show-toplevel"])?;
    Some(PathBuf::from(String::from_utf8(out).ok()?.trim_end()))
}

fn git(cwd: &Path) -> Git {
    let Some(top) = toplevel(cwd) else {
        return Git::default();
    };
    let branch = run_git(cwd, &["branch", "--show-current"])
        .and_then(|out| String::from_utf8(out).ok())
        .map(|branch| branch.trim().to_owned())
        .filter(|branch| !branch.is_empty())
        .or_else(|| {
            run_git(cwd, &["rev-parse", "--short", "HEAD"])
                .and_then(|out| String::from_utf8(out).ok())
                .map(|sha| sha.trim().to_owned())
        });
    let status = run_git(
        cwd,
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--ignored=matching",
            "--untracked-files=normal",
        ],
    )
    .unwrap_or_default();
    let mut git = parse_status(&top, &status);
    git.repository = true;
    git.branch = branch;
    git
}

/// Parses `git status --porcelain=v1 -z` output with paths relative to `top`.
fn parse_status(top: &Path, output: &[u8]) -> Git {
    let mut git = Git::default();
    let mut fields = output
        .split(|&byte| byte == 0)
        .filter(|field| field.len() > 3);
    while let Some(field) = fields.next() {
        let (code, path) = field.split_at(3);
        let path = top.join(String::from_utf8_lossy(path).trim_end_matches('/'));
        let badge = match &code[..2] {
            b"!!" => {
                git.ignored.push(path);
                continue;
            }
            b"??" => Badge::Untracked,
            [b'U', _] | [_, b'U'] | b"AA" | b"DD" => Badge::Conflicted,
            [b'R' | b'C', _] => {
                fields.next(); // the original path
                Badge::Added
            }
            [b'A', _] => Badge::Added,
            [b'D', _] | [_, b'D'] => Badge::Deleted,
            _ => Badge::Modified,
        };
        git.changed += 1;
        git.badges.insert(path, badge);
    }
    git
}

impl Git {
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
    fn porcelain_status_marks_changes_untracked_and_ignored_paths() {
        let top = Path::new("/r");
        let output = b" M src/a.rs\0?? new.txt\0!! target/\0R  b.rs\0old.rs\0";
        let git = parse_status(top, output);
        assert_eq!(git.changed, 3);
        assert_eq!(
            git.badge(Path::new("/r/src/a.rs"), false),
            Some(Badge::Modified)
        );
        assert_eq!(git.badge(Path::new("/r/src"), true), Some(Badge::Modified));
        assert_eq!(
            git.badge(Path::new("/r/new.txt"), false),
            Some(Badge::Untracked)
        );
        assert_eq!(git.badge(Path::new("/r/b.rs"), false), Some(Badge::Added));
        assert!(git.ignored(Path::new("/r/target/debug")));
        assert!(!git.ignored(Path::new("/r/src")));
    }

    #[test]
    fn sessions_distinguish_live_ended_and_recovered() {
        let entry = |connected: bool, phase: &str| {
            json!({ "name": "s", "connected": connected,
                "last_process": { "phase": phase, "cwd": "/tmp", "command": ["/usr/bin/zsh"] } })
        };
        assert_eq!(session(&entry(true, "running")).unwrap().state, State::Live);
        assert_eq!(
            session(&entry(false, "running")).unwrap().state,
            State::Recovered
        );
        assert_eq!(session(&entry(true, "exited")).unwrap().state, State::Ended);
        assert_eq!(
            session(&entry(false, "failed")).unwrap().state,
            State::Ended
        );
        assert_eq!(session(&entry(true, "running")).unwrap().program, "zsh");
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
