//! What a pull request needs from the local repository: which GitHub
//! repository the folder belongs to, its commits, and its branch.
use crate::{Error, cli, commit::checked, repo, worktree::check_branch};
use gix::{bstr::ByteSlice, remote::Direction};
use std::path::Path;

/// A GitHub repository, by its remote's address.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Slug {
    pub owner: String,
    pub name: String,
}

/// Where the folder stands: its GitHub repository and checked-out branch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    /// The remote pull requests are opened against.
    pub remote: String,
    pub slug: Slug,
    /// Who owns the GitHub repositories this branch may be pushed to.
    pub owners: Vec<String>,
    /// `None` when no branch is checked out.
    pub branch: Option<String>,
    pub head: Option<String>,
    /// The pull request the branch was checked out from.
    pub pull: Option<u64>,
    /// Whether the branch is on its remote, without commits left to push.
    pub pushed: bool,
}

/// A pull request's ends, enough to fetch and check it out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ends {
    pub number: u64,
    pub base: String,
    pub base_id: String,
    pub head: String,
    pub head_id: String,
    /// The head's owner, when it comes from a fork.
    pub fork: Option<String>,
    /// Still open, so the base branch may have moved on.
    pub open: bool,
}

/// The owner and name in a remote's address, if it is on github.com. An SSH
/// alias such as `github.com-work` counts.
fn slug(host: &str, path: &str) -> Option<Slug> {
    let host = host.to_ascii_lowercase();
    let known = matches!(
        host.as_str(),
        "github.com" | "www.github.com" | "ssh.github.com"
    ) || host.starts_with("github.com-")
        || (host.starts_with("github-") && !host.contains('.'));
    let path = path.trim_matches('/');
    let (owner, name) = path.strip_suffix(".git").unwrap_or(path).split_once('/')?;
    let plain = |part: &str| {
        !part.is_empty()
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    };
    (known && plain(owner) && plain(name)).then(|| Slug {
        owner: owner.to_owned(),
        name: name.to_owned(),
    })
}

fn remotes(repo: &gix::Repository) -> Vec<(String, Slug)> {
    repo.remote_names()
        .into_iter()
        .filter_map(|name| {
            let remote = repo.find_remote(name.as_bstr()).ok()?;
            let url = remote.url(Direction::Fetch)?;
            let slug = slug(url.host()?, &url.path.to_str_lossy())?;
            Some((name.to_string(), slug))
        })
        .collect()
}

/// `None` when the folder is in no repository with a remote on GitHub.
/// Pull requests go to `upstream` when there is one, as in a fork's clone.
pub fn place(dir: &Path) -> Option<Place> {
    let repo = repo::repository(dir)?;
    let remotes = remotes(&repo);
    let (remote, slug) = ["upstream", "origin"]
        .iter()
        .find_map(|wanted| remotes.iter().find(|(name, _)| name == wanted))
        .or(remotes.first())?
        .clone();
    let mut owners: Vec<String> = remotes.into_iter().map(|(_, slug)| slug.owner).collect();
    owners.sort_unstable();
    owners.dedup();
    let head = repo.head_id().ok().map(|id| id.detach());
    let full = repo::branch(&repo);
    let branch = full.as_ref().map(|name| name.shorten().to_string());
    let pull = branch.as_deref().and_then(|branch| {
        let key = format!("branch.{branch}.merge");
        let merge = repo.config_snapshot().string(key.as_str())?;
        number(&merge.to_str_lossy())
    });
    let upstream = full
        .as_ref()
        .and_then(|name| repo::upstream(&repo, name.as_ref()));
    Some(Place {
        remote,
        slug,
        owners,
        branch,
        pull,
        pushed: head.is_some() && upstream == head,
        head: head.map(|id| id.to_string()),
    })
}

fn number(reference: &str) -> Option<u64> {
    reference
        .strip_prefix("refs/pull/")?
        .strip_suffix("/head")?
        .parse()
        .ok()
}

fn has(dir: &Path, id: &str) -> bool {
    cli::run(dir, &["cat-file", "-e", &format!("{id}^{{commit}}")]).is_ok()
}

fn plain_ref(name: &str) -> Result<&str, Error> {
    check_branch(name).map_err(Error::new)?;
    Ok(name)
}

fn fetch(dir: &Path, remote: &str, refs: &[String]) -> Result<(), Error> {
    let mut args = vec!["fetch", "--quiet", "--no-tags", "--", remote];
    args.extend(refs.iter().map(String::as_str));
    cli::run(dir, &args).map(|_| ())
}

