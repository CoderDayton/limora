use crate::{Error, cli};
use std::path::Path;

pub fn stage_all(dir: &Path) -> Result<(), Error> {
    cli::run(dir, &["add", "--all", "--", ":/"]).map(|_| ())
}

pub fn stash(dir: &Path) -> Result<(), Error> {
    cli::run(dir, &["stash", "push", "--include-untracked", "--quiet"]).map(|_| ())
}

pub fn push(dir: &Path) -> Result<(), Error> {
    cli::run(dir, &["push", "--quiet"]).map(|_| ())
}

pub fn discard(dir: &Path, keep_new: bool) -> Result<(), Error> {
    cli::run(dir, &["reset", "--quiet"])?;
    cli::run(dir, &["checkout", "--", ":/"])?;
    if !keep_new {
        cli::run(dir, &["clean", "-d", "--force", "--quiet", "--", ":/"])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture::Repo;

    fn dirty() -> Repo {
        let repo = Repo::init("main");
        repo.git(&["config", "user.name", "Ada"]);
        repo.git(&["config", "user.email", "ada@example.com"]);
        repo.commit("base", &[("a.txt", Some("one")), ("sub/b.txt", Some("b"))]);
        repo.write("a.txt", "edited");
        repo.write("new.txt", "new");
        repo.write("staged.txt", "staged");
        repo.git(&["add", "staged.txt"]);
        repo.write(".gitignore", "*.log\n");
        repo.git(&["add", ".gitignore"]);
        repo.git(&["commit", "-q", "-m", "ignore logs"]);
        repo.write("keep.log", "ignored");
        repo
    }

    fn status(repo: &Repo) -> String {
        repo.git(&["status", "--porcelain"])
    }

    #[test]
    fn stage_all_takes_every_change_from_a_subfolder() {
        let repo = dirty();
        stage_all(&repo.top.join("sub")).expect("staged");
        let status = status(&repo);
        assert!(
            status
                .lines()
                .all(|line| !line.starts_with(' ') && !line.starts_with('?')),
            "{status}"
        );
        assert!(status.contains("new.txt"), "{status}");
    }

    #[test]
    fn a_stash_leaves_a_clean_tree_and_keeps_new_files_in_it() {
        let repo = dirty();
        stash(&repo.top).expect("stashed");
        assert_eq!(status(&repo), "");
        assert!(repo.git(&["stash", "list"]).lines().count() == 1);
        assert!(repo.top.join("keep.log").exists());
    }

    #[test]
    fn discard_resets_edits_and_new_files_unless_asked_to_keep_them() {
        let repo = dirty();
        discard(&repo.top.join("sub"), true).expect("discarded");
        assert_eq!(
            std::fs::read_to_string(repo.top.join("a.txt")).unwrap(),
            "one"
        );
        assert!(repo.top.join("new.txt").exists() && repo.top.join("staged.txt").exists());
        discard(&repo.top, false).expect("discarded");
        assert_eq!(status(&repo), "");
        assert!(!repo.top.join("new.txt").exists());
        assert!(repo.top.join("keep.log").exists());
    }

    #[test]
    fn a_push_without_a_remote_says_why() {
        let repo = dirty();
        assert!(push(&repo.top).is_err());
    }
}
