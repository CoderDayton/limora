//! The commit history of a folder's repository, newest first along the
//! first parents, and the files each commit changed. Read off the UI thread.
use super::workspace::Badge;
use git2::{Delta, Oid, Repository};
use std::{
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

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
    walk.flatten()
        .filter_map(|oid| repo.find_commit(oid).ok())
        .take(MAX_COMMITS)
        .map(|commit| Commit {
            id: commit.id().to_string(),
            summary: commit
                .summary()
                .ok()
                .flatten()
                .unwrap_or_default()
                .to_owned(),
            author: commit.author().name().unwrap_or_default().to_owned(),
            time: SystemTime::UNIX_EPOCH
                + Duration::from_secs(commit.time().seconds().max(0) as u64),
            merge: commit.parent_count() > 1,
        })
        .collect()
}

/// The files commit `id` changed against its first parent, as absolute
/// paths with how each changed.
pub fn files(cwd: &Path, id: &str) -> Vec<(PathBuf, Badge)> {
    let changed = || -> Option<Vec<(PathBuf, Badge)>> {
        let repo = Repository::discover(cwd).ok()?;
        let top = repo.workdir()?.to_path_buf();
        let commit = repo.find_commit(Oid::from_str(id).ok()?).ok()?;
        let parent = commit.parent(0).ok().and_then(|parent| parent.tree().ok());
        let diff = repo
            .diff_tree_to_tree(parent.as_ref(), Some(&commit.tree().ok()?), None)
            .ok()?;
        Some(
            diff.deltas()
                .filter_map(|delta| {
                    let badge = match delta.status() {
                        Delta::Added | Delta::Copied => Badge::Added,
                        Delta::Deleted => Badge::Deleted,
                        Delta::Modified | Delta::Renamed | Delta::Typechange => Badge::Modified,
                        _ => return None,
                    };
                    let file = delta.new_file().path().or(delta.old_file().path())?;
                    Some((top.join(file), badge))
                })
                .collect(),
        )
    };
    changed().unwrap_or_default()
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
        Ok(())
    }

    #[test]
    fn files_say_how_each_commit_changed_them() -> anyhow::Result<()> {
        let dir = repo(&[
            ("add", "a.txt", Some("1")),
            ("edit", "a.txt", Some("2")),
            ("more", "b.txt", Some("x")),
            ("drop", "a.txt", None),
        ])?;
        let commits = log(dir.path());
        let top = dir.path().canonicalize()?;
        let changed = |at: usize| -> Vec<(PathBuf, Badge)> {
            files(dir.path(), &commits[at].id)
                .into_iter()
                .map(|(path, badge)| (path.canonicalize().unwrap_or(path), badge))
                .collect()
        };
        assert_eq!(changed(3), [(top.join("a.txt"), Badge::Added)]);
        assert_eq!(changed(2), [(top.join("a.txt"), Badge::Modified)]);
        assert_eq!(changed(1), [(top.join("b.txt"), Badge::Added)]);
        assert_eq!(files(dir.path(), &commits[0].id).len(), 1);
        assert_eq!(files(dir.path(), &commits[0].id)[0].1, Badge::Deleted);
        Ok(())
    }

    #[test]
    fn no_repository_or_commit_has_no_history() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        assert!(log(dir.path()).is_empty());
        Repository::init(dir.path())?;
        assert!(log(dir.path()).is_empty());
        assert!(files(dir.path(), "nonsense").is_empty());
        Ok(())
    }
}
