use super::{Listing, Worktree};
use gix::Repository;
use std::path::{Path, PathBuf};

fn canonical(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned())
}

fn common(repo: &Repository) -> PathBuf {
    canonical(&repo.current_dir().join(repo.common_dir()))
}

pub fn identity(dir: &Path) -> Option<PathBuf> {
    Some(common(&gix::discover(dir).ok()?))
}

pub fn belongs(folder: &Path, repository: &Path) -> bool {
    folder.join(".git").exists()
        && gix::open(folder).is_ok_and(|repo| common(&repo) == canonical(repository))
}

pub fn main_checkout(dir: &Path) -> Option<PathBuf> {
    let main = gix::discover(dir).ok()?.main_repo().ok()?;
    if main.is_bare() {
        return None;
    }
    main.workdir().map(canonical)
}

pub fn list(dir: &Path) -> Option<Listing> {
    let repo = gix::discover(dir).ok()?;
    let main = repo.main_repo().ok()?;
    let bare = main.is_bare() || main.workdir().is_none();
    let path = match main.workdir() {
        Some(top) if !bare => canonical(top),
        _ => common(&main),
    };
    let (branch, head) = head_of(&main);
    let mut worktrees = vec![Worktree {
        path,
        main: true,
        bare,
        branch,
        head,
        locked: false,
        prunable: false,
    }];
    let proxies = repo.worktrees().ok()?;
    let registered = std::fs::read_dir(common(&repo).join("worktrees"))
        .map(|read| read.flatten().filter(|entry| entry.path().is_dir()).count())
        .unwrap_or(0);
    let mut complete = registered == proxies.len();
    for proxy in proxies {
        let locked = proxy.is_locked();
        let prunable = proxy.is_prunable();
        let Ok(base) = proxy.base() else {
            complete = false;
            continue;
        };
        let (branch, head) = proxy
            .into_repo_with_possibly_inaccessible_worktree()
            .map(|linked| head_of(&linked))
            .unwrap_or_default();
        worktrees.push(Worktree {
            path: canonical(&base),
            main: false,
            bare: false,
            branch,
            head,
            locked,
            prunable,
        });
    }
    Some(Listing {
        common: common(&repo),
        worktrees,
        complete,
    })
}

