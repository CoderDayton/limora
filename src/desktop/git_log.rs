use super::git_diff::describe;
use git2::{BranchType, Oid, Repository};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
    sync::{LazyLock, Mutex, PoisonError},
    time::{Duration, SystemTime},
};

const CACHED_LINES: usize = 4096;

static LINES: LazyLock<Mutex<HashMap<Oid, (usize, usize)>>> = LazyLock::new(Default::default);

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

/// Most commits listed; older ones are left out.
pub const MAX_COMMITS: usize = 200;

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

/// The commits leading to HEAD, newest first; none outside a repository or
/// before the first commit.
pub fn log(cwd: &Path) -> Vec<Commit> {
    let Some(repo) = Repository::discover(cwd).ok() else {
        return Vec::new();
    };
    let Ok(mut walk) = repo.revwalk() else {
        return Vec::new();
    };
    if walk.push_head().is_err() || walk.simplify_first_parent().is_err() {
        return Vec::new();
    }
    let refs = refs(&repo);
    let unpushed = unpushed(&repo);
    let commits: Vec<_> = walk
        .flatten()
        .filter_map(|oid| repo.find_commit(oid).ok())
        .take(MAX_COMMITS)
        .collect();
    let mut known: HashMap<Oid, (usize, usize)> = {
        let lines = LINES.lock().unwrap_or_else(PoisonError::into_inner);
        commits
            .iter()
            .filter_map(|commit| Some((commit.id(), *lines.get(&commit.id())?)))
            .collect()
    };
    let counted: Vec<_> = commits
        .iter()
        .filter(|commit| !known.contains_key(&commit.id()))
        .map(|commit| (commit.id(), line_counts(&repo, commit)))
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
            let (added, removed) = known.get(&commit.id()).copied().unwrap_or_default();
            Commit {
                id: commit.id().to_string(),
                summary,
                author,
                time: SystemTime::UNIX_EPOCH
                    + Duration::from_secs(commit.time().seconds().max(0) as u64),
                merge: commit.parent_count() > 1,
                refs: refs.get(&commit.id()).cloned().unwrap_or_default(),
                unpushed: unpushed.contains(&commit.id()),
                added,
                removed,
            }
        })
        .collect()
}

fn line_counts(repo: &Repository, commit: &git2::Commit) -> (usize, usize) {
    let parent = commit.parent(0).ok().and_then(|parent| parent.tree().ok());
    commit
        .tree()
        .ok()
        .and_then(|tree| {
            repo.diff_tree_to_tree(parent.as_ref(), Some(&tree), None)
                .ok()
        })
        .and_then(|diff| diff.stats().ok())
        .map(|stats| (stats.insertions(), stats.deletions()))
        .unwrap_or_default()
}

fn refs(repo: &Repository) -> HashMap<Oid, Vec<Ref>> {
    let mut refs: HashMap<Oid, Vec<Ref>> = HashMap::new();
    let Ok(references) = repo.references() else {
        return refs;
    };
    for reference in references.flatten() {
        let kind = if reference.is_branch() {
            RefKind::Branch
        } else if reference.is_remote() {
            RefKind::Remote
        } else if reference.is_tag() {
            RefKind::Tag
        } else {
            continue;
        };
        let (Ok(name), Ok(commit)) = (reference.shorthand(), reference.peel_to_commit()) else {
            continue;
        };
        if kind == RefKind::Remote && name.ends_with("/HEAD") {
            continue;
        }
        refs.entry(commit.id()).or_default().push(Ref {
            name: name.to_owned(),
            kind,
        });
    }
    for list in refs.values_mut() {
        list.sort_by_key(|r| (r.kind as u8, r.name.clone()));
    }
    refs
}

fn unpushed(repo: &Repository) -> HashSet<Oid> {
    let ahead = || -> Option<HashSet<Oid>> {
        let head = repo.head().ok()?;
        let branch = repo
            .find_branch(head.shorthand().ok()?, BranchType::Local)
            .ok()?;
        let upstream = branch.upstream().ok()?.get().target()?;
        let mut walk = repo.revwalk().ok()?;
        walk.push_head().ok()?;
        walk.hide(upstream).ok()?;
        Some(walk.flatten().collect())
    };
    ahead().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use git2::Signature;

    /// A repository with one commit per `(message, file, text)`.
    fn repo(commits: &[(&str, &str, Option<&str>)]) -> anyhow::Result<tempfile::TempDir> {
        let dir = tempfile::tempdir()?;
        let repo = Repository::init(dir.path())?;
        let me = Signature::now("Ada", "ada@example.com")?;
        for (message, file, text) in commits {
            let mut index = repo.index()?;
            match text {
                Some(text) => {
                    std::fs::write(dir.path().join(file), text)?;
                    index.add_path(Path::new(file))?;
                }
                None => index.remove_path(Path::new(file))?,
            }
            index.write()?;
            let tree = repo.find_tree(index.write_tree()?)?;
            let parent = repo.head().ok().and_then(|head| head.peel_to_commit().ok());
            let parents: Vec<_> = parent.iter().collect();
            repo.commit(Some("HEAD"), &me, &me, message, &tree, &parents)?;
        }
        Ok(dir)
    }

    #[test]
    fn log_lists_newest_first_with_summary_and_author() -> anyhow::Result<()> {
        let dir = repo(&[
            ("feat: one\n\nbody", "a.txt", Some("1")),
            ("fix: two", "a.txt", Some("2")),
        ])?;
        let commits = log(dir.path());
        let summaries: Vec<_> = commits.iter().map(|c| c.summary.as_str()).collect();
        assert_eq!(summaries, ["fix: two", "feat: one"]);
        assert_eq!(commits[0].author, "Ada");
        assert!(!commits[0].merge);
        assert_eq!((commits[0].added, commits[0].removed), (1, 1));
        assert_eq!((commits[1].added, commits[1].removed), (1, 0));
        Ok(())
    }

    #[test]
    fn log_marks_refs_and_commits_not_pushed() -> anyhow::Result<()> {
        let dir = repo(&[
            ("one", "a.txt", Some("1")),
            ("two", "a.txt", Some("2")),
            ("three", "a.txt", Some("3")),
        ])?;
        let repo = Repository::open(dir.path())?;
        let commits = log(dir.path());
        let middle = repo.find_commit(Oid::from_str(&commits[1].id)?)?;
        repo.remote("origin", "https://example.invalid/repo.git")?;
        repo.reference("refs/remotes/origin/main", middle.id(), true, "test")?;
        repo.tag_lightweight("v1", middle.as_object(), false)?;
        let head = repo.head()?;
        let branch = head.shorthand().expect("a branch").to_owned();
        repo.find_branch(&branch, BranchType::Local)?
            .set_upstream(Some("origin/main"))?;

        let commits = log(dir.path());
        let unpushed: Vec<_> = commits.iter().map(|c| c.unpushed).collect();
        assert_eq!(unpushed, [true, false, false]);
        assert_eq!(
            commits[0].refs,
            [Ref {
                name: branch,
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
        Ok(())
    }

    #[test]
    fn no_repository_or_commit_has_no_history() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        assert!(log(dir.path()).is_empty());
        Repository::init(dir.path())?;
        assert!(log(dir.path()).is_empty());
        Ok(())
    }
}