/// Bring the pull request's commits here, and give the two commits its diff
/// is between: where it left the base branch, and its head.
pub fn range(dir: &Path, remote: &str, pull: &Ends) -> Result<(String, String), Error> {
    let (head, base) = (checked(&pull.head_id)?, checked(&pull.base_id)?);
    let tracking = format!("refs/remotes/{remote}/{}", plain_ref(&pull.base)?);
    let wanted = format!("refs/pull/{}/head", pull.number);
    if pull.open {
        // GitHub reports an old base commit, so the branch itself is read.
        let branch = format!("+refs/heads/{}:{tracking}", pull.base);
        fetch(dir, remote, &[branch, wanted])?;
    } else if !has(dir, head) || !has(dir, base) {
        // A merged branch can be gone, while its commits stay fetchable.
        fetch(dir, remote, &[wanted, base.to_owned()])?;
    }
    let from = if pull.open { tracking.as_str() } else { base };
    let left = cli::run(dir, &["merge-base", from, head])
        .map_err(|_| Error::new("This pull request shares no history with its base branch"))?;
    Ok((left.trim().to_owned(), head.to_owned()))
}

/// Switch to the pull request's branch, made or brought up to date first.
/// Returns the local branch's name.
pub fn checkout(dir: &Path, remote: &str, pull: &Ends) -> Result<String, Error> {
    let head = checked(&pull.head_id)?;
    let wanted = format!("refs/pull/{}/head", pull.number);
    let name = local_name(dir, pull)?;
    let config = |key: &str| {
        cli::run(dir, &["config", "--get", &format!("branch.{name}.{key}")])
            .map(|value| value.trim().to_owned())
            .unwrap_or_default()
    };
    let exists = cli::run(
        dir,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("refs/heads/{name}"),
        ],
    )
    .is_ok();
    let own = format!("refs/heads/{}", pull.head);
    if pull.fork.is_none() {
        let tracking = format!("refs/remotes/{remote}/{}", pull.head);
        fetch(dir, remote, &[format!("+{own}:{tracking}")])?;
        if !exists {
            let short = format!("{remote}/{}", pull.head);
            cli::run(
                dir,
                &["switch", "--quiet", "--create", &name, "--track", &short],
            )?;
            return Ok(name);
        }
    } else {
        fetch(dir, remote, std::slice::from_ref(&wanted))?;
        if !exists {
            cli::run(
                dir,
                &["switch", "--quiet", "--no-track", "--create", &name, head],
            )?;
            for (key, value) in [("remote", remote), ("merge", wanted.as_str())] {
                cli::run(dir, &["config", &format!("branch.{name}.{key}"), value])?;
            }
            return Ok(name);
        }
    }
    let merge = config("merge");
    if !merge.is_empty() && merge != wanted && merge != own {
        return Err(Error::new(format!(
            "The local branch {name} belongs to another branch, so it was left alone"
        )));
    }
    cli::run(dir, &["switch", "--quiet", "--no-guess", &name])?;
    cli::run(dir, &["merge", "--quiet", "--ff-only", head])
        .map_err(|_| Error::new(format!("Switched to {name}, but it has commits of its own")))?;
    Ok(name)
}

/// The pull request's own branch name, set apart by its owner when a fork
/// uses the name of a branch already here, such as `main`.
fn local_name(dir: &Path, pull: &Ends) -> Result<String, Error> {
    let name = plain_ref(&pull.head)?.to_owned();
    let Some(owner) = &pull.fork else {
        return Ok(name);
    };
    let merge = cli::run(dir, &["config", "--get", &format!("branch.{name}.merge")]);
    let same = merge.is_ok_and(|merge| number(merge.trim()) == Some(pull.number));
    let taken = name == pull.base
        || cli::run(
            dir,
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("refs/heads/{name}"),
            ],
        )
        .is_ok();
    if taken && !same {
        let apart = format!("{owner}/{name}");
        plain_ref(&apart)?;
        return Ok(apart);
    }
    Ok(name)
}

