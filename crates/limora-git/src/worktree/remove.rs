use super::list;
use crate::{
    cli::{self, Error},
    status,
};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Check {
    pub listed: bool,
    pub main: bool,
    pub locked: bool,
    pub missing: bool,
    pub changed: usize,
    pub branch: Option<String>,
    common: PathBuf,
}

impl Check {
    pub fn blocked(&self, discard: bool) -> Option<String> {
        if !self.listed {
            return Some("Git no longer lists this worktree".into());
        }
        if self.main {
            return Some("The main worktree cannot be removed".into());
        }
        if self.locked {
            return Some("The worktree is locked; unlock it with git worktree unlock".into());
        }
        if self.changed > 0 && !discard {
            let files = if self.changed == 1 { "file" } else { "files" };
            return Some(format!("{} changed {files} not committed", self.changed));
        }
        None
    }
}

pub fn check(repo: &Path, path: &Path) -> Check {
    let Some(listing) = list(repo) else {
        return Check::default();
    };
    let Some(row) = listing.checkouts().find(|row| row.path == path) else {
        return Check {
            common: listing.common,
            ..Check::default()
        };
    };
    let missing = !path.join(".git").exists();
    Check {
        listed: true,
        main: row.main,
        locked: row.locked,
        missing,
        changed: if missing {
            0
        } else {
            status(path, false).changed
        },
        branch: row.branch.clone(),
        common: listing.common.clone(),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Removed {
    pub branch: Option<String>,
    pub leftover: bool,
}

pub fn remove(check: &Check, path: &Path, discard: bool) -> Result<Removed, Error> {
    if let Some(why) = check.blocked(discard) {
        return Err(Error::new(why));
    }
    let mut args = vec!["worktree".as_ref(), "remove".as_ref()];
    if discard {
        args.push("--force".as_ref());
    }
    args.push(path.as_os_str());
    cli::run(&check.common, &args)?;
    Ok(Removed {
        branch: check.branch.clone(),
        leftover: path.exists(),
    })
}

pub fn delete_branch(repo: &Path, branch: &str) -> Result<(), Error> {
    cli::run(repo, &["branch", "-d", "--", branch]).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture::{Repo, write};

    fn linked(repo: &Repo, name: &str) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().expect("a temp dir");
        let path = dir.path().canonicalize().expect("canonical").join(name);
        let target = path.to_str().expect("a utf-8 path");
        repo.git(&["worktree", "add", "-q", "-b", name, target]);
        (dir, path)
    }

    fn listed(repo: &Repo, path: &Path) -> bool {
        list(&repo.top).is_some_and(|listing| listing.checkouts().any(|row| row.path == path))
    }

    #[test]
    fn the_main_worktree_and_a_locked_one_are_refused() {
        let repo = Repo::init("main");
        repo.commit("first", &[("a.txt", Some("a\n"))]);
        let main = check(&repo.top, &repo.top);
        assert!(main.main && main.listed);
        assert!(main.blocked(true).is_some());
        assert!(remove(&main, &repo.top, true).is_err());
        let (_dir, kept) = linked(&repo, "kept");
        repo.git(&["worktree", "lock", kept.to_str().expect("utf-8")]);
        let locked = check(&repo.top, &kept);
        assert!(locked.locked);
        assert!(remove(&locked, &kept, true).is_err());
        assert!(kept.exists() && listed(&repo, &kept));
        let stranger = check(&repo.top, Path::new("/nowhere"));
        assert!(!stranger.listed && stranger.blocked(true).is_some());
    }

    #[test]
    fn uncommitted_changes_block_removal_until_discarded() {
        let repo = Repo::init("main");
        repo.commit("first", &[("a.txt", Some("a\n"))]);
        let (_dir, work) = linked(&repo, "work");
        write(&work.join("a.txt"), "edited\n");
        write(&work.join("new.txt"), "new\n");
        let dirty = check(&repo.top, &work);
        assert_eq!(dirty.changed, 2);
        assert_eq!(dirty.branch.as_deref(), Some("work"));
        assert_eq!(
            dirty.blocked(false).as_deref(),
            Some("2 changed files not committed")
        );
        assert_eq!(dirty.blocked(true), None);
        assert!(remove(&dirty, &work, false).is_err());
        assert!(work.join("new.txt").exists() && listed(&repo, &work));
        let removed = remove(&dirty, &work, true).expect("removed");
        assert_eq!(
            removed,
            Removed {
                branch: Some("work".into()),
                leftover: false
            }
        );
        assert!(!work.exists() && !listed(&repo, &work));
        assert!(repo.git(&["branch", "--list", "work"]).contains("work"));
    }

    #[test]
    fn a_clean_or_missing_worktree_goes_and_its_branch_only_if_merged() {
        let repo = Repo::init("main");
        repo.commit("first", &[("a.txt", Some("a\n"))]);
        let (_dir, clean) = linked(&repo, "clean");
        let (_gone_dir, gone) = linked(&repo, "gone");
        std::fs::remove_dir_all(&gone).expect("the folder goes");
        let missing = check(&repo.top, &gone);
        assert!(missing.missing);
        remove(&check(&repo.top, &clean), &clean, false).expect("a clean one goes");
        remove(&missing, &gone, false).expect("a missing one is unregistered");
        assert_eq!(list(&repo.top).expect("a listing").worktrees.len(), 1);
        delete_branch(&repo.top, "clean").expect("merged, so it goes");
        repo.git(&["checkout", "-q", "-b", "ahead"]);
        repo.commit("ahead", &[("b.txt", Some("b\n"))]);
        repo.git(&["checkout", "-q", "main"]);
        assert!(delete_branch(&repo.top, "ahead").is_err(), "not merged");
        let left = repo.git(&["branch", "--format=%(refname:short)"]);
        assert_eq!(left.lines().collect::<Vec<_>>(), ["ahead", "gone", "main"]);
    }
}
