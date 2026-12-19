use crate::{Error, cli};
use std::{
    ffi::OsString,
    io::Write,
    path::{Path, PathBuf},
};

pub fn stage_all(dir: &Path) -> Result<(), Error> {
    cli::run(dir, &["add", "--all", "--", ":/"]).map(|_| ())
}

pub fn unstage_all(dir: &Path) -> Result<(), Error> {
    cli::run(dir, &["reset", "--quiet"]).map(|_| ())
}

fn with_paths(args: &[&str], paths: &[PathBuf]) -> Vec<OsString> {
    args.iter()
        .map(OsString::from)
        .chain(std::iter::once("--".into()))
        .chain(paths.iter().map(|path| {
            // Names like `a*.txt` must not match other files as a glob.
            let mut spec = OsString::from(":(literal)");
            spec.push(path.as_os_str());
            spec
        }))
        .collect()
}

/// Paths per git call, well under the system's argument limit.
const BATCH: usize = 500;

/// Runs `args -- paths` in batches, so any number of files fits.
fn run_paths(dir: &Path, args: &[&str], paths: &[PathBuf]) -> Result<(), Error> {
    for batch in paths.chunks(BATCH) {
        cli::run(dir, &with_paths(args, batch))?;
    }
    Ok(())
}

/// Stage these files, deletions included.
pub fn stage(dir: &Path, paths: &[PathBuf]) -> Result<(), Error> {
    run_paths(dir, &["add", "--all"], paths)
}

/// Take these files out of the next commit; their edits stay.
pub fn unstage(dir: &Path, paths: &[PathBuf]) -> Result<(), Error> {
    run_paths(dir, &["reset", "--quiet"], paths)
}

/// Drop the unstaged edits to these files: tracked ones go back to what is
/// staged, new ones are deleted. Staged edits stay.
pub fn discard_files(dir: &Path, tracked: &[PathBuf], new: &[PathBuf]) -> Result<(), Error> {
    run_paths(dir, &["checkout"], tracked)?;
    run_paths(dir, &["clean", "-d", "--force", "--quiet"], new)
}

/// Add a line for this file to the `.gitignore` at the top of the repository.
pub fn ignore(dir: &Path, path: &Path) -> Result<(), Error> {
    let top = crate::toplevel(dir).ok_or_else(|| Error::new("Not in a git repository"))?;
    let relative = path
        .strip_prefix(&top)
        .map_err(|_| Error::new("That file is outside the repository"))?;
    let text = relative.to_string_lossy();
    let text = if cfg!(windows) {
        text.replace('\\', "/")
    } else {
        text.into_owned()
    };
    // Escape glob characters so the line matches only this file.
    let mut line = String::from("/");
    for ch in text.chars() {
        if matches!(ch, '\\' | '*' | '?' | '[') {
            line.push('\\');
        }
        line.push(ch);
    }
    let file = top.join(".gitignore");
    let old = std::fs::read_to_string(&file).unwrap_or_default();
    if old.lines().any(|existing| existing.trim() == line) {
        return Ok(());
    }
    let mut out = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&file)
        .map_err(|error| Error::new(format!("Could not open .gitignore: {error}")))?;
    let lead = if old.is_empty() || old.ends_with('\n') {
        ""
    } else {
        "\n"
    };
    writeln!(out, "{lead}{line}")
        .map_err(|error| Error::new(format!("Could not write .gitignore: {error}")))
}

/// Commit what is staged, or every change when `all`. `amend` rewrites the
/// last commit instead.
pub fn commit(dir: &Path, message: &str, all: bool, amend: bool) -> Result<(), Error> {
    let message = message.trim();
    if message.is_empty() && !amend {
        return Err(Error::new("Write a commit message"));
    }
    if all {
        stage_all(dir)?;
    } else if !amend && cli::run(dir, &["diff", "--cached", "--quiet"]).is_ok() {
        return Err(Error::new("Nothing is staged to commit"));
    }
    let mut args = vec!["commit", "--quiet"];
    if amend {
        args.push("--amend");
    }
    if message.is_empty() {
        args.push("--no-edit");
    } else {
        args.extend(["-m", message]);
    }
    cli::run(dir, &args).map(|_| ())
}

/// The last commit's full message, for amending it.
pub fn last_message(dir: &Path) -> Option<String> {
    cli::run(dir, &["log", "-1", "--format=%B"])
        .ok()
        .map(|text| text.trim_end().to_owned())
        .filter(|text| !text.is_empty())
}

pub fn stash(dir: &Path) -> Result<(), Error> {
    cli::run(dir, &["stash", "push", "--include-untracked", "--quiet"]).map(|_| ())
}

pub fn stash_pop(dir: &Path) -> Result<(), Error> {
    cli::run(dir, &["stash", "pop", "--quiet"]).map(|_| ())
}