/// Push the checked-out branch under its own name, to where it goes already,
/// else to `origin`. Gives the branch and who owns the repository it is in.
pub fn publish(dir: &Path) -> Result<(String, String), Error> {
    let repo =
        repo::repository(dir).ok_or_else(|| Error::new("This folder is not a repository"))?;
    let branch = repo::branch(&repo)
        .map(|name| name.shorten().to_string())
        .ok_or_else(|| Error::new("No branch is checked out"))?;
    plain_ref(&branch)?;
    let remotes = remotes(&repo);
    let refs = format!("HEAD:refs/heads/{branch}");
    let config = |key: &str| {
        let key = format!("branch.{branch}.{key}");
        let value = repo.config_snapshot().string(key.as_str())?;
        Some(value.to_str_lossy().into_owned())
    };
    // A branch made from `upstream/main` follows that, not a copy of itself.
    let own = config("merge").is_some_and(|merge| refs.ends_with(&format!(":{merge}")));
    let named = |wanted: &str| remotes.iter().find(|(name, _)| name == wanted);
    let found = match config("remote").filter(|_| own) {
        Some(remote) => named(&remote),
        None => named("origin").or(remotes.first()),
    };
    let (remote, slug) =
        found.ok_or_else(|| Error::new("This branch has no remote on GitHub to push to"))?;
    cli::run(
        dir,
        &["push", "--quiet", "--set-upstream", "--", remote, &refs],
    )?;
    Ok((branch, slug.owner.clone()))
}

