use super::toplevel;
use crate::desktop::spaces::{Maker, Saved, Spaces};
use limora_git::worktree::{self, Listing};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex, PoisonError},
    time::{Duration, Instant},
};

const BACKSTOP: Duration = Duration::from_secs(60);
const STARTS: usize = 256;

pub type Signals = HashMap<PathBuf, (u64, u64)>;

#[derive(Clone, Debug, Default)]
pub struct Gather {
    pub signals: Signals,
    pub show_new: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Worktree {
    pub id: String,
    pub path: PathBuf,
    pub main: bool,
    pub branch: Option<String>,
    pub head: Option<String>,
    pub locked: bool,
    pub prunable: bool,
    pub hidden: bool,
    pub new: bool,
    pub name: Option<String>,
    /// In the system's temporary folder, where agents make throwaway ones.
    pub temporary: bool,
    pub maker: Option<Maker>,
    pub sessions: Vec<String>,
}

fn temporary(path: &Path) -> bool {
    static ROOTS: LazyLock<Vec<PathBuf>> = LazyLock::new(|| {
        [
            std::env::temp_dir(),
            "/tmp".into(),
            "/var/tmp".into(),
            "/var/folders".into(),
        ]
        .into_iter()
        .filter_map(|root| root.canonicalize().ok())
        .collect()
    });
    ROOTS.iter().any(|root| path.starts_with(root))
}

impl Worktree {
    pub fn label(&self) -> String {
        if let Some(name) = &self.name {
            return name.clone();
        }
        match (&self.branch, &self.head) {
            (Some(branch), _) => branch.clone(),
            (None, Some(head)) => head.chars().take(8).collect(),
            (None, None) => super::folder_name(&self.path),
        }
    }
}

struct Cached {
    at: Instant,
    signal: Option<(u64, u64)>,
    listing: Listing,
    reads: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Start {
    pub identity: Option<PathBuf>,
    pub top: PathBuf,
}

#[derive(Default)]
struct Cache {
    commons: HashMap<PathBuf, (Instant, Option<PathBuf>)>,
    listings: HashMap<PathBuf, Cached>,
    starts: HashMap<PathBuf, (Instant, Start)>,
    seen: HashMap<PathBuf, Instant>,
    ids: HashMap<(PathBuf, PathBuf), String>,
}

static CACHE: Mutex<Option<Cache>> = Mutex::new(None);

fn with<T>(work: impl FnOnce(&mut Cache) -> T) -> T {
    let mut cache = CACHE.lock().unwrap_or_else(PoisonError::into_inner);
    work(cache.get_or_insert_with(Cache::default))
}

/// Forget every cached worktree listing.
pub(crate) fn clear_cache() {
    *CACHE.lock().unwrap_or_else(PoisonError::into_inner) = None;
}

fn common_of(cache: &mut Cache, path: &Path) -> Option<PathBuf> {
    if let Some((at, common)) = cache.commons.get(path)
        && at.elapsed() < BACKSTOP
    {
        return common.clone();
    }
    let common = worktree::identity(path);
    cache
        .commons
        .insert(path.to_owned(), (Instant::now(), common.clone()));
    common
}

pub(super) fn listing(path: &Path, signals: &Signals, since: Option<Instant>) -> Option<Listing> {
    with(|cache| {
        let common = common_of(cache, path)?;
        let signal = signals.get(&common).copied();
        if let Some(cached) = cache.listings.get(&common) {
            let age = cached.at.elapsed();
            let current = signal.is_none_or(|signal| cached.signal == Some(signal));
            let keep = match since {
                Some(since) => cached.at >= since,
                None => age < BACKSTOP && current,
            };
            if keep {
                return Some(cached.listing.clone());
            }
        }
        let reads = cache.listings.get(&common).map_or(0, |cached| cached.reads) + 1;
        let Some(listing) = worktree::list(path) else {
            let cached = cache.listings.get_mut(&common)?;
            cached.at = Instant::now();
            cached.reads = reads;
            cached.listing.complete = false;
            return Some(cached.listing.clone());
        };
        cache
            .starts
            .retain(|_, (_, start)| start.identity.as_ref() != Some(&common));
        cache.listings.insert(
            common,
            Cached {
                at: Instant::now(),
                signal,
                listing: listing.clone(),
                reads,
            },
        );
        Some(listing)
    })
}

#[cfg(test)]
pub(super) fn reads(common: &Path) -> u64 {
    with(|cache| cache.listings.get(common).map_or(0, |cached| cached.reads))
}

pub(super) fn start(path: &Path) -> Start {
    with(|cache| {
        if let Some((at, start)) = cache.starts.get(path)
            && at.elapsed() < BACKSTOP
        {
            return start.clone();
        }
        let start = Start {
            identity: worktree::identity(path),
            top: worktree::main_checkout(path)
                .or_else(|| toplevel(path))
                .unwrap_or_else(|| path.to_owned()),
        };
        if cache.starts.len() >= STARTS {
            cache.starts.clear();
        }
        cache
            .starts
            .insert(path.to_owned(), (Instant::now(), start.clone()));
        start
    })
}

pub(super) fn seen(start: &Path) -> Instant {
    with(|cache| {
        if cache.seen.len() >= STARTS {
            cache.seen.clear();
        }
        *cache
            .seen
            .entry(start.to_owned())
            .or_insert_with(Instant::now)
    })
}

pub(super) fn id(space: &Path, path: &Path) -> String {
    with(|cache| {
        cache
            .ids
            .entry((space.to_owned(), path.to_owned()))
            .or_insert_with(|| uuid::Uuid::new_v4().to_string())
            .clone()
    })
}

pub(super) fn saved_ids(stored: &Spaces) {
    let saved = |(space, path): &(PathBuf, PathBuf)| {
        stored
            .spaces
            .iter()
            .any(|saved| &saved.path == space && saved.worktrees.iter().any(|w| &w.path == path))
    };
    with(|cache| cache.ids.retain(|key, _| !saved(key)));
}

pub(super) fn found(path: &Path, listing: Option<&Listing>, owns_linked: bool) -> Vec<PathBuf> {
    let Some(listing) = listing else {
        return vec![path.to_owned()];
    };
    let home = listing
        .holding(path)
        .map_or_else(|| path.to_owned(), |worktree| worktree.path.clone());
    let mut paths = vec![home];
    if owns_linked {
        for worktree in listing.checkouts() {
            if !paths.contains(&worktree.path) && worktree.path.join(".git").exists() {
                paths.push(worktree.path.clone());
            }
        }
    }
    paths
}

pub(super) fn join(saved: &Saved, paths: &[PathBuf], listing: Option<&Listing>) -> Vec<Worktree> {
    paths
        .iter()
        .map(|path| {
            let row = listing
                .and_then(|listing| listing.checkouts().find(|worktree| &worktree.path == path));
            let kept = saved.worktree(path);
            Worktree {
                id: kept.map_or_else(|| id(&saved.path, path), |kept| kept.id.clone()),
                path: path.clone(),
                main: row.is_none_or(|row| row.main),
                branch: row.and_then(|row| row.branch.clone()),
                head: row.and_then(|row| row.head.clone()),
                locked: row.is_some_and(|row| row.locked),
                prunable: row.is_some_and(|row| row.prunable),
                hidden: kept.is_some_and(|kept| kept.hidden),
                new: kept.is_some_and(|kept| kept.new),
                name: kept.and_then(|kept| kept.name.clone()),
                temporary: temporary(path),
                maker: kept.and_then(|kept| kept.maker.clone()),
                sessions: Vec::new(),
            }
        })
        .collect()
}

pub(super) fn holding(worktrees: &[Worktree], start: &Path) -> usize {
    worktrees
        .iter()
        .enumerate()
        .filter(|(_, worktree)| start.starts_with(&worktree.path))
        .max_by_key(|(_, worktree)| worktree.path.components().count())
        .map_or(0, |(at, _)| at)
}

pub(super) fn repositories(listings: &[Option<&Listing>], paths: &[&Path]) -> Vec<bool> {
    let mut owners: HashMap<&Path, usize> = HashMap::new();
    for (at, listing) in listings.iter().enumerate() {
        let Some(listing) = listing else {
            continue;
        };
        let main = |space: usize| listing.main().is_some_and(|main| main.path == paths[space]);
        owners
            .entry(&listing.common)
            .and_modify(|first| {
                if !main(*first) && main(at) {
                    *first = at;
                }
            })
            .or_insert(at);
    }
    (0..listings.len())
        .map(|at| owners.values().any(|&owner| owner == at))
        .collect()
}
