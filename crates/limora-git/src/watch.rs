use crate::delta::{bytes, text, tracks_under};
use gix::{bstr::ByteSlice, index::entry::Mode as IndexMode};
use notify_debouncer_mini::{
    Config, DebounceEventResult, DebouncedEventBatch, Debouncer, new_debouncer_opt,
    notify::{self, Event, EventHandler, RecommendedWatcher, RecursiveMode, Watcher, WatcherKind},
};
use std::{
    collections::{HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError, Weak},
    time::Duration,
};

pub const SETTLE: Duration = Duration::from_millis(200);
pub const MAX_DIRS: usize = 4096;

pub struct Watch {
    _inner: Arc<Mutex<Inner>>,
    id: u64,
}

static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

struct Inner {
    debouncer: Option<Debouncer<Quiet>>,
    watched: HashSet<PathBuf>,
    places: Places,
    capped: bool,
    refs: u64,
    listing: u64,
}

struct Places {
    top: PathBuf,
    git: Vec<PathBuf>,
    modules: Vec<PathBuf>,
    repo: Option<gix::ThreadSafeRepository>,
    only_worktrees: bool,
}

impl Watch {
    pub fn new(dir: &Path, signal: impl FnMut() + Send + 'static) -> Result<Watch, String> {
        Watch::over(Places::of(dir)?, signal)
    }

    /// A folder on its own, whatever repository it is in.
    pub fn folder(dir: &Path, signal: impl FnMut() + Send + 'static) -> Result<Watch, String> {
        Watch::over(Places::plain(dir)?, signal)
    }

    pub fn repository(dir: &Path, signal: impl FnMut() + Send + 'static) -> Result<Watch, String> {
        let repo = gix::discover(dir).map_err(text)?;
        let common = canonical(&repo.current_dir().join(repo.common_dir()));
        let places = Places {
            top: common.clone(),
            git: vec![common],
            modules: Vec::new(),
            repo: None,
            only_worktrees: true,
        };
        Watch::over(places, signal)
    }

    fn over(places: Places, signal: impl FnMut() + Send + 'static) -> Result<Watch, String> {
        let inner = Arc::new(Mutex::new(Inner {
            debouncer: None,
            watched: HashSet::new(),
            places,
            capped: false,
            refs: 0,
            listing: 0,
        }));
        let weak = Arc::downgrade(&inner);
        let mut signal = signal;
        let handler = move |result: DebounceEventResult| {
            if react(&weak, result) {
                signal();
            }
        };
        let config = Config::default().with_timeout(SETTLE);
        let mut debouncer = new_debouncer_opt::<_, Quiet>(config, handler).map_err(text)?;
        let mut guard = lock(&inner);
        let (roots, capped) = guard.places.roots();
        guard.capped = capped;
        for (path, mode) in roots {
            if debouncer.watcher().watch(&path, mode).is_ok() {
                guard.watched.insert(path);
            }
        }
        guard.debouncer = Some(debouncer);
        drop(guard);
        let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Ok(Watch { _inner: inner, id })
    }

    pub fn top(&self) -> PathBuf {
        lock(&self._inner).places.top.clone()
    }

    pub fn capped(&self) -> bool {
        lock(&self._inner).capped
    }

    pub fn watched(&self) -> usize {
        lock(&self._inner).watched.len()
    }

    pub fn refs(&self) -> u64 {
        lock(&self._inner).refs
    }

    pub fn listing(&self) -> u64 {
        lock(&self._inner).listing
    }

    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn common(&self) -> Option<PathBuf> {
        lock(&self._inner).places.git.first().cloned()
    }
}

fn lock(inner: &Mutex<Inner>) -> MutexGuard<'_, Inner> {
    inner.lock().unwrap_or_else(PoisonError::into_inner)
}

