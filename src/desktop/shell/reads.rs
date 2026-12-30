use super::Shell;
use crate::desktop::{
    files::tabs::Doc,
    git::diff::Source,
    views::diff::parse_key,
    workspace::{self, Details, Query, Snapshot, Space, Target},
};
use gpui::Context;
use limora_git::watch::Watch;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

const BACKSTOP: Duration = Duration::from_secs(60);
const POLL: Duration = Duration::from_secs(3);
pub(crate) const SHOW_NEW: &str = "sidebar.show_new_worktrees";

#[derive(Default)]
struct Slot {
    watch: Option<Watch>,
    failures: u32,
}

type Checked = (Option<u64>, Instant);

pub(crate) struct Reads {
    running: bool,
    again: bool,
    target: Option<Target>,
    wake: async_channel::Sender<()>,
    woken: Option<async_channel::Receiver<()>>,
    listed: async_channel::Sender<()>,
    relist: Option<async_channel::Receiver<()>>,
    watches: HashMap<PathBuf, Slot>,
    repositories: HashMap<PathBuf, Slot>,
    stamps: HashMap<PathBuf, u64>,
    history: HashMap<String, Checked>,
    details: Arc<Mutex<Details>>,
    detailing: bool,
}

impl Default for Reads {
    fn default() -> Self {
        let (wake, woken) = async_channel::bounded(1);
        let (listed, relist) = async_channel::bounded(1);
        Self {
            running: false,
            again: false,
            target: None,
            wake,
            woken: Some(woken),
            listed,
            relist: Some(relist),
            watches: HashMap::new(),
            repositories: HashMap::new(),
            stamps: HashMap::new(),
            history: HashMap::new(),
            details: Default::default(),
            detailing: false,
        }
    }
}

fn roots(target: &Target) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    for folder in target.folders().filter(|folder| folder.is_dir()) {
        let root = limora_git::toplevel(folder).unwrap_or_else(|| folder.clone());
        if !roots.contains(&root) {
            roots.push(root);
        }
    }
    roots
}

fn uncommitted<'a>(keys: impl IntoIterator<Item = &'a String>) -> Vec<(String, PathBuf)> {
    keys.into_iter()
        .filter_map(|key| match parse_key(key)? {
            (cwd, Source::Uncommitted) => Some((key.clone(), cwd.to_owned())),
            _ => None,
        })
        .collect()
}

fn in_repository(tabs: Vec<(String, PathBuf)>, top: &Path) -> Vec<String> {
    tabs.into_iter()
        .filter(|(_, cwd)| limora_git::toplevel(cwd).as_deref() == Some(top))
        .map(|(key, _)| key)
        .collect()
}

fn repositories(spaces: &[Space]) -> Vec<PathBuf> {
    let mut commons: Vec<PathBuf> = Vec::new();
    for common in spaces.iter().filter_map(|space| space.common.as_ref()) {
        if !commons.contains(common) {
            commons.push(common.clone());
        }
    }
    commons
}

fn moved(previous: Option<u64>, now: u64) -> bool {
    previous.is_some_and(|previous| previous != now)
}

fn backoff(failures: u32) -> Duration {
    match failures {
        0 | 1 => Duration::from_secs(5),
        2 => Duration::from_secs(30),
        _ => BACKSTOP,
    }
}

fn due(last: Option<&Checked>, refs: Option<u64>, now: Instant) -> bool {
    match (last, refs) {
        (None, _) => true,
        (Some((seen, _)), Some(refs)) => *seen != Some(refs),
        (Some((_, at)), None) => now.duration_since(*at) >= BACKSTOP,
    }
}

