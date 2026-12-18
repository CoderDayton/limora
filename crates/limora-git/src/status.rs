use crate::{
    delta::{self, Delta, Reader, Status as Kind, Untracked},
    repo::{repository, workdir},
};
use gix::bstr::BString;
use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    hash::{DefaultHasher, Hash, Hasher},
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex, PoisonError},
    time::SystemTime,
};

type LineTotals = ((usize, usize), (usize, usize));

const FOLDER_ENTRIES: usize = 256;

#[cfg(test)]
pub(crate) type View = (
    (bool, usize, usize, usize, usize, usize),
    LineTotals,
    Vec<(PathBuf, Badge)>,
    Vec<(PathBuf, Badge)>,
    Vec<(PathBuf, Badge)>,
    Vec<PathBuf>,
);

static LINE_TOTALS: LazyLock<Mutex<HashMap<PathBuf, (u64, LineTotals)>>> =
    LazyLock::new(Default::default);

/// Forget the cached line totals, so the next status counts them again.
pub fn clear_cache() {
    LINE_TOTALS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clear();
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

#[derive(Clone, Debug, Default, PartialEq, Eq)]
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
    stamp: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Flags(u32);

impl Flags {
    const STAGED_ADDED: u32 = 1;
    const STAGED_CHANGED: u32 = 1 << 1;
    const STAGED_REMOVED: u32 = 1 << 2;
    const STAGED_MOVED: u32 = 1 << 3;
    const STAGED_RETYPED: u32 = 1 << 4;
    const LOCAL_ADDED: u32 = 1 << 5;
    const LOCAL_CHANGED: u32 = 1 << 6;
    const LOCAL_REMOVED: u32 = 1 << 7;
    const LOCAL_RETYPED: u32 = 1 << 8;
    const LOCAL_MOVED: u32 = 1 << 9;
    const IGNORED: u32 = 1 << 10;
    const CONFLICTED: u32 = 1 << 11;

    fn any(self, bits: u32) -> bool {
        self.0 & bits != 0
    }

    fn staged(delta: &Delta) -> u32 {
        match delta.status {
            Kind::Added => Flags::STAGED_ADDED,
            Kind::Deleted => Flags::STAGED_REMOVED,
            Kind::Modified => Flags::STAGED_CHANGED,
            Kind::Renamed if delta.old.id != delta.new.id => {
                Flags::STAGED_MOVED | Flags::STAGED_CHANGED
            }
            Kind::Renamed => Flags::STAGED_MOVED,
            Kind::Typechange => Flags::STAGED_RETYPED,
            Kind::Conflicted => Flags::CONFLICTED,
            Kind::Ignored | Kind::Untracked => 0,
        }
    }

    fn unstaged(delta: &Delta) -> u32 {
        match delta.status {
            Kind::Added | Kind::Untracked => Flags::LOCAL_ADDED,
            Kind::Deleted => Flags::LOCAL_REMOVED,
            Kind::Modified => Flags::LOCAL_CHANGED,
            Kind::Renamed => Flags::LOCAL_MOVED,
            Kind::Typechange => Flags::LOCAL_RETYPED,
            Kind::Ignored => Flags::IGNORED,
            Kind::Conflicted => Flags::CONFLICTED,
        }
    }
}

fn entries(repo: &gix::Repository) -> Result<Vec<(BString, Flags)>, String> {
    let head = delta::head(repo)?;
    let index = repo.index_or_empty().map_err(delta::text)?;
    let mut staged = delta::join(&head, &index, true);
    let renames = delta::track(delta::rewrites(repo, true));
    delta::pair(&mut staged, &delta::index_renames(repo, &index, renames));
    let unstaged = delta::worktree(repo, &index, Untracked::Collapsed, true, true, None)?;
    let mut paired: BTreeMap<BString, (Option<&Delta>, Option<&Delta>)> = BTreeMap::new();
    for delta in &staged {
        paired.entry(delta.new.path.clone()).or_default().0 = Some(delta);
    }
    for delta in &unstaged {
        paired.entry(delta.old.path.clone()).or_default().1 = Some(delta);
    }
    Ok(paired
        .into_values()
        .filter_map(|(staged, unstaged)| {
            let path = staged.or(unstaged)?.old.path.clone();
            let flags = staged.map_or(0, Flags::staged) | unstaged.map_or(0, Flags::unstaged);
            Some((path, Flags(flags)))
        })
        .collect())
}

fn totals(repo: &gix::Repository, reader: &Reader) -> LineTotals {
    let sum = |deltas: &[Delta]| {
        deltas.iter().fold((0, 0), |(added, removed), delta| {
            let (a, r) = reader.counts(delta);
            (added + a, removed + r)
        })
    };
    let read = || -> Result<LineTotals, String> {
        let head = delta::head(repo)?;
        let index = repo.index_or_empty().map_err(delta::text)?;
        let staged = delta::join(&head, &index, false);
        let mut unstaged = delta::worktree(repo, &index, Untracked::Collapsed, false, false, None)?;
        for delta in &mut unstaged {
            delta.new.workdir = delta.new.mode.is_some();
        }
        Ok((sum(&staged), sum(&unstaged)))
    };
    read().unwrap_or_default()
}

pub fn status(cwd: &Path, lines: bool) -> Git {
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
    let reader = Reader::new(&repo, top.clone());
    let Ok(entries) = entries(&repo) else {
        return git;
    };
    let mut state = DefaultHasher::new();
    for (name, flags) in entries {
        let path = top.join(String::from_utf8_lossy(&name).trim_end_matches('/'));
        if !flags.any(Flags::IGNORED) {
            (name.as_slice(), flags.0).hash(&mut state);
            stamp(&path).hash(&mut state);
            if name.ends_with(b"/") {
                folder(&path, &mut state);
            }
        }
        git.count(flags);
        let (staged, unstaged) = split_badges(flags);
        if let Some(badge) = staged {
            git.staged_badges.insert(path.clone(), badge);
        }
        if let Some(badge) = unstaged {
            git.unstaged_badges.insert(path.clone(), badge);
        }
        match status_badge(flags) {
            Some(badge) => {
                git.changed += 1;
                git.badges.insert(path, badge);
            }
            None => git.ignored.push(path),
        }
    }
    delta::head_tree(&repo).hash(&mut state);
    stamp(&repo.index_path()).hash(&mut state);
    let state = state.finish();
    git.stamp = state;
    if lines {
        let cached = LINE_TOTALS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&top)
            .filter(|(seen, _)| *seen == state)
            .map(|(_, totals)| *totals);
        let totals = cached.unwrap_or_else(|| {
            let totals = totals(&repo, &reader);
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

fn folder(dir: &Path, state: &mut DefaultHasher) {
    let mut queue = VecDeque::from([dir.to_owned()]);
    let mut seen = 0;
    while let Some(next) = queue.pop_front() {
        let Ok(read) = std::fs::read_dir(&next) else {
            continue;
        };
        for child in read.flatten() {
            seen += 1;
            if seen > FOLDER_ENTRIES {
                return;
            }
            let path = child.path();
            (&path, stamp(&path)).hash(state);
            if child.file_type().is_ok_and(|kind| kind.is_dir()) {
                queue.push_back(path);
            }
        }
    }
}

fn stamp(path: &Path) -> Option<(u64, SystemTime)> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    Some((meta.len(), meta.modified().ok()?))
}

fn sorted(badges: &HashMap<PathBuf, Badge>) -> Vec<(PathBuf, Badge)> {
    let mut changes: Vec<_> = badges
        .iter()
        .map(|(path, badge)| (path.clone(), *badge))
        .collect();
    changes.sort_by(|a, b| a.0.cmp(&b.0));
    changes
}

fn split_badges(flags: Flags) -> (Option<Badge>, Option<Badge>) {
    if flags.any(Flags::IGNORED) {
        return (None, None);
    }
    if flags.any(Flags::CONFLICTED) {
        return (None, Some(Badge::Conflicted));
    }
    let staged = if flags.any(Flags::STAGED_ADDED) {
        Some(Badge::Added)
    } else if flags.any(Flags::STAGED_REMOVED) {
        Some(Badge::Deleted)
    } else if flags.any(Flags::STAGED_CHANGED | Flags::STAGED_MOVED | Flags::STAGED_RETYPED) {
        Some(Badge::Modified)
    } else {
        None
    };
    let unstaged = if flags.any(Flags::LOCAL_ADDED) {
        Some(Badge::Untracked)
    } else if flags.any(Flags::LOCAL_REMOVED) {
        Some(Badge::Deleted)
    } else if flags.any(Flags::LOCAL_CHANGED | Flags::LOCAL_MOVED | Flags::LOCAL_RETYPED) {
        Some(Badge::Modified)
    } else {
        None
    };
    (staged, unstaged)
}

fn status_badge(flags: Flags) -> Option<Badge> {
    Some(if flags.any(Flags::IGNORED) {
        return None;
    } else if flags.any(Flags::CONFLICTED) {
        Badge::Conflicted
    } else if flags.any(Flags::STAGED_ADDED | Flags::STAGED_MOVED) {
        Badge::Added
    } else if flags.any(Flags::LOCAL_ADDED) {
        Badge::Untracked
    } else if flags.any(Flags::STAGED_REMOVED | Flags::LOCAL_REMOVED) {
        Badge::Deleted
    } else {
        Badge::Modified
    })
}

impl Git {
    fn count(&mut self, flags: Flags) {
        if flags.any(Flags::IGNORED) {
            return;
        }
        if flags.any(Flags::CONFLICTED) {
            self.conflicted += 1;
            return;
        }
        let staged = Flags::STAGED_ADDED
            | Flags::STAGED_CHANGED
            | Flags::STAGED_REMOVED
            | Flags::STAGED_MOVED
            | Flags::STAGED_RETYPED;
        let modified =
            Flags::LOCAL_CHANGED | Flags::LOCAL_REMOVED | Flags::LOCAL_MOVED | Flags::LOCAL_RETYPED;
        self.staged += usize::from(flags.any(staged));
        self.modified += usize::from(flags.any(modified));
        self.untracked += usize::from(flags.any(Flags::LOCAL_ADDED));
    }

    /// The changed files and their badges, in path order.
    pub fn staged_changes(&self) -> Vec<(PathBuf, Badge)> {
        sorted(&self.staged_badges)
    }

    pub fn unstaged_changes(&self) -> Vec<(PathBuf, Badge)> {
        sorted(&self.unstaged_badges)
    }

    pub fn stamp(&self) -> u64 {
        self.stamp
    }

    pub fn badge(&self, path: &Path, directory: bool) -> Option<Badge> {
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

    pub fn ignored(&self, path: &Path) -> bool {
        self.ignored.iter().any(|ignored| path.starts_with(ignored))
    }

    #[cfg(test)]
    pub(crate) fn view(&self) -> View {
        let mut ignored = self.ignored.clone();
        ignored.sort();
        (
            (
                self.repository,
                self.changed,
                self.staged,
                self.modified,
                self.untracked,
                self.conflicted,
            ),
            (self.staged_lines, self.unstaged_lines),
            sorted(&self.badges),
            self.staged_changes(),
            self.unstaged_changes(),
            ignored,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{fixture::Repo, repo::toplevel, summary::summary};

    #[test]
    fn status_marks_changes_untracked_and_ignored_paths() {
        let repo = Repo::init("main");
        repo.commit(
            "first",
            &[
                (".gitignore", Some("target/\n")),
                ("src/a.rs", Some("a\n")),
                ("b.rs", Some("b\n")),
            ],
        );
        let top = &repo.top;
        repo.write("src/a.rs", "changed\n");
        repo.write("new.txt", "new\n");
        repo.write("target/debug/out", "built\n");
        repo.write("c.rs", "c\n");
        repo.git(&["add", "c.rs"]);

        let git = status(&top.join("src"), false);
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
        assert_eq!(toplevel(&top.join("src")).as_ref(), Some(top));
    }

    #[test]
    fn the_status_bar_counts_are_read() {
        let repo = Repo::init("main");
        repo.commit("first", &[("a.txt", Some("1\n")), ("b.txt", Some("2\n"))]);
        for text in ["x\n", "y\n"] {
            repo.write("a.txt", text);
            repo.git(&["stash", "-q"]);
        }
        repo.git(&["branch", "base"]);
        repo.git(&["branch", "other"]);
        repo.git(&["branch", "-q", "--set-upstream-to=base"]);
        repo.commit("two", &[("b.txt", Some("main\n"))]);
        repo.git(&["checkout", "-q", "other"]);
        repo.commit("other", &[("b.txt", Some("other\n"))]);
        repo.git(&["checkout", "-q", "main"]);
        assert!(!repo.merge("other"), "the merge conflicts");
        repo.write("new.txt", "n\n");
        repo.write("c.txt", "c\n");
        repo.git(&["add", "c.txt"]);
        repo.write("c.txt", "c2\n");

        let space = summary(&repo.top).expect("a repository");
        assert_eq!((space.stashes, space.ahead, space.behind), (2, 1, 0));
        let status = status(&repo.top, false);
        assert_eq!(
            (
                status.conflicted,
                status.staged,
                status.modified,
                status.untracked
            ),
            (1, 1, 1, 1)
        );
    }

    #[test]
    fn changes_split_into_staged_and_unstaged_with_their_lines() {
        let repo = Repo::init("main");
        repo.commit(
            "first",
            &[("a.txt", Some("1\n2\n")), ("b.txt", Some("b\n"))],
        );
        let top = &repo.top;
        repo.write("a.txt", "1\nchanged\nmore\n");
        repo.write("c.txt", "c\n");
        repo.git(&["add", "a.txt", "c.txt"]);
        repo.write("a.txt", "1\nchanged\n");
        std::fs::remove_file(top.join("b.txt")).expect("b.txt removed");
        repo.write("new.txt", "n\n");

        let git = status(top, true);
        let names = |changes: Vec<(PathBuf, Badge)>| -> Vec<(String, Badge)> {
            changes
                .into_iter()
                .map(|(path, badge)| (path.file_name().unwrap().to_string_lossy().into(), badge))
                .collect()
        };
        assert_eq!(
            names(git.staged_changes()),
            [
                ("a.txt".into(), Badge::Modified),
                ("c.txt".into(), Badge::Added)
            ]
        );
        assert_eq!(
            names(git.unstaged_changes()),
            [
                ("a.txt".into(), Badge::Modified),
                ("b.txt".into(), Badge::Deleted),
                ("new.txt".into(), Badge::Untracked)
            ]
        );
        assert_eq!(git.staged_lines, (3, 1));
        assert_eq!(git.unstaged_lines, (1, 2));
        assert_eq!(status(top, false).staged_lines, (0, 0));
        repo.write("new.txt", "n\nm\n");
        assert_eq!(status(top, true).unstaged_lines, (2, 2));
    }

    #[test]
    fn the_stamp_moves_only_when_the_git_state_does() {
        let repo = Repo::init("main");
        repo.commit("first", &[("a.txt", Some("1\n"))]);
        repo.write("a.txt", "2\n");
        let first = status(&repo.top, false).stamp();
        assert_eq!(status(&repo.top, true).stamp(), first);
        repo.write("a.txt", "2\n3\n");
        let edited = status(&repo.top, false).stamp();
        assert_ne!(edited, first);
        repo.commit("second", &[("a.txt", Some("2\n3\n"))]);
        let committed = status(&repo.top, false).stamp();
        assert_ne!(committed, edited);
        assert_eq!(status(&repo.top, false).stamp(), committed);
    }

    #[test]
    fn the_stamp_moves_with_edits_inside_an_untracked_folder() {
        let repo = Repo::init("main");
        repo.commit("first", &[("a.txt", Some("1\n"))]);
        repo.write("new/a.rs", "fn a() {}\n");
        let first = status(&repo.top, false).stamp();
        assert_eq!(status(&repo.top, false).stamp(), first);
        repo.write("new/a.rs", "fn a() { b() }\n");
        let edited = status(&repo.top, false).stamp();
        assert_ne!(edited, first);
        repo.write("new/deeper/b.rs", "b\n");
        assert_ne!(status(&repo.top, false).stamp(), edited);
    }

    #[test]
    fn rename_pairing_follows_the_git_config() {
        let repo = Repo::init("main");
        let long = |word: &str| format!("{word}\n").repeat(40);
        repo.commit(
            "first",
            &[
                ("a.txt", Some(&long("alpha"))),
                ("b.txt", Some(&long("beta"))),
                ("c.txt", Some(&long("gamma"))),
            ],
        );
        repo.git(&["mv", "c.txt", "d.txt"]);
        repo.write("d.txt", &format!("{}delta\n", long("gamma")));
        repo.git(&["add", "d.txt"]);
        repo.git(&["rm", "-q", "a.txt", "b.txt"]);
        let staged = || status(&repo.top, false).staged_changes().len();
        let diffed = || {
            crate::diff::read(&repo.top, &crate::diff::Source::Uncommitted, false)
                .unwrap()
                .files
                .len()
        };
        assert_eq!((staged(), diffed()), (3, 3));
        repo.git(&["config", "diff.renameLimit", "1"]);
        assert_eq!((staged(), diffed()), (4, 4));
        repo.git(&["config", "diff.renameLimit", "5"]);
        repo.git(&["config", "diff.renames", "false"]);
        assert_eq!((staged(), diffed()), (4, 4));
        repo.git(&["config", "status.renames", "true"]);
        assert_eq!((staged(), diffed()), (3, 4));
    }

    #[test]
    fn folders_outside_git_have_no_git_state() {
        let dir = tempfile::tempdir().expect("a temp dir");
        assert!(!status(dir.path(), false).repository);
    }
}