fn react(weak: &Weak<Mutex<Inner>>, result: DebounceEventResult) -> bool {
    let Some(inner) = weak.upgrade() else {
        return false;
    };
    let Ok(batch) = result else {
        return true;
    };
    let mut guard = lock(&inner);
    let Inner {
        debouncer,
        watched,
        places,
        capped,
        refs,
        listing,
    } = &mut *guard;
    let DebouncedEventBatch::Events(events) = batch else {
        // Events were lost: anything may have changed, new folders included.
        *refs += 1;
        *listing += 1;
        if let Some(debouncer) = debouncer.as_mut() {
            *capped |= rescan(debouncer, watched, places);
        }
        return true;
    };
    let mut relevant = false;
    for event in &events {
        let path = &event.path;
        if places.churn(path) {
            continue;
        }
        relevant |= !places.only_worktrees;
        if places.names_a_ref(path) {
            *refs += 1;
        }
        if places.names_a_worktree(path) {
            *listing += 1;
            relevant = true;
        }
        let Some(debouncer) = debouncer.as_mut() else {
            continue;
        };
        if places.worktrees().as_ref() == Some(path)
            && path.is_dir()
            && !watched.contains(path)
            && debouncer
                .watcher()
                .watch(path, RecursiveMode::Recursive)
                .is_ok()
        {
            watched.insert(path.clone());
        }
        if !path.is_dir() {
            if watched.contains(path) {
                unwatch_under(debouncer, watched, path);
            }
        } else if !watched.contains(path) && places.inside(path) {
            let room = MAX_DIRS.saturating_sub(watched.len());
            let (dirs, full) = places.walk(path, room);
            *capped |= full;
            for dir in dirs {
                if !watched.contains(&dir)
                    && debouncer
                        .watcher()
                        .watch(&dir, RecursiveMode::NonRecursive)
                        .is_ok()
                {
                    watched.insert(dir);
                }
            }
        }
    }
    relevant
}

/// Watches the folders as they are now; true when there were too many.
fn rescan(
    debouncer: &mut Debouncer<Quiet>,
    watched: &mut HashSet<PathBuf>,
    places: &Places,
) -> bool {
    let gone: Vec<_> = watched
        .iter()
        .filter(|dir| !dir.is_dir())
        .cloned()
        .collect();
    for dir in gone {
        unwatch_under(debouncer, watched, &dir);
    }
    let (roots, full) = places.roots();
    for (path, mode) in roots {
        if debouncer.watcher().watch(&path, mode).is_ok() {
            watched.insert(path);
        }
    }
    full
}

fn unwatch_under(debouncer: &mut Debouncer<Quiet>, watched: &mut HashSet<PathBuf>, gone: &Path) {
    watched.retain(|dir| {
        let inside = dir.starts_with(gone);
        if inside {
            let _ = debouncer.watcher().unwatch(dir);
        }
        !inside
    });
}

fn canonical(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned())
}

impl Places {
    fn of(dir: &Path) -> Result<Places, String> {
        if let Some(repo) = crate::repo::repository(dir) {
            let top = crate::repo::workdir(&repo).ok_or("The repository has no working tree")?;
            let mut git = vec![canonical(repo.common_dir())];
            let own = canonical(repo.git_dir());
            if !git.contains(&own) {
                git.push(own);
            }
            let modules = repo
                .submodules()
                .ok()
                .flatten()
                .into_iter()
                .flatten()
                .filter_map(|module| module.git_dir_try_old_form().ok())
                .filter(|dir| dir.is_dir())
                .map(|dir| canonical(&dir))
                .filter(|dir| !git.contains(dir))
                .collect();
            return Ok(Places {
                top,
                git,
                modules,
                repo: Some(repo.into_sync()),
                only_worktrees: false,
            });
        }
        Places::plain(dir)
    }

    fn plain(dir: &Path) -> Result<Places, String> {
        if !dir.is_dir() {
            return Err(format!("{} is not a folder", dir.display()));
        }
        Ok(Places {
            top: canonical(dir),
            git: Vec::new(),
            modules: Vec::new(),
            repo: None,
            only_worktrees: false,
        })
    }

