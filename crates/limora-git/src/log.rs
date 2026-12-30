use crate::{
    diff::{binary, commit_of, counts, describe},
    filter::Attributes,
    repo,
};
use gix::{
    Repository,
    bstr::{BStr, ByteSlice},
    hash::ObjectId,
    object::tree::{
        EntryKind, EntryMode,
        diff::{Action, Change},
    },
    refs::Category,
};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
    sync::{LazyLock, Mutex, PoisonError},
    time::{Duration, SystemTime},
};

const CACHED_LINES: usize = 4096;

static LINES: LazyLock<Mutex<HashMap<ObjectId, (usize, usize)>>> = LazyLock::new(Default::default);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefKind {
    Branch,
    Remote,
    Tag,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ref {
    pub name: String,
    pub kind: RefKind,
}

/// Commits listed at first; more are read a page at a time.
pub const PAGE: usize = 50;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Commit {
    pub id: String,
    pub summary: String,
    pub author: String,
    pub time: SystemTime,
    /// It joins another branch in.
    pub merge: bool,
    pub refs: Vec<Ref>,
    pub unpushed: bool,
    pub added: usize,
    pub removed: usize,
}

/// The first line of the message of the commit at HEAD.
pub fn subject(cwd: &Path) -> Option<String> {
    let repo = gix::discover(cwd).ok()?;
    let commit = repo.head_commit().ok()?;
    Some(describe(&commit).0).filter(|subject| !subject.is_empty())
}

/// Up to `limit` of the commits leading to HEAD, newest first; none outside a
/// repository or before the first commit.
pub fn log(cwd: &Path, limit: usize) -> Vec<Commit> {
    let Some(repo) = gix::discover(cwd).ok() else {
        return Vec::new();
    };
    let Ok(head) = repo.head_id() else {
        return Vec::new();
    };
    let Ok(walk) = repo.rev_walk([head.detach()]).first_parent_only().all() else {
        return Vec::new();
    };
    let refs = refs(&repo);
    let unpushed = unpushed(&repo);
    let commits: Vec<_> = walk
        .flatten()
        .filter_map(|info| info.object().ok())
        .take(limit)
        .collect();
    let mut known: HashMap<ObjectId, (usize, usize)> = {
        let lines = LINES.lock().unwrap_or_else(PoisonError::into_inner);
        commits
            .iter()
            .filter_map(|commit| Some((commit.id, *lines.get(&commit.id)?)))
            .collect()
    };
    let mut attributes = None;
    let counted: Vec<_> = commits
        .iter()
        .filter(|commit| !known.contains_key(&commit.id))
        .map(|commit| (commit.id, line_counts(&repo, commit, &mut attributes)))
        .collect();
    if !counted.is_empty() {
        let mut lines = LINES.lock().unwrap_or_else(PoisonError::into_inner);
        if lines.len() + counted.len() > CACHED_LINES {
            lines.clear();
        }
        lines.extend(counted.iter().copied());
    }
    known.extend(counted);
    commits
        .into_iter()
        .map(|commit| {
            let (summary, author) = describe(&commit);
            let (added, removed) = known.get(&commit.id).copied().unwrap_or_default();
            let seconds = commit.time().map_or(0, |time| time.seconds);
            Commit {
                id: commit.id.to_string(),
                summary,
                author,
                time: SystemTime::UNIX_EPOCH + Duration::from_secs(seconds.max(0) as u64),
                merge: repo::parents(&commit).len() > 1,
                refs: refs.get(&commit.id).cloned().unwrap_or_default(),
                unpushed: unpushed.contains(&commit.id),
                added,
                removed,
            }
        })
        .collect()
}

fn line_counts(
    repo: &Repository,
    commit: &gix::Commit<'_>,
    attributes: &mut Option<Option<Attributes>>,
) -> (usize, usize) {
    let attributes = attributes.get_or_insert_with(|| {
        let index = repo.index_or_empty().ok()?;
        Attributes::new(repo, &index)
    });
    let Ok(tree) = commit.tree() else {
        return (0, 0);
    };
    let parent = repo::parent_tree(commit).unwrap_or_else(|| repo.empty_tree());
    let Ok(mut changes) = parent.changes() else {
        return (0, 0);
    };
    changes.options(|options| {
        options.track_rewrites(None);
    });
    let mut total = (0, 0);
    let mut add =
        |path: &BStr, old: Option<(EntryMode, ObjectId)>, new: Option<(EntryMode, ObjectId)>| {
            let (old, new) = (content(repo, old), content(repo, new));
            let forced = attributes
                .as_mut()
                .and_then(|attributes| attributes.binary(repo, path));
            if forced.unwrap_or_else(|| binary(&old) || binary(&new)) {
                return;
            }
            let (added, removed) = counts(&old, &new);
            total.0 += added;
            total.1 += removed;
        };
    let walked = changes.for_each_to_obtain_tree(&tree, |change| {
        match change {
            Change::Addition {
                entry_mode,
                id,
                location,
                ..
            } => add(location, None, Some((entry_mode, id.detach()))),
            Change::Deletion {
                entry_mode,
                id,
                location,
                ..
            } => add(location, Some((entry_mode, id.detach())), None),
            Change::Modification {
                previous_entry_mode,
                previous_id,
                entry_mode,
                id,
                location,
            } => {
                let old = Some((previous_entry_mode, previous_id.detach()));
                let new = Some((entry_mode, id.detach()));
                if class(previous_entry_mode) == class(entry_mode) {
                    add(location, old, new);
                } else {
                    add(location, old, None);
                    add(location, None, new);
                }
            }
            Change::Rewrite { .. } => {}
        }
        Ok(Action::Continue(()))
    });
    walked.map_or((0, 0), |_| total)
}

fn class(mode: EntryMode) -> Option<u8> {
    match mode.kind() {
        EntryKind::Tree => None,
        EntryKind::Commit => Some(2),
        EntryKind::Link => Some(1),
        EntryKind::Blob | EntryKind::BlobExecutable => Some(0),
    }
}

fn content(repo: &Repository, side: Option<(EntryMode, ObjectId)>) -> Vec<u8> {
    match side {
        Some((mode, id)) if mode.is_commit() => format!("Subproject commit {id}\n").into_bytes(),
        Some((mode, id)) if !mode.is_tree() => repo
            .find_object(id)
            .map(|object| object.detach().data)
            .unwrap_or_default(),
        _ => Vec::new(),
    }
}

fn refs(repo: &Repository) -> HashMap<ObjectId, Vec<Ref>> {
    let mut refs: HashMap<ObjectId, Vec<Ref>> = HashMap::new();
    let Ok(platform) = repo.references() else {
        return refs;
    };
    let Ok(all) = platform.all() else {
        return refs;
    };
    for reference in all.flatten() {
        let kind = match reference.name().category() {
            Some(Category::LocalBranch) => RefKind::Branch,
            Some(Category::RemoteBranch) => RefKind::Remote,
            Some(Category::Tag) => RefKind::Tag,
            _ => continue,
        };
        let Ok(name) = reference.name().shorten().to_str().map(str::to_owned) else {
            continue;
        };
        if kind == RefKind::Remote && name.ends_with("/HEAD") {
            continue;
        }
        let Some(commit) = commit_of(repo, reference) else {
            continue;
        };
        refs.entry(commit).or_default().push(Ref { name, kind });
    }
    for list in refs.values_mut() {
        list.sort_by_key(|r| (r.kind as u8, r.name.clone()));
    }
    refs
}

fn unpushed(repo: &Repository) -> HashSet<ObjectId> {
    let ahead = || -> Option<HashSet<ObjectId>> {
        let name = repo::branch(repo)?;
        let upstream = repo::upstream(repo, name.as_ref())?;
        let head = repo.head_id().ok()?.detach();
        let walk = repo.rev_walk([head]).with_hidden([upstream]).all().ok()?;
        Some(walk.flatten().map(|info| info.id).collect())
    };
    ahead().unwrap_or_default()
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture::Repo;

    fn repo(commits: &[(&str, &str, Option<&str>)]) -> Repo {
        let repo = Repo::init("main");
        for (message, file, text) in commits {
            repo.commit(message, &[(file, *text)]);
        }
        repo
    }

    #[test]
    fn log_lists_newest_first_with_summary_and_author() {
        let repo = repo(&[
            ("feat: one\n\nbody", "a.txt", Some("1")),
            ("fix: two", "a.txt", Some("2")),
        ]);
        let commits = log(&repo.top, PAGE);
        let summaries: Vec<_> = commits.iter().map(|c| c.summary.as_str()).collect();
        assert_eq!(summaries, ["fix: two", "feat: one"]);
        assert_eq!(commits[0].author, "Ada");
        assert!(!commits[0].merge);
        assert_eq!((commits[0].added, commits[0].removed), (1, 1));
        assert_eq!((commits[1].added, commits[1].removed), (1, 0));
    }

    #[test]
    fn log_marks_refs_and_commits_not_pushed() {
        let repo = repo(&[
            ("one", "a.txt", Some("1")),
            ("two", "a.txt", Some("2")),
            ("three", "a.txt", Some("3")),
        ]);
        let commits = log(&repo.top, PAGE);
        let middle = commits[1].id.clone();
        repo.git(&[
            "remote",
            "add",
            "origin",
            "https://example.invalid/repo.git",
        ]);
        repo.git(&["update-ref", "refs/remotes/origin/main", &middle]);
        repo.git(&["tag", "v1", &middle]);
        repo.git(&["branch", "-q", "--set-upstream-to=origin/main"]);

        let commits = log(&repo.top, PAGE);
        let unpushed: Vec<_> = commits.iter().map(|c| c.unpushed).collect();
        assert_eq!(unpushed, [true, false, false]);
        assert_eq!(
            commits[0].refs,
            [Ref {
                name: "main".into(),
                kind: RefKind::Branch
            }]
        );
        let names: Vec<_> = commits[1]
            .refs
            .iter()
            .map(|r| (r.kind, r.name.as_str()))
            .collect();
        assert_eq!(
            names,
            [(RefKind::Remote, "origin/main"), (RefKind::Tag, "v1")]
        );
        assert!(commits[2].refs.is_empty());
    }

    #[test]
    fn a_merge_is_marked_and_history_follows_the_first_parent() {
        let repo = repo(&[("one", "a.txt", Some("1\n"))]);
        repo.git(&["checkout", "-q", "-b", "side"]);
        repo.commit("side", &[("b.txt", Some("b\n"))]);
        repo.git(&["checkout", "-q", "main"]);
        repo.commit("two", &[("a.txt", Some("2\n"))]);
        repo.git(&["merge", "-q", "--no-ff", "-m", "merge side", "side"]);
        let commits = log(&repo.top, PAGE);
        let summaries: Vec<_> = commits.iter().map(|c| c.summary.as_str()).collect();
        assert_eq!(summaries, ["merge side", "two", "one"]);
        assert!(commits[0].merge);
        assert_eq!((commits[0].added, commits[0].removed), (1, 0));
    }

    #[test]
    fn no_repository_or_commit_has_no_history() {
        let dir = tempfile::tempdir().expect("a temp dir");
        assert!(log(dir.path(), PAGE).is_empty());
        let repo = Repo::init("main");
        assert!(log(&repo.top, PAGE).is_empty());
    }
}
