use super::*;
use crate::fixture::{Repo, git};

fn file_url(repo: &Repo) -> String {
    format!("file://{}", repo.top.display())
}

fn address(repo: &Repo) -> Address {
    parse(&file_url(repo)).expect("a file address")
}

/// Three commits on main, one more on fix/gears, a tag and a pull request.
fn origin() -> Repo {
    let repo = Repo::init("main");
    for text in ["one", "two", "three"] {
        repo.commit(text, &[("a.txt", Some(text))]);
    }
    repo.git(&["tag", "v1", "HEAD~1"]);
    repo.git(&["checkout", "-q", "-b", "fix/gears"]);
    repo.commit("gears", &[("gears.txt", Some("x"))]);
    repo.git(&["checkout", "-q", "main"]);
    repo.git(&["checkout", "-q", "-b", "outside", "HEAD~1"]);
    repo.commit("offered", &[("offered.txt", Some("y"))]);
    repo.git(&["update-ref", "refs/pull/7/head", "HEAD"]);
    repo.git(&["checkout", "-q", "main"]);
    repo.git(&["branch", "-q", "-D", "outside"]);
    repo
}

fn cloned(address: &Address, folder: &Path) -> (Found, Option<String>) {
    let cancel = Cancel::default();
    let found = check(address, &cancel).expect("the origin answers");
    let note = start(&found, folder, &cancel, &mut |_| {}).expect("a clone");
    (found, note)
}

fn count(folder: &Path, reference: &str) -> String {
    git(folder, &["rev-list", "--count", reference])
        .trim()
        .to_owned()
}

#[test]
fn a_clone_is_usable_first_and_ends_as_a_plain_one() {
    let origin = origin();
    let dir = tempfile::tempdir().unwrap();
    let ours = dir.path().join("new/parent/ours");
    let mut last = Progress::default();
    let cancel = Cancel::default();
    let found = check(&address(&origin), &cancel).unwrap();
    assert_eq!(found.branch.as_deref(), Some("main"));
    start(&found, &ours, &cancel, &mut |progress| last = progress).unwrap();
    assert!(last.percent > 0.);
    assert_eq!(fs::read_to_string(ours.join("a.txt")).unwrap(), "three");
    assert_eq!(count(&ours, "HEAD"), "1");
    assert!(unfilled(&ours));

    fill(&ours, &cancel, &mut |_| {}).unwrap();
    assert!(!unfilled(&ours));
    let plain = dir.path().join("plain");
    let url = file_url(&origin);
    git(dir.path(), &["clone", "-q", &url, "plain"]);
    let refs = |folder: &Path| {
        git(
            folder,
            &["for-each-ref", "--format=%(refname) %(objectname)"],
        )
    };
    let without_head = |text: String| -> Vec<String> {
        text.lines()
            .filter(|line| !line.starts_with("refs/remotes/origin/HEAD"))
            .map(str::to_owned)
            .collect()
    };
    assert_eq!(without_head(refs(&ours)), without_head(refs(&plain)));
    let config = |folder: &Path| git(folder, &["config", "--local", "--list"]);
    assert_eq!(config(&ours), config(&plain));
    assert_eq!(count(&ours, "--all"), count(&plain, "--all"));
}

#[test]
fn a_link_s_branch_is_told_from_the_path_after_it() {
    let origin = origin();
    let mut address = address(&origin);
    address.reference = Some("fix/gears/src/a.rs".into());
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("a");
    let (found, _) = cloned(&address, &folder);
    assert_eq!(found.branch.as_deref(), Some("fix/gears"));
    assert!(folder.join("gears.txt").exists());

    address.reference = Some("v1".into());
    let folder = dir.path().join("b");
    cloned(&address, &folder);
    assert_eq!(fs::read_to_string(folder.join("a.txt")).unwrap(), "two");
    fill(&folder, &Cancel::default(), &mut |_| {}).unwrap();
    assert_eq!(count(&folder, "origin/main"), "3");

    address.reference = Some("nope".into());
    let found = check(&address, &Cancel::default()).unwrap();
    assert_eq!(found.missing.as_deref(), Some("Branch nope"));
    assert_eq!(found.branch.as_deref(), Some("main"));
}

#[test]
fn a_pull_request_s_link_ends_on_its_branch_with_its_history() {
    let origin = origin();
    let mut address = address(&origin);
    address.pull = Some(7);
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("a");
    let (found, note) = cloned(&address, &folder);
    assert_eq!((found.pull, note), (Some(7), None));
    assert!(folder.join("offered.txt").exists());
    let branch = git(&folder, &["branch", "--show-current"]);
    assert_eq!(branch.trim(), "pr-7");
    fill(&folder, &Cancel::default(), &mut |_| {}).unwrap();
    assert_eq!(count(&folder, "pr-7"), "3");
    assert_eq!(count(&folder, "origin/main"), "3");

    address.pull = Some(8);
    let found = check(&address, &Cancel::default()).unwrap();
    assert_eq!(found.missing.as_deref(), Some("Pull request #8"));
}