    fn roots(&self) -> (Vec<(PathBuf, RecursiveMode)>, bool) {
        if self.only_worktrees {
            let mut roots = vec![(self.top.clone(), RecursiveMode::NonRecursive)];
            if let Some(worktrees) = self.worktrees().filter(|dir| dir.is_dir()) {
                roots.push((worktrees, RecursiveMode::Recursive));
            }
            return (roots, false);
        }
        let (dirs, capped) = self.walk(&self.top, MAX_DIRS);
        let mut roots: Vec<_> = dirs
            .into_iter()
            .map(|dir| (dir, RecursiveMode::NonRecursive))
            .collect();
        if let Some(worktrees) = self.worktrees().filter(|dir| dir.is_dir()) {
            roots.push((worktrees, RecursiveMode::Recursive));
        }
        for (at, git) in self.git.iter().chain(&self.modules).enumerate() {
            roots.push((git.clone(), RecursiveMode::NonRecursive));
            let refs = git.join("refs");
            if (at == 0 || at >= self.git.len()) && refs.is_dir() {
                roots.push((refs, RecursiveMode::Recursive));
            }
        }
        (roots, capped)
    }

    fn gits(&self) -> impl Iterator<Item = &PathBuf> {
        self.git.iter().chain(&self.modules)
    }

    fn churn(&self, path: &Path) -> bool {
        self.gits().any(|git| path.starts_with(git))
            && path
                .extension()
                .is_some_and(|extension| extension == "lock")
    }

    fn names_a_ref(&self, path: &Path) -> bool {
        self.gits().any(|git| {
            path.strip_prefix(git).is_ok_and(|rest| {
                rest.starts_with("refs")
                    || rest == Path::new("HEAD")
                    || rest == Path::new("packed-refs")
            })
        })
    }

    fn worktrees(&self) -> Option<PathBuf> {
        self.git.first().map(|common| common.join("worktrees"))
    }

    fn names_a_worktree(&self, path: &Path) -> bool {
        let head = self.git.first().map(|common| common.join("HEAD"));
        if head.as_deref() == Some(path) {
            return true;
        }
        let Some(rest) = self
            .worktrees()
            .and_then(|dir| path.strip_prefix(dir).ok().map(Path::to_owned))
        else {
            return false;
        };
        let parts: Vec<_> = rest.components().map(|part| part.as_os_str()).collect();
        match parts.as_slice() {
            [] | [_] => true,
            [_, file] => ["HEAD", "gitdir", "locked"].iter().any(|name| file == name),
            _ => false,
        }
    }

    fn inside(&self, path: &Path) -> bool {
        path.starts_with(&self.top) && !self.gits().any(|git| path.starts_with(git))
    }

    fn walk(&self, start: &Path, limit: usize) -> (Vec<PathBuf>, bool) {
        let repo = self
            .repo
            .as_ref()
            .map(gix::ThreadSafeRepository::to_thread_local);
        let index = repo.as_ref().and_then(|repo| repo.index_or_empty().ok());
        let mut excludes = match (&repo, &index) {
            (Some(repo), Some(index)) => repo
                .excludes(
                    index,
                    None,
                    gix::worktree::stack::state::ignore::Source::WorktreeThenIdMappingIfNotSkipped,
                )
                .ok(),
            _ => None,
        };
        let mut skip = |dir: &Path| -> bool {
            if dir == self.top {
                return false;
            }
            if dir.file_name().is_some_and(|name| name == ".git") || dir.join(".git").exists() {
                return true;
            }
            if self.repo.is_none() {
                return dir
                    .file_name()
                    .is_some_and(|name| name.as_encoded_bytes().starts_with(b"."));
            }
            let (Some(excludes), Some(index)) = (excludes.as_mut(), index.as_ref()) else {
                return false;
            };
            let relative = bytes(dir.strip_prefix(&self.top).unwrap_or(dir));
            let ignored = excludes
                .at_entry(relative.as_bstr(), Some(IndexMode::DIR))
                .is_ok_and(|platform| platform.is_excluded());
            ignored && !tracks_under(index, relative.as_bstr())
        };
        let mut out = Vec::new();
        let mut queue = VecDeque::from([start.to_owned()]);
        while let Some(dir) = queue.pop_front() {
            if out.len() >= limit {
                return (out, true);
            }
            if skip(&dir) {
                continue;
            }
            let Ok(read) = std::fs::read_dir(&dir) else {
                continue;
            };
            queue.extend(
                read.flatten()
                    .filter(|child| child.file_type().is_ok_and(|kind| kind.is_dir()))
                    .map(|child| child.path()),
            );
            out.push(dir);
        }
        (out, false)
    }
}

