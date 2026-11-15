use crate::{
    delta::{self, Reader, Untracked},
    repo::{self, repository, workdir},
};
use gix::Repository;
use std::path::Path;

/// The open space's branch and uncommitted edits to files git tracks, as
/// `git diff HEAD` counts them; new files are not counted.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    pub branch: Option<String>,
    /// Tracked files with edits, and the lines added and removed in them.
    pub files: usize,
    pub added: usize,
    pub removed: usize,
    pub stashes: usize,
    pub ahead: usize,
    pub behind: usize,
}

/// The current branch, the short commit on a detached HEAD, or the branch
/// the first commit will start.
fn branch(repo: &Repository) -> Option<String> {
    let head = repo.head().ok()?;
    if let Some(name) = head.referent_name() {
        if name.category() == Some(gix::refs::Category::LocalBranch) {
            return Some(name.shorten().to_string());
        }
        if head.is_unborn() {
            let full = name.as_bstr();
            return full
                .strip_prefix(b"refs/heads/")
                .map(|rest| String::from_utf8_lossy(rest).into_owned());
        }
    }
    let id = head.id()?;
    Some(id.shorten_or_id().to_string())
}

fn stashes(repo: &Repository) -> usize {
    repo.find_reference("refs/stash")
        .ok()
        .and_then(|stash| Some(stash.log_iter().all().ok()??.count()))
        .unwrap_or(0)
}

fn ahead_behind(repo: &Repository) -> Option<(usize, usize)> {
    let name = repo::branch(repo)?;
    let head = repo.head_id().ok()?.detach();
    let upstream = repo::upstream(repo, name.as_ref())?;
    let count = |from, hidden| -> Option<usize> {
        Some(
            repo.rev_walk([from])
                .with_hidden([hidden])
                .all()
                .ok()?
                .count(),
        )
    };
    Some((count(head, upstream)?, count(upstream, head)?))
}

/// The branch and the changes since the last commit inside `path`, which
/// may be a folder within a larger repository.
pub fn summary(path: &Path) -> Option<Summary> {
    let repo = repository(path)?;
    let stashes = stashes(&repo);
    let (ahead, behind) = ahead_behind(&repo).unwrap_or((0, 0));
    let top = workdir(&repo)?;
    let inside = path
        .strip_prefix(&top)
        .ok()
        .filter(|inside| !inside.as_os_str().is_empty());
    let mut git = Summary {
        branch: branch(&repo),
        stashes,
        ahead,
        behind,
        ..Summary::default()
    };
    let Ok(deltas) = delta::uncommitted(&repo, Untracked::No, false) else {
        return Some(git);
    };
    let reader = Reader::new(&repo, top.clone());
    for delta in deltas
        .iter()
        .filter(|delta| inside.is_none_or(|inside| delta::within(delta.path(), inside)))
    {
        let (added, removed) = reader.counts(delta);
        git.files += 1;
        git.added += added;
        git.removed += removed;
    }
    Some(git)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture::Repo;

    #[test]
    fn space_counts_tracked_edits_apart_from_new_files() {
        let repo = Repo::init("main");
        repo.commit("first", &[("a.txt", Some("1\n2\n3\n"))]);
        repo.write("a.txt", "1\nX\n3\n");
        repo.write("new.txt", "a\nb\n");
        repo.write("sub/s.txt", "x\ny\nz\n");

        let whole = summary(&repo.top).expect("a repository");
        assert_eq!(whole.branch.as_deref(), Some("main"));
        assert_eq!((whole.added, whole.removed), (1, 1));
        assert_eq!(whole.files, 1);
        let sub = summary(&repo.top.join("sub")).expect("a repository");
        assert_eq!((sub.added, sub.removed), (0, 0));
        assert_eq!(sub.files, 0);
    }

    #[test]
    fn space_without_commits_names_its_branch_and_counts_new_files() {
        let repo = Repo::init("trunk");
        repo.write("notes.md", "one\ntwo\n");
        let git = summary(&repo.top).expect("a repository");
        assert_eq!(git.branch.as_deref(), Some("trunk"));
        assert_eq!((git.added, git.removed), (0, 0));
        assert_eq!(git.files, 0);
    }

    #[test]
    fn a_detached_head_shows_its_short_commit() {
        let repo = Repo::init("main");
        let id = repo.commit("first", &[("a.txt", Some("1\n"))]);
        repo.git(&["checkout", "-q", "--detach"]);
        let git = summary(&repo.top).expect("a repository");
        assert_eq!(git.branch.as_deref(), Some(&id[..7]));
    }

    #[test]
    fn folders_outside_git_have_no_summary() {
        let dir = tempfile::tempdir().expect("a temp dir");
        assert!(summary(dir.path()).is_none());
    }
}
