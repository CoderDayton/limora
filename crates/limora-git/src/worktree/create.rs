use crate::cli::{self, Error};
use std::path::{Path, PathBuf};

const FALLBACK: &str = "worktree";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Branches {
    pub local: Vec<String>,
    pub remote: Vec<String>,
    pub base: Option<String>,
}

impl Branches {
    pub fn all(&self) -> impl Iterator<Item = &str> {
        self.local.iter().chain(&self.remote).map(String::as_str)
    }

    pub fn has_local(&self, branch: &str) -> bool {
        self.local.iter().any(|name| name == branch)
    }

    pub fn remote_for(&self, branch: &str) -> Option<&str> {
        if self.has_local(branch) {
            return None;
        }
        let matching = || {
            self.remote
                .iter()
                .map(String::as_str)
                .filter(move |name| name.split_once('/').is_some_and(|(_, rest)| rest == branch))
        };
        let origin = format!("origin/{branch}");
        matching()
            .find(|name| *name == origin)
            .or_else(|| matching().next().filter(|_| matching().count() == 1))
    }
}

pub fn slug(name: &str) -> String {
    let mut slug = String::new();
    for c in name.chars() {
        let c = if c.is_alphanumeric() || matches!(c, '.' | '_' | '-') {
            c
        } else {
            '-'
        };
        if !(c == '-' && slug.ends_with('-')) {
            slug.push(c);
        }
    }
    let slug = slug.trim_matches(|c| c == '-' || c == '.');
    if slug.is_empty() {
        FALLBACK.into()
    } else {
        slug.into()
    }
}

pub fn folder(root: &Path, project: &str, branch: &str) -> PathBuf {
    let base = root.join(slug(project)).join(slug(branch));
    if !base.exists() {
        return base;
    }
    let name = base
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    (2..)
        .map(|n| base.with_file_name(format!("{name}-{n}")))
        .find(|path| !path.exists())
        .unwrap_or(base)
}

pub fn check_branch(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("Name the branch".into());
    }
    if name.starts_with('-') {
        return Err("A branch name cannot start with -".into());
    }
    let full = format!("refs/heads/{name}");
    gix::validate::reference::branch_name(full.as_str().into())
        .map(|_| ())
        .map_err(|error| format!("Not a valid branch name: {error}"))
}

pub fn branches(dir: &Path) -> Option<Branches> {
    let repo = gix::discover(dir).ok()?;
    let refs = repo.references().ok()?;
    let short = |reference: gix::Reference<'_>| reference.name().shorten().to_string();
    let local: Vec<String> = refs.local_branches().ok()?.flatten().map(short).collect();
    let remote: Vec<String> = refs
        .remote_branches()
        .ok()?
        .flatten()
        .map(short)
        .filter(|name| !name.ends_with("/HEAD"))
        .collect();
    let base = remote_head(&repo)
        .filter(|name| remote.contains(name))
        .or_else(|| main_branch(&repo).filter(|name| local.contains(name)))
        .or_else(|| local.first().cloned());
    Some(Branches {
        local,
        remote,
        base,
    })
}

fn remote_head(repo: &gix::Repository) -> Option<String> {
    let head = repo.find_reference("refs/remotes/origin/HEAD").ok()?;
    match head.target() {
        gix::refs::TargetRef::Symbolic(name) => Some(name.shorten().to_string()),
        gix::refs::TargetRef::Object(_) => None,
    }
}

fn main_branch(repo: &gix::Repository) -> Option<String> {
    let main = repo.main_repo().ok()?;
    let name = main.head_name().ok()??;
    Some(name.shorten().to_string())
}