#[cfg(not(target_os = "macos"))]
struct Quiet(RecommendedWatcher);

#[cfg(not(target_os = "macos"))]
impl Watcher for Quiet {
    fn new<F: EventHandler>(mut handler: F, config: notify::Config) -> notify::Result<Self> {
        let quiet = move |event: notify::Result<Event>| {
            if !matches!(&event, Ok(event) if event.kind.is_access()) {
                handler.handle_event(event);
            }
        };
        RecommendedWatcher::new(quiet, config).map(Quiet)
    }

    fn watch(&mut self, path: &Path, mode: RecursiveMode) -> notify::Result<()> {
        self.0.watch(path, mode)
    }

    fn unwatch(&mut self, path: &Path) -> notify::Result<()> {
        self.0.unwatch(path)
    }

    fn kind() -> WatcherKind {
        RecommendedWatcher::kind()
    }
}

/// FSEvents restarts its stream for every folder added and allows few of
/// them, so one recursive watch covers a tree and events from folders nobody
/// asked for are dropped here.
#[cfg(target_os = "macos")]
struct Quiet {
    system: RecommendedWatcher,
    trees: HashSet<PathBuf>,
    wanted: Arc<Mutex<Wanted>>,
}

#[cfg(target_os = "macos")]
type Wanted = std::collections::HashMap<PathBuf, RecursiveMode>;

#[cfg(target_os = "macos")]
fn asked_for(wanted: &Wanted, path: &Path) -> bool {
    path.ancestors().enumerate().any(|(up, dir)| {
        wanted
            .get(dir)
            .is_some_and(|mode| up < 2 || *mode == RecursiveMode::Recursive)
    })
}

#[cfg(target_os = "macos")]
impl Quiet {
    // Never held while the stream restarts: that waits for the handler.
    fn wanted(&self) -> MutexGuard<'_, Wanted> {
        self.wanted.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(target_os = "macos")]
impl Watcher for Quiet {
    fn new<F: EventHandler>(mut handler: F, config: notify::Config) -> notify::Result<Self> {
        let wanted = Arc::new(Mutex::new(Wanted::new()));
        let asked = wanted.clone();
        let quiet = move |mut event: notify::Result<Event>| {
            if let Ok(event) = &mut event
                && !event.need_rescan()
            {
                if event.kind.is_access() {
                    return;
                }
                let wanted = asked.lock().unwrap_or_else(PoisonError::into_inner);
                event.paths.retain(|path| asked_for(&wanted, path));
                if event.paths.is_empty() {
                    return;
                }
            }
            handler.handle_event(event);
        };
        Ok(Quiet {
            system: RecommendedWatcher::new(quiet, config)?,
            trees: HashSet::new(),
            wanted,
        })
    }

    fn watch(&mut self, path: &Path, mode: RecursiveMode) -> notify::Result<()> {
        self.wanted().insert(path.to_owned(), mode);
        if path.ancestors().any(|dir| self.trees.contains(dir)) {
            return Ok(());
        }
        if let Err(error) = self.system.watch(path, RecursiveMode::Recursive) {
            self.wanted().remove(path);
            return Err(error);
        }
        self.trees.insert(path.to_owned());
        Ok(())
    }

    fn unwatch(&mut self, path: &Path) -> notify::Result<()> {
        self.wanted().remove(path);
        if self.trees.remove(path) {
            self.system.unwatch(path)?;
        }
        Ok(())
    }