/// The summaries of the commits on this branch and not on `base`, newest
/// first.
pub fn ahead(dir: &Path, remote: &str, base: &str) -> Vec<String> {
    let Ok(base) = plain_ref(base) else {
        return Vec::new();
    };
    let range = format!("refs/remotes/{remote}/{base}..HEAD");
    cli::run(
        dir,
        &["log", "--no-merges", "--format=%s", "-n", "50", &range],
    )
    .map(|out| out.lines().map(str::to_owned).collect())
    .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        diff::{self, Source},
        fixture::{Repo, git},
    };

    #[test]
    fn only_github_addresses_name_a_repository() {
        let ada = Some(Slug {
            owner: "ada".into(),
            name: "proj.rs".into(),
        });
        for (host, path) in [
            ("github.com", "/ada/proj.rs.git"),
            ("GitHub.com", "ada/proj.rs"),
            ("ssh.github.com", "/ada/proj.rs.git"),
            ("github.com-work", "ada/proj.rs.git"),
            ("github-work", "ada/proj.rs"),
        ] {
            assert_eq!(slug(host, path), ada, "{host} {path}");
        }
        for (host, path) in [
            ("gitlab.com", "ada/proj"),
            ("github.com.evil.test", "ada/proj"),
            ("github-pages.example.test", "ada/proj"),
            ("github.com", "ada"),
            ("github.com", "ada/proj/more"),
            ("github.com", "ada/pr oj"),
        ] {
            assert_eq!(slug(host, path), None, "{host} {path}");
        }
    }

    #[test]
    fn a_branch_made_from_upstream_is_pushed_to_the_fork() {
        let (repo, bare) = (Repo::init("main"), Repo::init("main"));
        repo.commit("one", &[("a.txt", Some("a"))]);
        for (name, owner) in [("origin", "bob"), ("upstream", "ada")] {
            let url = format!("https://github.com/{owner}/proj");
            repo.git(&["remote", "add", name, &url]);
        }
        let to = bare.top.to_str().expect("a plain path");
        repo.git(&["remote", "set-url", "--push", "origin", to]);
        repo.git(&["switch", "-c", "topic"]);
        repo.git(&["config", "branch.topic.remote", "upstream"]);
        repo.git(&["config", "branch.topic.merge", "refs/heads/main"]);
        assert_eq!(publish(&repo.top), Ok(("topic".into(), "bob".into())));
        bare.git(&["rev-parse", "--verify", "refs/heads/topic"]);
    }

    #[test]
    fn a_fork_s_clone_opens_against_upstream() {
        let repo = Repo::init("main");
        assert_eq!(place(&repo.top), None);
        repo.commit("one", &[("a.txt", Some("a"))]);
        let fork = "git@github.com:bob/proj.git";
        repo.git(&["remote", "add", "origin", fork]);
        assert_eq!(place(&repo.top).unwrap().slug.owner, "bob");
        let up = "https://github.com/ada/proj";
        repo.git(&["remote", "add", "upstream", up]);
        let here = place(&repo.top).expect("on GitHub");
        assert_eq!(
            (here.remote.as_str(), here.slug.owner.as_str()),
            ("upstream", "ada")
        );
        assert_eq!(here.owners, ["ada", "bob"]);
        assert_eq!(here.branch.as_deref(), Some("main"));
        assert_eq!((here.pull, here.pushed), (None, false));
        repo.git(&["config", "branch.main.merge", "refs/pull/12/head"]);
        assert_eq!(place(&repo.top).unwrap().pull, Some(12));
    }

    /// A server with a pull request from a branch of its own (1) and one
    /// from a fork's `main` (2), and a clone of it.
    fn served() -> (Repo, Repo, Ends, Ends) {
        let server = Repo::init("main");
        let base = server.commit("base", &[("a.txt", Some("a\n"))]);
        server.git(&["switch", "-q", "-c", "fix"]);
        let one = server.commit("fix it", &[("b.txt", Some("b\n"))]);
        server.git(&["update-ref", "refs/pull/1/head", &one]);
        server.git(&["switch", "-q", "-c", "theirs", "main"]);
        let two = server.commit("from a fork", &[("c.txt", Some("c\n"))]);
        server.git(&["update-ref", "refs/pull/2/head", &two]);
        server.git(&["switch", "-q", "main"]);
        server.git(&["branch", "-q", "-D", "theirs"]);
        server.git(&["config", "uploadpack.allowAnySHA1InWant", "true"]);
        let clone = Repo::init("main");
        let path = server.top.display().to_string();
        clone.git(&["remote", "add", "origin", &path]);
        clone.git(&["fetch", "-q", "origin", "main"]);
        clone.git(&["reset", "-q", "--hard", "origin/main"]);
        let ends = |number, head: &str, id: &str, fork: Option<&str>| Ends {
            number,
            base: "main".into(),
            base_id: base.clone(),
            head: head.into(),
            head_id: id.into(),
            fork: fork.map(str::to_owned),
            open: true,
        };
        let own = ends(1, "fix", &one, None);
        let fork = ends(2, "main", &two, Some("bob"));
        (server, clone, own, fork)
    }

    fn names(dir: &Path, (base, head): (String, String)) -> Vec<String> {
        let source = Source::Range { base, head };
        let changes = diff::read(dir, &source, false).expect("a diff");
        changes.files.into_iter().map(|file| file.name).collect()
    }

    #[test]
    fn a_pull_request_s_diff_leaves_out_what_its_base_gained() {
        let (server, clone, own, _) = served();
        server.commit("later", &[("later.txt", Some("x"))]);
        assert_eq!(
            names(&clone.top, range(&clone.top, "origin", &own).unwrap()),
            ["b.txt"]
        );
        // The branch takes in its base: GitHub still reports the old one.
        server.git(&["switch", "-q", "fix"]);
        assert!(server.merge("main"));
        let head_id = server.head();
        server.git(&["update-ref", "refs/pull/1/head", &head_id]);
        let own = Ends { head_id, ..own };
        assert_eq!(
            names(&clone.top, range(&clone.top, "origin", &own).unwrap()),
            ["b.txt"]
        );
    }

    #[test]
    fn a_merged_pull_request_keeps_its_diff() {
        let (server, clone, own, _) = served();
        assert!(server.merge("fix"));
        server.git(&["branch", "-q", "-D", "fix"]);
        let own = Ends { open: false, ..own };
        assert_eq!(
            names(&clone.top, range(&clone.top, "origin", &own).unwrap()),
            ["b.txt"]
        );
    }

    #[test]
    fn checking_out_makes_the_branch_then_follows_it() {
        let (server, clone, own, fork) = served();
        let current = || git(&clone.top, &["branch", "--show-current"]);
        assert_eq!(checkout(&clone.top, "origin", &own).unwrap(), "fix");
        assert_eq!(current().trim(), "fix");
        assert_eq!(checkout(&clone.top, "origin", &fork).unwrap(), "bob/main");
        assert_eq!(clone.head(), fork.head_id);
        assert_eq!(
            clone.git(&["config", "branch.bob/main.merge"]).trim(),
            "refs/pull/2/head"
        );
        server.git(&["switch", "-q", "fix"]);
        let head_id = server.commit("more", &[("b.txt", Some("bb\n"))]);
        let own = Ends { head_id, ..own };
        assert_eq!(checkout(&clone.top, "origin", &own).unwrap(), "fix");
        assert_eq!(clone.head(), own.head_id);
        assert_eq!(ahead(&clone.top, "origin", "main"), ["more", "fix it"]);
        let odd = Ends {
            head: "--orphan".into(),
            ..own
        };
        assert!(checkout(&clone.top, "origin", &odd).is_err());
    }
}