pub fn create(dir: &Path, path: &Path, branch: &str, base: &str) -> Result<PathBuf, Error> {
    check_branch(branch).map_err(Error::new)?;
    let taken = path
        .read_dir()
        .is_ok_and(|mut entries| entries.next().is_some());
    if taken || path.is_file() {
        return Err(Error::new(format!("{} is already in use", path.display())));
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| Error::new(format!("Could not make {}: {error}", parent.display())))?;
    }
    let known = branches(dir).unwrap_or_default();
    let target = path.as_os_str();
    if let Some(remote) = known.remote_for(branch) {
        cli::run(
            dir,
            &[
                "worktree".as_ref(),
                "add".as_ref(),
                "--track".as_ref(),
                "-b".as_ref(),
                branch.as_ref(),
                target,
                remote.as_ref(),
            ],
        )?;
    } else if known.has_local(branch) {
        cli::run(
            dir,
            &["worktree".as_ref(), "add".as_ref(), target, branch.as_ref()],
        )?;
    } else {
        if base.is_empty() {
            return Err(Error::new("Pick a branch to start from"));
        }
        cli::run(
            dir,
            &[
                "worktree".as_ref(),
                "add".as_ref(),
                "-b".as_ref(),
                branch.as_ref(),
                target,
                base.as_ref(),
            ],
        )?;
    }
    Ok(std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        fixture::{Repo, git},
        worktree::list,
    };

    #[test]
    fn a_slug_keeps_letters_and_joins_the_rest_with_one_dash() {
        assert_eq!(slug("feature/login"), "feature-login");
        assert_eq!(slug("  Fix: the bug!! "), "Fix-the-bug");
        assert_eq!(slug("über/straße"), "über-straße");
        assert_eq!(slug("v1.2_rc"), "v1.2_rc");
        assert_eq!(slug(""), "worktree");
        assert_eq!(slug("../.."), "worktree");
    }

    #[test]
    fn the_folder_is_root_project_branch_and_never_one_in_use() {
        let root = tempfile::tempdir().expect("a temp dir");
        let first = folder(root.path(), "limora", "feature/login");
        assert_eq!(first, root.path().join("limora/feature-login"));
        std::fs::create_dir_all(&first).expect("a folder");
        let second = folder(root.path(), "limora", "feature/login");
        assert_eq!(second, root.path().join("limora/feature-login-2"));
        std::fs::create_dir_all(&second).expect("a folder");
        let third = folder(root.path(), "limora", "feature-login");
        assert_eq!(third, root.path().join("limora/feature-login-3"));
    }

    #[test]
    fn branch_names_follow_git_s_rules() {
        for good in ["fix", "feature/login", "v1.2", "ü"] {
            assert_eq!(check_branch(good), Ok(()), "{good}");
        }
        for bad in [
            "", "-x", "a..b", "a b", "x.lock", "x/", "HEAD", "a~1", "a:b", "@{x}",
        ] {
            assert!(check_branch(bad).is_err(), "{bad:?} passed");
        }
    }

    #[test]
    fn branches_list_local_and_remote_and_start_from_the_remote_head() {
        let source = Repo::init("main");
        source.commit("first", &[("a.txt", Some("a\n"))]);
        source.git(&["branch", "fix"]);
        let alone = branches(&source.top).expect("branches");
        assert_eq!(alone.local, ["fix", "main"]);
        assert!(alone.remote.is_empty());
        assert_eq!(alone.base.as_deref(), Some("main"));
        let out = tempfile::tempdir().expect("a temp dir");
        let from = source.top.to_str().expect("a utf-8 path");
        git(out.path(), &["clone", "-q", from, "clone"]);
        let clone = out.path().join("clone");
        let cloned = branches(&clone).expect("branches");
        assert_eq!(cloned.local, ["main"]);
        assert_eq!(cloned.remote, ["origin/fix", "origin/main"]);
        assert_eq!(cloned.base.as_deref(), Some("origin/main"));
        assert_eq!(cloned.all().count(), 3);
        assert_eq!(branches(out.path()), None);
    }

    #[test]
    fn a_new_branch_starts_from_the_base_and_an_existing_one_is_checked_out() {
        let repo = Repo::init("main");
        let first = repo.commit("first", &[("a.txt", Some("a\n"))]);
        repo.git(&["branch", "old"]);
        repo.commit("second", &[("a.txt", Some("b\n"))]);
        let root = tempfile::tempdir().expect("a temp dir");
        let fresh = folder(root.path(), "repo", "feature/new");
        let made = create(&repo.top, &fresh, "feature/new", "old").expect("created");
        assert_eq!(made, fresh.canonicalize().expect("it exists"));
        let reused = create(&repo.top, &root.path().join("repo/old"), "old", "main")
            .expect("created from the existing branch");
        let listing = list(&repo.top).expect("a listing");
        let row = |path: &Path| {
            listing
                .worktrees
                .iter()
                .find(|worktree| worktree.path == path)
                .map(|worktree| (worktree.branch.clone(), worktree.head.clone()))
        };
        assert_eq!(
            row(&made),
            Some((Some("feature/new".into()), Some(first.clone())))
        );
        assert_eq!(row(&reused), Some((Some("old".into()), Some(first))));
    }

    #[test]
    fn a_branch_only_on_a_remote_is_checked_out_tracking_it() {
        let source = Repo::init("main");
        source.commit("first", &[("a.txt", Some("a\n"))]);
        source.git(&["checkout", "-q", "-b", "release"]);
        let tip = source.commit("release", &[("r.txt", Some("r\n"))]);
        source.git(&["checkout", "-q", "main"]);
        let out = tempfile::tempdir().expect("a temp dir");
        let from = source.top.to_str().expect("a utf-8 path");
        git(out.path(), &["clone", "-q", from, "clone"]);
        let clone = out.path().join("clone");
        let known = branches(&clone).expect("branches");
        assert_eq!(known.remote_for("release"), Some("origin/release"));
        assert_eq!(known.remote_for("main"), None, "main is local");
        assert_eq!(known.remote_for("nope"), None);
        let made = create(
            &clone,
            &out.path().join("release"),
            "release",
            "origin/main",
        )
        .expect("created");
        let listing = list(&clone).expect("a listing");
        let row = listing
            .worktrees
            .iter()
            .find(|worktree| worktree.path == made)
            .expect("listed");
        assert_eq!(row.head.as_deref(), Some(tip.as_str()));
        let upstream = git(&clone, &["rev-parse", "--abbrev-ref", "release@{upstream}"]);
        assert_eq!(upstream.trim(), "origin/release");
    }

    #[test]
    fn a_branch_on_two_remotes_but_not_origin_is_not_guessed() {
        let known = Branches {
            local: vec!["main".into()],
            remote: vec![
                "a/fix".into(),
                "b/fix".into(),
                "b/only".into(),
                "origin/x/y".into(),
            ],
            base: None,
        };
        assert_eq!(known.remote_for("fix"), None);
        assert_eq!(known.remote_for("only"), Some("b/only"));
        assert_eq!(known.remote_for("x/y"), Some("origin/x/y"));
    }

    #[test]
    fn creating_fails_on_a_used_folder_a_bad_name_or_a_branch_in_use() {
        let repo = Repo::init("main");
        repo.commit("first", &[("a.txt", Some("a\n"))]);
        let root = tempfile::tempdir().expect("a temp dir");
        let used = root.path().join("used");
        crate::fixture::write(&used.join("file"), "x");
        assert!(create(&repo.top, &used, "one", "main").is_err());
        assert!(create(&repo.top, &root.path().join("bad"), "a..b", "main").is_err());
        let busy = create(&repo.top, &root.path().join("busy"), "main", "main");
        assert!(busy.is_err(), "main is checked out in the main worktree");
        assert!(create(&repo.top, &root.path().join("nobase"), "two", "").is_err());
        assert_eq!(list(&repo.top).expect("a listing").worktrees.len(), 1);
    }
}