    fn kind() -> WatcherKind {
        RecommendedWatcher::kind()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture::Repo;
    use std::sync::mpsc::{Receiver, channel};

    const QUIET: Duration = Duration::from_millis(700);
    const WAIT: Duration = Duration::from_secs(5);

    fn watch(dir: &Path) -> (Watch, Receiver<()>) {
        let (send, signals) = channel();
        let watch = Watch::new(dir, move || {
            let _ = send.send(());
        })
        .expect("a watch");
        settle(&signals);
        (watch, signals)
    }

    fn settle(signals: &Receiver<()>) {
        while signals.recv_timeout(QUIET).is_ok() {}
    }

    fn signalled(signals: &Receiver<()>) -> bool {
        let got = signals.recv_timeout(WAIT).is_ok();
        settle(signals);
        got
    }

    fn quiet(signals: &Receiver<()>) -> bool {
        signals.recv_timeout(QUIET).is_err()
    }

    #[test]
    fn edits_in_the_worktree_and_git_signal_once_settled() {
        let repo = Repo::init("main");
        repo.commit(
            "first",
            &[(".gitignore", Some("target/\n")), ("a.txt", Some("a\n"))],
        );
        let (watch, signals) = watch(&repo.top.join("."));
        assert_eq!(watch.top(), repo.top);
        repo.write("a.txt", "b\n");
        assert!(signalled(&signals), "an edit signals");
        repo.git(&["add", "a.txt"]);
        assert!(signalled(&signals), "staging signals");
        repo.git(&["commit", "-q", "-m", "second"]);
        assert!(signalled(&signals), "a commit signals");
        repo.write("fresh/deeper/b.txt", "b\n");
        assert!(signalled(&signals), "a new folder signals");
        repo.write("fresh/deeper/c.txt", "c\n");
        assert!(signalled(&signals), "a new folder is watched");
        let _ = std::fs::read(repo.top.join("a.txt")).expect("a.txt reads");
        let _ = std::fs::read_dir(&repo.top).expect("the top reads").count();
        assert!(quiet(&signals), "reading does not signal");
    }

    #[test]
    fn lock_files_and_ignored_folders_stay_quiet() {
        let repo = Repo::init("main");
        repo.commit(
            "first",
            &[(".gitignore", Some("target/\n")), ("a.txt", Some("a\n"))],
        );
        repo.write("target/debug/out", "1\n");
        let (_watch, signals) = watch(&repo.top);
        repo.write("target/debug/out", "2\n");
        assert!(quiet(&signals), "an ignored folder is not watched");
        crate::fixture::write(&repo.top.join(".git/index.lock"), "");
        std::fs::remove_file(repo.top.join(".git/index.lock")).expect("the lock goes");
        assert!(quiet(&signals), "lock churn is ignored");
    }

    #[test]
    fn a_linked_worktree_hears_its_own_index_and_shared_refs() {
        let repo = Repo::init("main");
        repo.commit("first", &[("a.txt", Some("a\n"))]);
        let linked = repo.top.join("linked");
        repo.git(&["worktree", "add", "-q", "-b", "feature", "linked"]);
        let (_watch, signals) = watch(&linked);
        crate::fixture::git(&linked, &["commit", "-q", "--allow-empty", "-m", "here"]);
        assert!(signalled(&signals), "a commit in the worktree signals");
        repo.git(&["branch", "other"]);
        assert!(signalled(&signals), "a branch made elsewhere signals");
    }

    #[test]
    fn a_plain_folder_is_watched_and_a_missing_one_is_refused() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let (_watch, signals) = watch(dir.path());
        crate::fixture::write(&dir.path().join("a/b.txt"), "b\n");
        assert!(signalled(&signals), "a new file signals");
        assert!(Watch::new(&dir.path().join("missing"), || {}).is_err());
    }