impl Shell {
    pub(crate) fn query(&self) -> Query {
        Query {
            root: self.root.clone(),
            floating: self.floating.clone(),
            focus: self.focus.clone(),
            reported: self.status.reported.clone(),
            space: self.space_path.clone(),
            expanded: self.expanded.clone(),
            cwds: self.cwds.clone(),
            commits: if self.files_view == crate::desktop::files::FilesView::History {
                self.git_panel.limit
            } else {
                0
            },
            lines: self.files_view == crate::desktop::files::FilesView::Changes,
            listed: self.signals(),
            show_new: self.settings.flag(SHOW_NEW),
        }
    }

    fn signals(&self) -> workspace::Signals {
        let mut signals = workspace::Signals::new();
        for watch in self
            .reads
            .watches
            .values()
            .chain(self.reads.repositories.values())
            .filter_map(|slot| slot.watch.as_ref())
        {
            let Some(common) = watch.common() else {
                continue;
            };
            let signal = (watch.id(), watch.listing());
            signals
                .entry(common)
                .and_modify(|kept| *kept = (*kept).min(signal))
                .or_insert(signal);
        }
        signals
    }

    pub(crate) fn listen_for_changes(&mut self, cx: &mut Context<Self>) {
        let (Some(woken), Some(relist)) = (self.reads.woken.take(), self.reads.relist.take())
        else {
            return;
        };
        cx.spawn(async move |this, cx| {
            while relist.recv().await.is_ok() {
                if this
                    .update(cx, |this, cx| this.refresh_sessions(cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            while woken.recv().await.is_ok() {
                if this.update(cx, |this, cx| this.read_soon(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(BACKSTOP).await;
                if this.update(cx, |this, cx| this.read_soon(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(POLL).await;
                let polled = this.update(cx, |this, cx| {
                    let capped = this
                        .reads
                        .watches
                        .values()
                        .any(|slot| slot.watch.as_ref().is_some_and(Watch::capped));
                    if capped {
                        this.read_soon(cx);
                    }
                });
                if polled.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    pub(crate) fn due_commit_diffs(&mut self) -> Vec<(String, PathBuf, String)> {
        let diffs = self.commit_diffs();
        let now = Instant::now();
        self.reads
            .history
            .retain(|key, _| diffs.iter().any(|(open, ..)| open == key));
        let mut out = Vec::new();
        for diff in diffs {
            let refs = self.refs_for(&diff.1);
            if due(self.reads.history.get(&diff.0), refs, now) {
                self.reads.history.insert(diff.0.clone(), (refs, now));
                out.push(diff);
            }
        }
        out
    }

    pub(crate) fn refs_for(&self, cwd: &Path) -> Option<u64> {
        self.reads
            .watches
            .values()
            .filter_map(|slot| slot.watch.as_ref())
            .map(|watch| (watch.top(), watch))
            .filter(|(top, _)| cwd.starts_with(top))
            .max_by_key(|(top, _)| top.as_os_str().len())
            .map(|(_, watch)| watch.refs())
    }

    pub(crate) fn read_soon(&mut self, cx: &mut Context<Self>) {
        if self.reads.running {
            self.reads.again = true;
            return;
        }
        self.reads.running = true;
        let query = self.query();
        let target = workspace::target(&query, &self.snapshot);
        self.reads.target = Some(target.clone());
        let tabs = uncommitted(
            self.editors
                .iter()
                .filter(|(_, tab)| matches!(tab.view, Doc::Diff(_)))
                .map(|(key, _)| key),
        );
        cx.spawn(async move |this, cx| {
            let (snapshot, roots, top, tabs) = cx
                .background_executor()
                .spawn(async move {
                    let snapshot = workspace::read(&query, &target);
                    let top = snapshot
                        .git
                        .repository
                        .then(|| snapshot.cwd.as_deref().and_then(limora_git::toplevel))
                        .flatten();
                    let tabs = top
                        .as_deref()
                        .map(|top| in_repository(tabs, top))
                        .unwrap_or_default();
                    (snapshot, roots(&target), top, tabs)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.reads.running = false;
                if let Some(top) = top {
                    let now = snapshot.git.stamp();
                    if moved(this.reads.stamps.insert(top, now), now) {
                        this.reload_diffs(&tabs, cx);
                    }
                }
                this.apply_read(snapshot);
                this.watch_roots(roots, cx);
                this.follow_pulls(cx);
                cx.notify();
                if std::mem::take(&mut this.reads.again) {
                    this.read_soon(cx);
                }
            });
        })
        .detach();
    }

    /// Read what the open spaces' linked worktrees show beside their names.
    pub(crate) fn read_worktrees(&mut self, cx: &mut Context<Self>) {
        if self.reads.detailing {
            return;
        }
        let focused = self.current_space().map(|space| space.path.clone());
        let spaces: Vec<Space> = self
            .snapshot
            .spaces
            .iter()
            .filter(|space| {
                let focused = Some(&space.path) == focused.as_ref();
                space.worktrees.len() > 1 && (focused || self.unfolded.contains(&space.path))
            })
            .cloned()
            .collect();
        if spaces.is_empty() {
            return;
        }
        self.reads.detailing = true;
        let (details, root) = (self.reads.details.clone(), self.root.clone());
        cx.spawn(async move |this, cx| {
            let (read, found) = cx
                .background_executor()
                .spawn(async move {
                    let mut details = details.lock().unwrap_or_else(PoisonError::into_inner);
                    details.read(&root, &spaces)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.reads.detailing = false;
                let shown = &this.snapshot.spaces;
                this.worktree_details.retain(|path, _| {
                    let mut worktrees = shown.iter().flat_map(|space| &space.worktrees);
                    worktrees.any(|worktree| &worktree.path == path)
                });
                this.worktree_details.extend(read);
                if found {
                    this.refresh_sessions(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn read_if_moved(&mut self, cx: &mut Context<Self>) {
        let target = workspace::target(&self.query(), &self.snapshot);
        if self.reads.target.as_ref() != Some(&target) {
            self.read_soon(cx);
        }
    }

    fn apply_read(&mut self, mut read: Snapshot) {
        if let Some((path, git)) = read.space_git.take() {
            self.space_git.insert(path, git);
        }
        let snapshot = &mut self.snapshot;
        snapshot.cwd = read.cwd;
        snapshot.cwd_git = read.cwd_git;
        snapshot.git = read.git;
        snapshot.files = read.files;
        snapshot.commits = read.commits;
        snapshot.commits_read = read.commits_read;
        self.git_panel.loading_more = false;
        self.follow_files_folder();
    }

    fn reload_diffs(&mut self, keys: &[String], cx: &mut Context<Self>) {
        for key in keys {
            if let Some(Doc::Diff(view)) = self.editors.get(key).map(|tab| &tab.view) {
                view.update(cx, |view, cx| view.reload(cx));
            }
        }
    }

    fn watch_roots(&mut self, roots: Vec<PathBuf>, cx: &mut Context<Self>) {
        self.reads.watches.retain(|root, _| roots.contains(root));
        for root in roots {
            if self.reads.watches.contains_key(&root) {
                continue;
            }
            self.reads.watches.insert(root.clone(), Slot::default());
            self.start_watch(root, false, cx);
        }
    }

    pub(crate) fn watch_repositories(&mut self, cx: &mut Context<Self>) {
        let commons = repositories(&self.snapshot.spaces);
        self.reads
            .repositories
            .retain(|common, _| commons.contains(common));
        for common in commons {
            if self.reads.repositories.contains_key(&common) {
                continue;
            }
            self.reads
                .repositories
                .insert(common.clone(), Slot::default());
            self.start_watch(common, true, cx);
        }
    }

    fn slot(&mut self, root: &Path, repository: bool) -> Option<&mut Slot> {
        match repository {
            true => self.reads.repositories.get_mut(root),
            false => self.reads.watches.get_mut(root),
        }
    }

    fn start_watch(&mut self, root: PathBuf, repository: bool, cx: &mut Context<Self>) {
        let wake = match repository {
            true => self.reads.listed.clone(),
            false => self.reads.wake.clone(),
        };
        cx.spawn(async move |this, cx| {
            let folder = root.clone();
            let made = cx
                .background_executor()
                .spawn(async move {
                    let signal = move || {
                        let _ = wake.try_send(());
                    };
                    match repository {
                        true => Watch::repository(&folder, signal).ok(),
                        false => Watch::new(&folder, signal).ok(),
                    }
                })
                .await;
            let wait = this.update(cx, |this, cx| {
                let slot = this.slot(&root, repository)?;
                if slot.watch.is_some() {
                    return None;
                }
                if made.is_some() {
                    slot.watch = made;
                    if !repository {
                        this.read_soon(cx);
                    }
                    return None;
                }
                slot.failures += 1;
                Some(backoff(slot.failures))
            });
            let Ok(Some(wait)) = wait else {
                return;
            };
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |this, cx| {
                if this
                    .slot(&root, repository)
                    .is_some_and(|slot| slot.watch.is_none())
                {
                    this.start_watch(root, repository, cx);
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::{BACKSTOP, backoff, due, in_repository, moved, repositories, uncommitted};
    use crate::desktop::{git::diff::Source, views::diff::key, workspace::Space};
    use std::{
        path::PathBuf,
        time::{Duration, Instant},
    };

    #[test]
    fn each_repository_of_the_saved_spaces_is_watched_once() {
        let space = |path: &str, common: Option<&str>| Space {
            name: path.into(),
            icon: None,
            path: path.into(),
            sessions: Vec::new(),
            worktrees: Vec::new(),
            common: common.map(PathBuf::from),
        };
        let spaces = [
            space("/a", Some("/a/.git")),
            space("/plain", None),
            space("/a/sub", Some("/a/.git")),
            space("/b", Some("/b/.git")),
        ];
        assert_eq!(
            repositories(&spaces),
            [PathBuf::from("/a/.git"), PathBuf::from("/b/.git")]
        );
        assert!(repositories(&spaces[1..2]).is_empty());
    }

    #[test]
    fn a_failed_watch_retries_after_5_then_30_then_every_60_seconds() {
        let waits: Vec<u64> = (1..=5)
            .map(|failures| backoff(failures).as_secs())
            .collect();
        assert_eq!(waits, [5, 30, 60, 60, 60]);
    }

    #[test]
    fn a_commit_diff_rechecks_history_only_when_refs_move() {
        let start = Instant::now();
        let soon = start + Duration::from_secs(3);
        let late = start + BACKSTOP;
        assert!(due(None, Some(4), start));
        assert!(due(None, None, start));
        assert!(!due(Some(&(Some(4), start)), Some(4), late));
        assert!(due(Some(&(Some(4), start)), Some(5), soon));
        assert!(due(Some(&(Some(4), start)), None, late));
        assert!(!due(Some(&(None, start)), None, soon));
        assert!(due(Some(&(None, start)), Some(4), soon));
    }

    #[test]
    fn only_uncommitted_diffs_of_the_changed_repository_reload() {
        let dir = tempfile::tempdir().unwrap();
        let top = dir.path().canonicalize().unwrap().join("repo");
        let other = dir.path().canonicalize().unwrap().join("plain");
        std::fs::create_dir_all(top.join("src")).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        let made = std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(&top)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .status()
            .unwrap();
        assert!(made.success());
        let here = key(&top.join("src"), &Source::Uncommitted);
        let keys = [
            here.clone(),
            key(&top, &Source::Commit("abc123".into())),
            key(&other, &Source::Uncommitted),
            "/some/file.rs".to_owned(),
        ];
        assert_eq!(in_repository(uncommitted(&keys), &top), [here]);
        assert!(!moved(None, 1));
        assert!(!moved(Some(1), 1));
        assert!(moved(Some(1), 2));
    }
}
