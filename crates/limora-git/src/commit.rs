//! What can be done with one commit from the history.
use crate::{Error, cli, worktree::check_branch};
use std::path::Path;

pub(crate) fn checked(id: &str) -> Result<&str, Error> {
    if !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        Ok(id)
    } else {
        Err(Error::new("Not a commit id"))
    }
}

/// Check out the commit itself, leaving no branch checked out.
pub fn checkout(dir: &Path, id: &str) -> Result<(), Error> {
    cli::run(dir, &["switch", "--quiet", "--detach", checked(id)?]).map(|_| ())
}

/// Make a branch at the commit, and switch to it when `switch`.
pub fn branch(dir: &Path, name: &str, id: &str, switch: bool) -> Result<(), Error> {
    check_branch(name).map_err(Error::new)?;
    let id = checked(id)?;
    if switch {
        cli::run(dir, &["switch", "--quiet", "--create", name, id])
    } else {
        cli::run(dir, &["branch", "--quiet", name, id])
    }
    .map(|_| ())
}

pub fn tag(dir: &Path, name: &str, id: &str) -> Result<(), Error> {
    if name.is_empty() {
        return Err(Error::new("Name the tag"));
    }
    if name.starts_with('-') {
        return Err(Error::new("A tag name cannot start with -"));
    }
    let full = format!("refs/tags/{name}");
    gix::validate::reference::name(full.as_str().into())
        .map_err(|error| Error::new(format!("Not a valid tag name: {error}")))?;
    cli::run(dir, &["tag", name, checked(id)?]).map(|_| ())
}

/// A new commit that undoes this one; a merge is undone against its first
/// parent.
pub fn revert(dir: &Path, id: &str, merge: bool) -> Result<(), Error> {
    let id = checked(id)?;
    let mut args = vec!["revert", "--no-edit"];
    if merge {
        args.extend(["-m", "1"]);
    }
    args.push(id);
    cli::run(dir, &args).map(|_| ())
}

/// Drop the last commit and keep its changes staged.
pub fn undo_last(dir: &Path) -> Result<(), Error> {
    cli::run(dir, &["reset", "--soft", "--quiet", "HEAD~1"]).map(|_| ())
}

/// Move the branch back to this commit; the changes after it stay in the
/// working tree, unstaged.
pub fn reset_to(dir: &Path, id: &str) -> Result<(), Error> {
    cli::run(dir, &["reset", "--mixed", "--quiet", checked(id)?]).map(|_| ())
}

/// The commit's page on the remote's website, for GitHub, GitLab, Codeberg
/// and other hosts with the same layout.
pub fn web_url(dir: &Path, id: &str) -> Option<String> {
    let id = checked(id).ok()?;
    let remote = cli::run(dir, &["remote", "get-url", "origin"]).ok()?;
    let base = web_base(remote.trim())?;
    let host = base["https://".len()..].split('/').next()?;
    let path = if host.contains("gitlab") {
        "/-/commit/"
    } else if host == "bitbucket.org" {
        "/commits/"
    } else {
        "/commit/"
    };
    Some(format!("{base}{path}{id}"))
}

fn web_base(remote: &str) -> Option<String> {
    if remote.starts_with("file:") {
        return None;
    }
    let rest = remote
        .strip_prefix("https://")
        .or_else(|| remote.strip_prefix("http://"))
        .or_else(|| remote.strip_prefix("ssh://"))
        .or_else(|| remote.strip_prefix("git://"));
    let (host, path) = match rest {
        Some(rest) => rest.split_once('/')?,
        None => remote.split_once(':')?,
    };
    let host = host.rsplit('@').next()?;
    let host = host.split(':').next()?;
    let path = path.trim_end_matches('/').trim_end_matches(".git");
    if host.is_empty() || path.is_empty() || host.contains('/') {
        return None;
    }
    Some(format!("https://{host}/{path}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture::Repo;

    fn three() -> (Repo, Vec<String>) {
        let repo = Repo::init("main");
        repo.git(&["config", "user.name", "Ada"]);
        repo.git(&["config", "user.email", "ada@example.com"]);
        let ids = ["one", "two", "three"]
            .iter()
            .enumerate()
            .map(|(at, message)| repo.commit(message, &[("a.txt", Some(&at.to_string()))]))
            .collect();
        (repo, ids)
    }

    #[test]
    fn remotes_turn_into_web_pages() {
        for remote in [
            "git@github.com:ada/proj.git",
            "https://github.com/ada/proj.git",
            "https://token@github.com/ada/proj",
            "ssh://git@github.com:22/ada/proj.git",
        ] {
            assert_eq!(
                web_base(remote).as_deref(),
                Some("https://github.com/ada/proj"),
                "{remote}"
            );
        }
        assert_eq!(web_base("/srv/repo.git"), None);
        assert_eq!(web_base("file:///srv/repo.git"), None);
    }

    #[test]
    fn a_branch_and_a_tag_land_on_the_commit() {
        let (repo, ids) = three();
        branch(&repo.top, "side", &ids[0], false).expect("branched");
        assert_eq!(repo.git(&["rev-parse", "side"]).trim(), ids[0]);
        assert_eq!(repo.git(&["branch", "--show-current"]).trim(), "main");
        branch(&repo.top, "fix", &ids[1], true).expect("branched and switched");
        assert_eq!(repo.git(&["branch", "--show-current"]).trim(), "fix");
        tag(&repo.top, "v1", &ids[1]).expect("tagged");
        assert_eq!(repo.git(&["rev-parse", "v1"]).trim(), ids[1]);
        assert!(tag(&repo.top, "-x", &ids[1]).is_err());
        assert!(tag(&repo.top, "a..b", &ids[1]).is_err());
        assert!(branch(&repo.top, "ok", "--orphan", false).is_err());
    }

    #[test]
    fn revert_undo_and_reset_keep_the_work() {
        let (repo, ids) = three();
        revert(&repo.top, &ids[2], false).expect("reverted");
        assert_eq!(
            std::fs::read_to_string(repo.top.join("a.txt")).unwrap(),
            "1"
        );
        undo_last(&repo.top).expect("undone");
        assert_eq!(repo.head(), ids[2]);
        assert!(repo.git(&["status", "--porcelain"]).starts_with("M "));
        repo.git(&["reset", "--hard", "--quiet"]);
        reset_to(&repo.top, &ids[0]).expect("reset");
        assert_eq!(repo.head(), ids[0]);
        assert_eq!(
            std::fs::read_to_string(repo.top.join("a.txt")).unwrap(),
            "2"
        );
        repo.git(&["reset", "--hard", "--quiet"]);
        checkout(&repo.top, &ids[1]).expect("detached");
        assert_eq!(repo.git(&["branch", "--show-current"]).trim(), "");
    }
}