    #[test]
    fn a_folder_watch_stays_in_its_folder_of_a_repository() {
        let repo = Repo::init("main");
        repo.write("themes/a.json", "{}\n");
        let (send, signals) = channel();
        let watch = Watch::folder(&repo.top.join("themes"), move || {
            let _ = send.send(());
        })
        .expect("a folder watch");
        settle(&signals);
        assert_eq!(watch.watched(), 1);
        repo.write("other.txt", "b\n");
        assert!(quiet(&signals), "the rest of the repository is not watched");
        repo.write("themes/a.json", "{ }\n");
        assert!(signalled(&signals), "an edit signals");
    }

    #[test]
    fn a_commit_inside_a_submodule_signals_the_parent() {
        let sub = Repo::init("main");
        sub.commit("sub", &[("s.txt", Some("s\n"))]);
        let repo = Repo::init("main");
        repo.commit("first", &[("a.txt", Some("a\n"))]);
        let source = sub.top.to_str().expect("a utf-8 path");
        repo.git(&[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "-q",
            source,
            "sub",
        ]);
        repo.git(&["commit", "-q", "-m", "add sub"]);
        let inner = repo.top.join("sub");
        let (watch, signals) = watch(&repo.top);
        let refs = watch.refs();
        crate::fixture::git(&inner, &["commit", "-q", "--allow-empty", "-m", "inside"]);
        assert!(signalled(&signals), "a submodule commit signals");
        assert!(watch.refs() > refs, "a submodule commit moves its refs");
    }

    #[test]
    fn ref_changes_are_counted_and_worktree_edits_are_not() {
        let repo = Repo::init("main");
        repo.commit("first", &[("a.txt", Some("a\n"))]);
        let (watch, signals) = watch(&repo.top);
        let start = watch.refs();
        repo.write("a.txt", "b\n");
        assert!(signalled(&signals), "an edit signals");
        assert_eq!(watch.refs(), start, "an edit leaves the refs");
        repo.git(&["branch", "other"]);
        assert!(signalled(&signals), "a branch signals");
        let branched = watch.refs();
        assert!(branched > start, "a new branch moves the refs");
        repo.git(&["checkout", "-q", "other"]);
        assert!(signalled(&signals), "a checkout signals");
        assert!(watch.refs() > branched, "a checkout moves HEAD");
    }

    #[test]
    fn adding_and_switching_worktrees_moves_the_listing() {
        let repo = Repo::init("main");
        repo.commit("first", &[("a.txt", Some("a\n"))]);
        let out = tempfile::tempdir().expect("a temp dir");
        let (watch, signals) = watch(&repo.top);
        let start = watch.listing();
        repo.write("a.txt", "b\n");
        assert!(signalled(&signals), "an edit signals");
        assert_eq!(watch.listing(), start, "an edit leaves the listing");
        let one = out.path().join("one");
        let path = one.to_str().expect("a utf-8 path");
        repo.git(&["worktree", "add", "-q", "-b", "one", path]);
        assert!(signalled(&signals), "a first worktree signals");
        let first = watch.listing();
        assert!(first > start, "a first worktree moves the listing");
        let two = out.path().join("two");
        let path = two.to_str().expect("a utf-8 path");
        repo.git(&["worktree", "add", "-q", "-b", "two", path]);
        assert!(signalled(&signals), "a second worktree signals");
        let second = watch.listing();
        assert!(second > first, "a second worktree moves the listing");
        crate::fixture::write(&two.join("b.txt"), "b\n");
        crate::fixture::git(&two, &["add", "b.txt"]);
        crate::fixture::git(&two, &["commit", "-q", "-m", "in two"]);
        assert!(signalled(&signals), "a commit in a linked worktree signals");
        assert_eq!(watch.listing(), second, "a commit leaves the listing");
        crate::fixture::git(&two, &["checkout", "-q", "-b", "three"]);
        assert!(signalled(&signals), "a switch in a linked worktree signals");
        let switched = watch.listing();
        assert!(switched > second, "a switch moves the listing");
        repo.git(&["worktree", "remove", path]);
        assert!(signalled(&signals), "a removal signals");
        assert!(watch.listing() > switched, "a removal moves the listing");
    }