/// Push the branch; one with no upstream is published to the only remote.
pub fn push(dir: &Path) -> Result<(), Error> {
    if cli::run(dir, &["rev-parse", "--abbrev-ref", "@{upstream}"]).is_ok() {
        return cli::run(dir, &["push", "--quiet"]).map(|_| ());
    }
    let remotes = cli::run(dir, &["remote"])?;
    let mut remotes = remotes.lines().filter(|name| !name.is_empty());
    match (remotes.next(), remotes.next()) {
        (Some(remote), None) => {
            cli::run(dir, &["push", "--quiet", "--set-upstream", remote, "HEAD"]).map(|_| ())
        }
        (None, _) => Err(Error::new("This repository has no remote to push to")),
        (Some(_), Some(_)) => cli::run(dir, &["push", "--quiet"]).map(|_| ()),
    }
}

/// Bring in the upstream's commits, only when no merge is needed.
pub fn pull(dir: &Path) -> Result<(), Error> {
    cli::run(dir, &["pull", "--ff-only", "--quiet"]).map(|_| ())
}

pub fn fetch(dir: &Path) -> Result<(), Error> {
    cli::run(dir, &["fetch", "--all", "--prune", "--quiet"]).map(|_| ())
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
    fn single_files_stage_unstage_and_discard() {
        let repo = dirty();
        let (edited, new) = (repo.top.join("a.txt"), repo.top.join("new.txt"));
        stage(&repo.top, &[edited.clone(), new.clone()]).expect("staged");
        let staged = status(&repo);
        assert!(
            staged.contains("M  a.txt") && staged.contains("A  new.txt"),
            "{staged}"
        );
        unstage(&repo.top, std::slice::from_ref(&edited)).expect("unstaged");
        assert!(status(&repo).contains(" M a.txt"));
        discard_files(&repo.top, std::slice::from_ref(&edited), &[]).expect("discarded");
        assert_eq!(std::fs::read_to_string(&edited).unwrap(), "one");
        unstage(&repo.top, std::slice::from_ref(&new)).expect("unstaged");
        discard_files(&repo.top, &[], std::slice::from_ref(&new)).expect("deleted");
        assert!(!new.exists());
        assert!(repo.top.join("staged.txt").exists());
        repo.write("n*", "glob");
        repo.write("n1.txt", "kept");
        discard_files(&repo.top, &[], &[repo.top.join("n*")]).expect("deleted");
        assert!(!repo.top.join("n*").exists());
        assert!(repo.top.join("n1.txt").exists());
    }

    #[test]
    fn more_files_than_one_batch_are_all_discarded() {
        let repo = dirty();
        let new: Vec<PathBuf> = (0..=BATCH)
            .map(|at| {
                let name = format!("many/{at}.txt");
                repo.write(&name, "x");
                repo.top.join(name)
            })
            .collect();
        discard_files(&repo.top, &[], &new).expect("deleted");
        assert!(new.iter().all(|path| !path.exists()));
        assert!(repo.top.join("new.txt").exists());
    }

    #[test]
    fn a_commit_takes_the_staged_files_or_everything() {
        let repo = dirty();
        assert!(commit(&repo.top, "  ", false, false).is_err());
        let nothing = commit(&repo.top, "empty", false, false).expect_err("nothing staged");
        assert_eq!(nothing.to_string(), "Nothing is staged to commit");
        repo.write("staged.txt", "more");
        repo.git(&["add", "staged.txt"]);
        commit(&repo.top, "staged only", false, false).expect("committed");
        let left = status(&repo);
        assert!(
            left.contains(" M a.txt") && left.contains("?? new.txt"),
            "{left}"
        );
        commit(&repo.top, "the rest", true, false).expect("committed");
        assert_eq!(status(&repo), "");
        commit(&repo.top, "", false, true).expect("amended, same message");
        assert_eq!(last_message(&repo.top).as_deref(), Some("the rest"));
        commit(&repo.top, "renamed", false, true).expect("amended");
        assert_eq!(last_message(&repo.top).as_deref(), Some("renamed"));
    }

    #[test]
    fn ignoring_a_file_adds_one_line_once() {
        let repo = dirty();
        let new = repo.top.join("sub/new.txt");
        ignore(&repo.top.join("sub"), &new).expect("ignored");
        ignore(&repo.top, &new).expect("ignored again");
        let text = std::fs::read_to_string(repo.top.join(".gitignore")).unwrap();
        assert_eq!(text, "*.log\n/sub/new.txt\n");
        repo.write("a[1].txt", "x");
        assert!(status(&repo).contains("a[1].txt"));
        ignore(&repo.top, &repo.top.join("a[1].txt")).expect("ignored");
        assert!(!status(&repo).contains("a[1].txt"));
    }

    #[test]
    fn a_push_without_a_remote_says_why() {
        let repo = dirty();
        assert!(push(&repo.top).is_err());
    }
}