fn head_of(repo: &Repository) -> (Option<String>, Option<String>) {
    let Ok(head) = repo.head() else {
        return (None, None);
    };
    let branch = head.referent_name().map(|name| name.shorten().to_string());
    let id = head.id().map(|id| id.to_string());
    (branch, id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture::{Repo, git};

    fn outside() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().expect("a temp dir");
        let path = dir.path().canonicalize().expect("a canonical temp dir");
        (dir, path)
    }

    fn add(repo: &Path, path: &Path, branch: &str) {
        let path = path.to_str().expect("a utf-8 path");
        git(repo, &["worktree", "add", "-q", "-b", branch, path]);
    }

    fn rows(listing: &Listing) -> Vec<(PathBuf, bool, Option<&str>)> {
        listing
            .worktrees
            .iter()
            .map(|row| (row.path.clone(), row.main, row.branch.as_deref()))
            .collect()
    }

    #[test]
    fn a_repository_alone_lists_its_main_worktree() {
        let repo = Repo::init("main");
        repo.commit("first", &[("a.txt", Some("a\n"))]);
        let listing = list(&repo.top).expect("a listing");
        assert_eq!(rows(&listing), [(repo.top.clone(), true, Some("main"))]);
        assert_eq!(listing.common, repo.top.join(".git"));
        let main = listing.main().expect("a main worktree");
        assert_eq!(main.head.as_deref(), Some(repo.head().as_str()));
        assert!(!main.locked && !main.prunable && !main.bare && !main.detached());
        assert_eq!(main_checkout(&repo.top), Some(repo.top.clone()));
        assert_eq!(identity(&repo.top), Some(listing.common.clone()));
    }

    #[test]
    fn linked_worktrees_list_from_any_of_them_and_from_nested_folders() {
        let repo = Repo::init("main");
        repo.commit("first", &[("src/a.txt", Some("a\n"))]);
        let (_dir, out) = outside();
        let (one, two) = (out.join("one"), out.join("two"));
        add(&repo.top, &one, "feature");
        add(&repo.top, &two, "fix");
        let expected = [
            (repo.top.clone(), true, Some("main")),
            (one.clone(), false, Some("feature")),
            (two.clone(), false, Some("fix")),
        ];
        let from_main = list(&repo.top).expect("a listing");
        assert_eq!(rows(&from_main), expected);
        for place in [one.clone(), two.join("src"), repo.top.join("src")] {
            let listing = list(&place).expect("a listing");
            assert_eq!(listing, from_main, "listed from {}", place.display());
            assert_eq!(identity(&place), Some(repo.top.join(".git")));
            assert_eq!(main_checkout(&place), Some(repo.top.clone()));
        }
        let nested = two.join("src");
        assert_eq!(from_main.holding(&nested).map(|w| &w.path), Some(&two));
        assert_eq!(from_main.holding(&out), None);
    }

    #[test]
    fn a_bare_repository_lists_itself_and_its_linked_worktrees() {
        let source = Repo::init("main");
        source.commit("first", &[("a.txt", Some("a\n"))]);
        let (_dir, out) = outside();
        let bare = out.join("project.git");
        let from = source.top.to_str().expect("a utf-8 path");
        git(&out, &["clone", "-q", "--bare", from, "project.git"]);
        let work = out.join("work");
        add(&bare, &work, "feature");
        let listing = list(&work).expect("a listing");
        assert_eq!(
            rows(&listing),
            [
                (bare.clone(), true, Some("main")),
                (work.clone(), false, Some("feature"))
            ]
        );
        assert!(listing.worktrees[0].bare);
        assert_eq!(listing.main(), None);
        assert_eq!(listing.common, bare);
        assert_eq!(list(&bare).expect("a listing from the bare dir"), listing);
        assert_eq!(main_checkout(&work), None);
        assert_eq!(
            listing
                .checkouts()
                .map(|w| w.path.clone())
                .collect::<Vec<_>>(),
            [work]
        );
    }

    #[test]
    fn a_detached_worktree_has_its_commit_and_no_branch() {
        let repo = Repo::init("main");
        let first = repo.commit("first", &[("a.txt", Some("a\n"))]);
        repo.commit("second", &[("a.txt", Some("b\n"))]);
        let (_dir, out) = outside();
        let loose = out.join("loose");
        let path = loose.to_str().expect("a utf-8 path");
        repo.git(&["worktree", "add", "-q", "--detach", path, &first]);
        let listing = list(&repo.top).expect("a listing");
        let row = &listing.worktrees[1];
        assert_eq!(row.path, loose);
        assert!(row.detached());
        assert_eq!(row.head.as_deref(), Some(first.as_str()));
        repo.git(&["checkout", "-q", "--detach"]);
        assert!(list(&repo.top).expect("a listing").worktrees[0].detached());
    }

    #[test]
    fn locked_and_prunable_worktrees_are_marked() {
        let repo = Repo::init("main");
        repo.commit("first", &[("a.txt", Some("a\n"))]);
        let (_dir, out) = outside();
        let (kept, gone) = (out.join("kept"), out.join("gone"));
        add(&repo.top, &kept, "kept");
        add(&repo.top, &gone, "gone");
        let path = kept.to_str().expect("a utf-8 path");
        repo.git(&["worktree", "lock", "--reason", "usb", path]);
        std::fs::remove_dir_all(&gone).expect("the folder goes");
        let listing = list(&repo.top).expect("a listing");
        let flags: Vec<_> = listing
            .worktrees
            .iter()
            .map(|row| (row.path.clone(), row.locked, row.prunable))
            .collect();
        assert_eq!(
            flags,
            [
                (repo.top.clone(), false, false),
                (gone.clone(), false, true),
                (kept, true, false),
            ]
        );
        assert_eq!(listing.worktrees[1].branch.as_deref(), Some("gone"));
        assert_eq!(
            listing.holding(&gone.join("src")),
            Some(&listing.worktrees[1])
        );
    }

    #[test]
    fn a_folder_belongs_only_while_its_marker_points_into_the_repository() {
        let repo = Repo::init("main");
        repo.commit("first", &[("a.txt", Some("a\n"))]);
        let other = Repo::init("main");
        let (_dir, out) = outside();
        let one = out.join("one");
        add(&repo.top, &one, "one");
        let common = repo.top.join(".git");
        assert!(belongs(&one, &common));
        assert!(belongs(&repo.top, &common));
        assert!(!belongs(&other.top, &common));
        assert!(!belongs(&one.join("src"), &common));
        std::fs::remove_dir_all(&one).expect("the folder goes");
        std::fs::create_dir_all(&one).expect("a plain folder");
        assert!(!belongs(&one, &common));
        let listing = list(&repo.top).expect("a listing");
        assert!(listing.complete);
        let gitdir = repo.top.join(".git/worktrees/one/gitdir");
        std::fs::remove_file(gitdir).expect("the registration breaks");
        let broken = list(&repo.top).expect("a listing");
        assert!(
            !broken.complete,
            "an unreadable entry makes the listing partial"
        );
    }

    #[test]
    fn a_plain_folder_has_no_worktrees() {
        let (_dir, out) = outside();
        assert_eq!(list(&out), None);
        assert_eq!(identity(&out), None);
        assert_eq!(main_checkout(&out), None);
        assert_eq!(list(&out.join("missing")), None);
    }
}