    #[test]
    fn a_repository_watch_hears_only_worktree_changes() {
        let repo = Repo::init("main");
        repo.commit("first", &[("src/a.txt", Some("a\n"))]);
        let out = tempfile::tempdir().expect("a temp dir");
        let (send, signals) = channel();
        let watch = Watch::repository(&repo.top.join("src"), move || {
            let _ = send.send(());
        })
        .expect("a repository watch");
        settle(&signals);
        assert_eq!(watch.common(), Some(repo.top.join(".git")));
        assert_eq!(
            watch.watched(),
            1,
            "only the git dir until a worktree exists"
        );
        repo.write("src/a.txt", "b\n");
        repo.git(&["add", "src/a.txt"]);
        repo.git(&["commit", "-q", "-m", "second"]);
        assert!(quiet(&signals), "edits and commits stay quiet");
        let one = out.path().join("one");
        let path = one.to_str().expect("a utf-8 path");
        repo.git(&["worktree", "add", "-q", "-b", "one", path]);
        assert!(signalled(&signals), "a new worktree signals");
        assert!(watch.listing() > 0);
        crate::fixture::git(&one, &["commit", "-q", "--allow-empty", "-m", "in one"]);
        assert!(quiet(&signals), "a commit in a linked worktree stays quiet");
        repo.git(&["checkout", "-q", "-b", "other"]);
        assert!(
            signalled(&signals),
            "a branch switch in the main worktree signals"
        );
        repo.git(&["worktree", "remove", path]);
        assert!(signalled(&signals), "a removed worktree signals");
    }

    #[test]
    fn a_tree_past_the_cap_is_flagged() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let (small, _signals) = watch(dir.path());
        assert!(!small.capped());
        drop(small);
        for at in 0..MAX_DIRS {
            std::fs::create_dir(dir.path().join(at.to_string())).expect("a folder");
        }
        let (full, _signals) = watch(dir.path());
        assert!(full.capped());
        assert_eq!(full.watched(), MAX_DIRS);
    }

    #[test]
    fn removing_a_folder_tree_frees_its_watches() {
        let dir = tempfile::tempdir().expect("a temp dir");
        crate::fixture::write(&dir.path().join("a/b/c/d.txt"), "d\n");
        let (watch, signals) = watch(dir.path());
        assert_eq!(watch.watched(), 4);
        std::fs::remove_dir_all(dir.path().join("a")).expect("the tree goes");
        assert!(signalled(&signals), "a removal signals");
        assert_eq!(watch.watched(), 1);
    }

    #[test]
    fn dot_folders_outside_a_repository_are_not_watched() {
        let dir = tempfile::tempdir().expect("a temp dir");
        crate::fixture::write(&dir.path().join(".cache/x.txt"), "x\n");
        crate::fixture::write(&dir.path().join("seen/y.txt"), "y\n");
        let (watch, signals) = watch(dir.path());
        assert_eq!(watch.watched(), 2);
        crate::fixture::write(&dir.path().join(".cache/x.txt"), "z\n");
        assert!(quiet(&signals), "a dot-folder is not watched");
    }

    #[test]
    fn lost_events_rescan_the_folders() {
        let repo = Repo::init("main");
        repo.commit("first", &[("a.txt", Some("a\n"))]);
        let (watch, _signals) = watch(&repo.top);
        let (watched, refs, listing) = (watch.watched(), watch.refs(), watch.listing());
        lock(&watch._inner).watched.remove(&repo.top);
        let weak = Arc::downgrade(&watch._inner);
        assert!(react(&weak, Ok(DebouncedEventBatch::Rescan)));
        assert_eq!(watch.watched(), watched);
        assert!(watch.refs() > refs && watch.listing() > listing);
    }

    #[test]
    fn dropping_the_watch_stops_signals() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let (watch, signals) = watch(dir.path());
        drop(watch);
        crate::fixture::write(&dir.path().join("a.txt"), "a\n");
        assert!(quiet(&signals), "no signal after drop");
    }
}