#[test]
fn history_is_adopted_and_leaves_nothing_behind() {
    let origin = origin();
    let mut address = address(&origin);
    address.pull = Some(7);
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("a");
    cloned(&address, &folder);
    let (git_dir, cancel) = (folder.join(".git"), Cancel::default());
    let store = git_dir.join(STORE);
    let url = file_url(&origin);
    let run = Run {
        dir: &folder,
        url: &url,
        cancel: &cancel,
        limit: None,
    };
    assert_eq!(adopt(&git_dir, &store, &run, &mut |_| {}), Some(()));
    assert_eq!(count(&folder, "pr-7"), "3");
    git(&folder, &["fsck", "--strict"]);

    let folder = dir.path().join("b");
    cloned(&address, &folder);
    let store = folder.join(".git").join(STORE);
    // As a run that was killed leaves it.
    fs::create_dir_all(store.join("objects")).unwrap();
    fill(&folder, &cancel, &mut |_| {}).unwrap();
    assert!(!store.exists());
    assert_eq!(count(&folder, "pr-7"), "3");
}

#[test]
fn history_comes_even_when_the_first_commit_was_replaced() {
    let origin = origin();
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("a");
    cloned(&address(&origin), &folder);
    let started = git(&folder, &["rev-parse", "HEAD"]);
    origin.git(&["checkout", "-q", "main"]);
    origin.git(&["branch", "-q", "-D", "fix/gears"]);
    origin.git(&["commit", "-q", "--amend", "-m", "replaced"]);
    fill(&folder, &Cancel::default(), &mut |_| {}).unwrap();
    assert_eq!(count(&folder, "origin/main"), "3");
    assert_eq!(git(&folder, &["rev-parse", "HEAD"]), started);
    git(&folder, &["fsck", "--strict"]);
}

#[test]
fn small_and_empty_repositories_clone_and_fill() {
    let dir = tempfile::tempdir().unwrap();
    let single = Repo::init("main");
    single.commit("one", &[("a.txt", Some("one"))]);
    single.git(&["branch", "other"]);
    let folder = dir.path().join("single");
    cloned(&address(&single), &folder);
    fill(&folder, &Cancel::default(), &mut |_| {}).unwrap();
    assert_eq!(count(&folder, "origin/other"), "1");

    let empty = Repo::init("main");
    let folder = dir.path().join("empty");
    let (found, _) = cloned(&address(&empty), &folder);
    assert_eq!(found.branch, None);
    fill(&folder, &Cancel::default(), &mut |_| {}).unwrap();
    assert!(!unfilled(&folder));
}

#[test]
fn a_stopped_clone_leaves_no_folder() {
    let origin = Repo::init("main");
    // Large enough that git is still at it when it is stopped.
    let text: String = (0..400_000)
        .map(|n: u32| format!("{}\n", n.wrapping_mul(2_654_435_761)))
        .collect();
    origin.commit("one", &[("a.txt", Some(&text))]);
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("a");
    let cancel = Cancel::default();
    let found = check(&address(&origin), &cancel).unwrap();
    let stopped = start(&found, &folder, &cancel.clone(), &mut |_| cancel.cancel());
    assert_eq!(stopped, Err(Failure::Cancelled));
    assert!(!folder.exists());
}

#[test]
fn a_taken_folder_is_opened_if_it_is_the_same_and_passed_by_if_not() {
    let origin = origin();
    let address = address(&origin);
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join(&address.name);
    let second = dir.path().join(format!("{}-2", address.name));
    let look = |held: &[PathBuf]| landing(dir.path(), &address, held);
    assert_eq!(look(&[]), Some(Landing::Free(first.clone())));
    assert_eq!(
        look(std::slice::from_ref(&first)),
        Some(Landing::Beside(second.clone()))
    );
    fs::create_dir(&first).unwrap();
    assert_eq!(look(&[]), Some(Landing::Free(first.clone())));
    fs::write(first.join("notes"), "").unwrap();
    assert_eq!(look(&[]), Some(Landing::Beside(second)));
    fs::remove_file(first.join("notes")).unwrap();
    cloned(&address, &first);
    assert_eq!(look(&[]), Some(Landing::Here(first)));
}

#[test]
fn a_missing_repository_is_a_failure_in_plain_words() {
    let dir = tempfile::tempdir().unwrap();
    let address = parse(&format!("file://{}/none.git", dir.path().display())).unwrap();
    let Err(Failure::Failed(text)) = check(&address, &Cancel::default()) else {
        panic!("nothing is there");
    };
    assert!(text.starts_with("No repository there"), "{text}");
}
