use super::{
    sessions::{Session, State, session},
    worktrees::{self, Gather, Signals, Worktree},
};
use crate::desktop::spaces as store;
use limora_core::api::Recording;
use limora_git::worktree::{self as git_worktree, Listing};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

type Listed = HashMap<PathBuf, Option<Listing>>;

#[derive(Clone, Debug, Default)]
pub struct Space {
    pub name: String,
    /// The saved icon's name, when the user picked one.
    pub icon: Option<String>,
    pub path: PathBuf,
    pub sessions: Vec<Session>,
    pub worktrees: Vec<Worktree>,
    pub common: Option<PathBuf>,
}

impl Space {
    pub fn worktree_of(&self, session: &Session) -> Option<(usize, &Worktree)> {
        self.worktrees
            .iter()
            .enumerate()
            .find(|(_, worktree)| worktree.sessions.contains(&session.selector))
    }
}

fn listed_for(saved: &store::Spaces, listed: &mut Listed, signals: &Signals) {
    for space in &saved.spaces {
        listed
            .entry(space.path.clone())
            .or_insert_with(|| worktrees::listing(&space.path, signals, None));
    }
}

fn lists<'a>(saved: &store::Spaces, listed: &'a Listed) -> Vec<Option<&'a Listing>> {
    saved
        .spaces
        .iter()
        .map(|space| listed.get(&space.path).and_then(Option::as_ref))
        .collect()
}

fn owners(saved: &store::Spaces, listed: &Listed) -> Vec<bool> {
    let paths: Vec<&Path> = saved
        .spaces
        .iter()
        .map(|space| space.path.as_path())
        .collect();
    worktrees::repositories(&lists(saved, listed), &paths)
}

fn apply(
    spaces: &mut store::Spaces,
    adopted: &[PathBuf],
    listed: &mut Listed,
    gather: &Gather,
    opened: &[&Path],
) -> Vec<Vec<PathBuf>> {
    for top in adopted {
        if spaces.owner(top, false).is_none() {
            spaces.insert(top.clone());
        }
    }
    listed_for(spaces, listed, &gather.signals);
    let owns = owners(spaces, listed);
    let mut plan = Vec::new();
    for (space, owns) in spaces.spaces.iter_mut().zip(owns) {
        let listing = listed.get(&space.path).and_then(Option::as_ref);
        let paths = worktrees::found(&space.path, listing, owns);
        let folder = space.path.clone();
        space.remember(&paths, gather.show_new, |path| worktrees::id(&folder, path));
        for path in paths.iter().skip(1) {
            if opened.iter().any(|start| start.starts_with(path)) {
                space.opened(path);
            }
        }
        if let Some(listing) = listing.filter(|listing| owns && listing.complete) {
            let registered: Vec<PathBuf> = listing
                .checkouts()
                .map(|worktree| worktree.path.clone())
                .collect();
            space.retire(&registered, |path| {
                git_worktree::belongs(path, &listing.common)
            });
        }
        plan.push(paths);
    }
    plan
}

/// The saved spaces in order, each with the sessions started inside it. A
/// running session started outside every space saves its git project (or
/// folder) as a new space, so nothing running is hidden; old ended
/// recordings never add spaces.
pub(super) fn spaces(root: &Path, list: &[Recording], gather: &Gather) -> Vec<Space> {
    let signals = &gather.signals;
    let started: Vec<(PathBuf, Session)> = list
        .iter()
        .filter_map(|entry| {
            // Empty when unreported: such a session joins no space and adds none.
            let start = PathBuf::from(entry.last_process["cwd"].as_str().unwrap_or(""));
            // Saved spaces are canonical; a symlinked start must match them.
            let start = start.canonicalize().unwrap_or(start);
            Some((start, session(entry)?))
        })
        .collect();
    let saved = store::load(root);
    let mut listed = Listed::new();
    listed_for(&saved, &mut listed, signals);
    let adopted = adoptions(&saved, &started, &mut listed, signals);
    let opened: Vec<&Path> = started
        .iter()
        .filter(|(_, session)| session.state != State::Ended)
        .map(|(start, _)| start.as_path())
        .collect();
    let mut changed = saved.clone();
    let plan = apply(&mut changed, &adopted, &mut listed, gather, &opened);
    // Unsaved, the new spaces still show for this refresh.
    let (saved, plan) = if changed == saved {
        worktrees::saved_ids(&saved);
        (changed, plan)
    } else {
        let mut planned = None;
        let stored = store::update(root, |spaces| {
            planned = Some(apply(spaces, &adopted, &mut listed, gather, &opened));
        });
        match (stored, planned) {
            (Ok(stored), Some(planned)) => {
                worktrees::saved_ids(&stored);
                (stored, planned)
            }
            _ => (changed, plan),
        }
    };
    let mut spaces = shown(&saved, &plan, &listed);
    for (start, session) in started {
        let settled = session.state == State::Ended || !start.exists();
        if let Some(space) = saved
            .owner(&start, settled)
            .and_then(|at| spaces.get_mut(at))
        {
            let at = worktrees::holding(&space.worktrees, &start);
            if let Some(worktree) = space.worktrees.get_mut(at) {
                worktree.sessions.push(session.selector.clone());
            }
            space.sessions.push(session);
        }
    }
    for space in &mut spaces {
        space
            .sessions
            .sort_by(|a, b| a.created.cmp(&b.created).then(a.selector.cmp(&b.selector)));
    }
    spaces
}

fn shown(saved: &store::Spaces, plan: &[Vec<PathBuf>], listed: &Listed) -> Vec<Space> {
    saved
        .spaces
        .iter()
        .zip(plan)
        .map(|(space, paths)| {
            let listing = listed.get(&space.path).and_then(Option::as_ref);
            Space {
                name: space
                    .name
                    .clone()
                    .unwrap_or_else(|| folder_name(&space.path)),
                icon: space.icon.clone(),
                path: space.path.clone(),
                sessions: Vec::new(),
                worktrees: worktrees::join(space, paths, listing),
                common: listing.map(|listing| listing.common.clone()),
            }
        })
        .collect()
}

fn joins(
    saved: &store::Spaces,
    listed: &mut Listed,
    signals: &Signals,
    start: &Path,
    identity: &Path,
) -> bool {
    if start.starts_with(identity) {
        return false;
    }
    let owns = owners(saved, listed);
    let Some(space) = saved
        .spaces
        .iter()
        .zip(owns)
        .filter(|(_, owns)| *owns)
        .map(|(space, _)| space.path.clone())
        .find(|path| {
            let listing = listed.get(path).and_then(Option::as_ref);
            listing.is_some_and(|listing| listing.common == identity)
        })
    else {
        return false;
    };
    let claimable = |listing: &Listing| {
        listing
            .holding(start)
            .is_some_and(|worktree| !space.starts_with(&worktree.path))
    };
    let current = listed.get(&space).and_then(Option::as_ref);
    if current.is_some_and(|listing| listing.holding(start).is_some()) {
        return current.is_some_and(claimable);
    }
    let fresh = worktrees::listing(&space, signals, Some(worktrees::seen(start)));
    let joined = fresh.as_ref().is_some_and(claimable);
    listed.insert(space, fresh);
    joined
}

fn adoptions(
    saved: &store::Spaces,
    started: &[(PathBuf, Session)],
    listed: &mut Listed,
    signals: &Signals,
) -> Vec<PathBuf> {
    let mut tops: HashMap<&Path, PathBuf> = HashMap::new();
    let mut repos: HashMap<PathBuf, PathBuf> = HashMap::new();
    for (start, session) in started {
        if session.state == State::Ended
            || !start.is_absolute()
            || saved.owner(start, !start.exists()).is_some()
            || saved.dismissed(start, session.created)
            || tops.contains_key(start.as_path())
        {
            continue;
        }
        let found = worktrees::start(start);
        let identity = found.identity;
        if identity
            .as_deref()
            .is_some_and(|identity| joins(saved, listed, signals, start, identity))
        {
            continue;
        }
        let top = identity
            .as_ref()
            .and_then(|identity| repos.get(identity).cloned())
            .unwrap_or(found.top);
        if !saved.dismissed(&top, session.created) {
            if let Some(identity) = identity {
                repos.entry(identity).or_insert_with(|| top.clone());
            }
            tops.insert(start, top);
        }
    }
    // Deepest first, so a nested project is not swallowed by an outer
    // folder adopted earlier; sorted, so the saved order is stable.
    let mut adopted: Vec<&PathBuf> = tops.values().collect();
    adopted.sort_by(|a, b| (b.components().count(), a).cmp(&(a.components().count(), b)));
    adopted.dedup();
    adopted.into_iter().cloned().collect()
}

/// A folder's own name, the default name of a space.
pub fn folder_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn none() -> Gather {
        Gather {
            signals: Signals::new(),
            show_new: true,
        }
    }

    fn typed(list: &Value) -> Vec<Recording> {
        serde_json::from_value(list.clone()).unwrap()
    }

    #[test]
    fn sessions_join_saved_spaces_and_unknown_folders_become_spaces() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let project = root.path().join("project");
        let other = root.path().join("other");
        let empty = root.path().join("empty");
        for folder in [&project, &other, &empty] {
            std::fs::create_dir(folder)?;
        }
        let (project, other, empty) = (
            project.canonicalize()?,
            other.canonicalize()?,
            empty.canonicalize()?,
        );
        store::add(root.path(), &empty)?;
        store::add(root.path(), &project)?;
        let entry = |name: &str, cwd: &Path| {
            json!({ "name": name, "connected": true, "last_process":
                { "phase": "running", "cwd": cwd, "command": ["/usr/bin/zsh"] } })
        };
        let mut old = entry("c", &root.path().join("gone"));
        old["last_process"]["phase"] = json!("exited");
        let list = typed(&json!([
            entry("a", &project.join("src")),
            entry("b", &other),
            old
        ]));
        let found = spaces(root.path(), &list, &none());
        let summary: Vec<_> = found
            .iter()
            .map(|space| (space.path.clone(), space.sessions.len()))
            .collect();
        // Saved order first, empty spaces kept, the stray running folder
        // appended; the old ended recording adds nothing.
        assert_eq!(
            summary,
            [(empty, 0), (project.clone(), 1), (other.clone(), 1)]
        );
        assert_eq!(store::load(root.path()).paths().last(), Some(&other));
        // A removed space stays removed while its old session still runs.
        store::remove(root.path(), &other)?;
        let found = spaces(root.path(), &list, &none());
        assert!(found.iter().all(|space| space.path != other));
        // A custom name replaces the folder's.
        store::edit(root.path(), &project, Some("api".into()), None)?;
        let found = spaces(root.path(), &list, &none());
        assert_eq!(found[1].name, "api");
        Ok(())
    }

    fn git(dir: &Path, args: &[&str]) {
        let done = std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "Ada")
            .env("GIT_AUTHOR_EMAIL", "ada@example.com")
            .env("GIT_COMMITTER_NAME", "Ada")
            .env("GIT_COMMITTER_EMAIL", "ada@example.com")
            .output()
            .expect("git runs");
        assert!(done.status.success(), "git {args:?}: {done:?}");
    }

    fn project(at: &Path) -> PathBuf {
        std::fs::create_dir_all(at.join("src")).expect("a project folder");
        std::fs::write(at.join("src/a.txt"), "a\n").expect("a file");
        git(at, &["init", "-q", "-b", "main"]);
        git(at, &["add", "."]);
        git(at, &["commit", "-q", "-m", "first"]);
        at.canonicalize().expect("a canonical project")
    }

    fn linked(main: &Path, at: &Path, branch: &str) -> PathBuf {
        let path = at.to_str().expect("a utf-8 path");
        git(main, &["worktree", "add", "-q", "-b", branch, path]);
        at.canonicalize().expect("a canonical worktree")
    }

    fn running(name: &str, cwd: &Path) -> Value {
        json!({ "name": name, "connected": true, "last_process":
            { "phase": "running", "cwd": cwd, "command": ["/usr/bin/zsh"] } })
    }

    fn grouped(space: &Space) -> Vec<(PathBuf, Option<String>, Vec<String>)> {
        space
            .worktrees
            .iter()
            .map(|w| (w.path.clone(), w.branch.clone(), w.sessions.clone()))
            .collect()
    }

    #[test]
    fn a_session_in_a_linked_worktree_joins_its_projects_space() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let disk = tempfile::tempdir()?;
        let main = project(&disk.path().join("app"));
        let feature = linked(&main, &disk.path().join("app-feature"), "feature");
        store::add(root.path(), &main)?;
        let list = typed(&json!([
            running("a", &main.join("src")),
            running("b", &feature.join("src")),
        ]));
        let found = spaces(root.path(), &list, &none());
        assert_eq!(found.len(), 1, "no space for the worktree folder");
        assert_eq!(found[0].path, main);
        assert_eq!(found[0].sessions.len(), 2);
        assert_eq!(
            grouped(&found[0]),
            [
                (main.clone(), Some("main".into()), vec!["a".to_owned()]),
                (
                    feature.clone(),
                    Some("feature".into()),
                    vec!["b".to_owned()]
                ),
            ]
        );
        assert!(found[0].worktrees[0].main && !found[0].worktrees[1].main);
        let ids: Vec<String> = found[0].worktrees.iter().map(|w| w.id.clone()).collect();
        let saved = store::load(root.path());
        let kept: Vec<String> = saved.spaces[0]
            .worktrees
            .iter()
            .map(|w| w.id.clone())
            .collect();
        assert_eq!(kept, ids);
        let again = spaces(root.path(), &list, &none());
        let reread: Vec<String> = again[0].worktrees.iter().map(|w| w.id.clone()).collect();
        assert_eq!(reread, ids, "ids are stable");
        let later = linked(&main, &disk.path().join("app-later"), "later");
        let list = typed(&json!([running("c", &later)]));
        let found = spaces(root.path(), &list, &none());
        assert_eq!(
            found.len(),
            1,
            "a worktree made after the listing still joins"
        );
        assert_eq!(
            found[0]
                .worktree_of(&found[0].sessions[0])
                .map(|(at, _)| at),
            Some(2)
        );
        assert_eq!(found[0].worktrees[2].label(), "later");
        Ok(())
    }

    #[test]
    fn a_linked_worktree_with_no_space_adds_the_main_checkout() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let disk = tempfile::tempdir()?;
        let main = project(&disk.path().join("app"));
        let feature = linked(&main, &disk.path().join("app-feature"), "feature");
        let list = typed(&json!([running("b", &feature.join("src"))]));
        let found = spaces(root.path(), &list, &none());
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].path, main);
        assert_eq!(
            grouped(&found[0]),
            [
                (main.clone(), Some("main".into()), vec![]),
                (
                    feature.clone(),
                    Some("feature".into()),
                    vec!["b".to_owned()]
                ),
            ]
        );
        assert_eq!(store::load(root.path()).paths(), [main]);
        Ok(())
    }

    #[test]
    fn a_removed_project_stays_removed_for_its_worktrees() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let disk = tempfile::tempdir()?;
        let main = project(&disk.path().join("app"));
        let feature = linked(&main, &disk.path().join("app-feature"), "feature");
        store::add(root.path(), &main)?;
        store::remove(root.path(), &main)?;
        let list = typed(&json!([running("b", &feature)]));
        assert!(spaces(root.path(), &list, &none()).is_empty());
        Ok(())
    }

    #[test]
    fn a_bare_repositorys_worktree_becomes_the_space() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let disk = tempfile::tempdir()?;
        let source = project(&disk.path().join("source"));
        let from = source.to_str().expect("a utf-8 path");
        git(disk.path(), &["clone", "-q", "--bare", from, "app.git"]);
        let bare = disk.path().join("app.git");
        let one = linked(&bare, &disk.path().join("one"), "one");
        let two = linked(&bare, &disk.path().join("two"), "two");
        let list = typed(&json!([running("a", &one), running("b", &two)]));
        let found = spaces(root.path(), &list, &none());
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].path, one);
        assert_eq!(
            grouped(&found[0]),
            [
                (one.clone(), Some("one".into()), vec!["a".to_owned()]),
                (two.clone(), Some("two".into()), vec!["b".to_owned()]),
            ]
        );
        Ok(())
    }

    #[test]
    fn a_plain_folder_has_one_implicit_worktree() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let disk = tempfile::tempdir()?;
        let folder = disk.path().canonicalize()?;
        store::add(root.path(), &folder)?;
        let list = typed(&json!([running("a", &folder)]));
        let found = spaces(root.path(), &list, &none());
        assert_eq!(
            grouped(&found[0]),
            [(folder.clone(), None, vec!["a".to_owned()])]
        );
        assert!(found[0].worktrees[0].main);
        Ok(())
    }

    fn folder(at: &Path) -> PathBuf {
        std::fs::create_dir_all(at).expect("a folder");
        at.canonicalize().expect("a canonical folder")
    }

    fn moved(common: &Path, count: u64) -> Gather {
        Gather {
            signals: Signals::from([(common.to_owned(), (u64::MAX, count))]),
            show_new: true,
        }
    }

    fn paths(space: &Space) -> Vec<(PathBuf, bool)> {
        space
            .worktrees
            .iter()
            .map(|worktree| (worktree.path.clone(), worktree.new))
            .collect()
    }

    #[test]
    fn a_half_made_worktree_shows_no_row_until_its_marker_exists() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let disk = tempfile::tempdir()?;
        let main = project(&disk.path().join("app"));
        let common = main.join(".git");
        store::add(root.path(), &main)?;
        spaces(root.path(), &[], &moved(&common, 0));
        let half = linked(&main, &disk.path().join("app-half"), "half");
        let marker = std::fs::read(half.join(".git"))?;
        std::fs::remove_file(half.join(".git"))?;
        let found = spaces(root.path(), &[], &moved(&common, 1));
        assert_eq!(paths(&found[0]), [(main.clone(), false)]);
        assert!(store::load(root.path()).spaces[0].worktree(&half).is_none());
        std::fs::write(half.join(".git"), marker)?;
        let found = spaces(root.path(), &[], &moved(&common, 2));
        assert_eq!(paths(&found[0]), [(main, false), (half, true)]);
        Ok(())
    }

    #[test]
    fn new_worktrees_are_marked_until_opened_and_hidden_with_the_setting_off() -> anyhow::Result<()>
    {
        let root = tempfile::tempdir()?;
        let disk = tempfile::tempdir()?;
        let main = project(&disk.path().join("app"));
        let common = main.join(".git");
        let old = linked(&main, &disk.path().join("app-old"), "old");
        store::add(root.path(), &main)?;
        let found = spaces(root.path(), &[], &moved(&common, 0));
        assert_eq!(
            paths(&found[0]),
            [(main.clone(), false), (old.clone(), false)]
        );
        let fresh = linked(&main, &disk.path().join("app-fresh"), "fresh");
        let new = |found: &[Space]| {
            let worktree = found[0].worktrees.iter().find(|w| w.path == fresh);
            worktree.expect("the fresh worktree").new
        };
        assert!(new(&spaces(root.path(), &[], &moved(&common, 1))));
        let list = typed(&json!([running("a", &fresh.join("src"))]));
        let found = spaces(root.path(), &list, &moved(&common, 1));
        assert!(!new(&found), "a tab opened there clears the mark");
        let saved = store::load(root.path());
        assert!(saved.spaces[0].worktree(&fresh).is_some_and(|w| !w.new));
        let quiet = linked(&main, &disk.path().join("app-quiet"), "quiet");
        let mut off = moved(&common, 2);
        off.show_new = false;
        let found = spaces(root.path(), &[], &off);
        let shown = found[0].worktrees.iter().find(|w| w.path == quiet);
        assert!(shown.is_some_and(|w| w.hidden && !w.new));
        assert!(
            found[0]
                .worktrees
                .iter()
                .filter(|w| w.path != quiet)
                .all(|w| !w.hidden)
        );
        Ok(())
    }

    #[test]
    fn sessions_of_a_removed_worktree_stay_under_the_space() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let disk = tempfile::tempdir()?;
        let main = project(&disk.path().join("app"));
        let common = main.join(".git");
        let feature = linked(&main, &disk.path().join("app-feature"), "feature");
        store::add(root.path(), &main)?;
        let mut ended = running("a", &feature);
        ended["last_process"]["phase"] = json!("exited");
        let list = typed(&json!([ended, running("b", &feature.join("src"))]));
        let found = spaces(root.path(), &list, &moved(&common, 0));
        assert_eq!(found[0].sessions.len(), 2);
        let path = feature.to_str().expect("a utf-8 path");
        git(&main, &["worktree", "remove", "--force", path]);
        let found = spaces(root.path(), &list, &moved(&common, 1));
        assert_eq!(found.len(), 1, "no space for the removed folder");
        assert_eq!(found[0].sessions.len(), 2, "its sessions stay");
        assert_eq!(paths(&found[0]), [(main.clone(), false)]);
        let saved = store::load(root.path());
        assert!(saved.spaces[0].worktree(&feature).is_some_and(|w| w.gone));
        Ok(())
    }

    #[test]
    fn a_shell_beside_a_subfolder_space_adopts_its_project() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let disk = tempfile::tempdir()?;
        let main = project(&disk.path().join("r"));
        let (sub, other) = (folder(&main.join("sub")), folder(&main.join("other")));
        store::add(root.path(), &sub)?;
        let list = typed(&json!([running("a", &other)]));
        let found = spaces(root.path(), &list, &none());
        let summary: Vec<_> = found
            .iter()
            .map(|space| (space.path.clone(), space.sessions.len()))
            .collect();
        assert_eq!(summary, [(sub, 0), (main, 1)]);
        Ok(())
    }

    #[test]
    fn a_shell_in_a_bare_repository_does_not_relist_each_refresh() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let disk = tempfile::tempdir()?;
        let source = project(&disk.path().join("source"));
        let from = source.to_str().expect("a utf-8 path");
        git(disk.path(), &["clone", "-q", "--bare", from, "app.git"]);
        let bare = disk.path().join("app.git").canonicalize()?;
        let one = linked(&bare, &disk.path().join("one"), "one");
        store::add(root.path(), &one)?;
        let list = typed(&json!([running("a", &bare.join("refs"))]));
        spaces(root.path(), &list, &none());
        let reads = worktrees::reads(&bare);
        for _ in 0..3 {
            let found = spaces(root.path(), &list, &none());
            assert_eq!(found.iter().map(|s| s.sessions.len()).sum::<usize>(), 1);
        }
        assert_eq!(worktrees::reads(&bare), reads);
        Ok(())
    }

    #[test]
    fn listings_follow_their_space_not_its_position() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let disk = tempfile::tempdir()?;
        let a = project(&disk.path().join("a"));
        let a_fix = linked(&a, &disk.path().join("a-fix"), "fix");
        let b = project(&disk.path().join("b"));
        store::add(root.path(), &a)?;
        store::add(root.path(), &b)?;
        let mut saved = store::load(root.path());
        let mut listed = Listed::new();
        listed_for(&saved, &mut listed, &Signals::new());
        saved.reorder(&b, Some(&a));
        let plan = apply(&mut saved, &[], &mut listed, &none(), &[]);
        assert_eq!(plan, [vec![b.clone()], vec![a.clone(), a_fix.clone()]]);
        let shown = shown(&saved, &plan, &listed);
        assert_eq!(shown[0].worktrees[0].branch.as_deref(), Some("main"));
        assert_eq!(shown[0].path, b);
        assert_eq!(shown[1].worktrees[1].path, a_fix);
        Ok(())
    }

    #[test]
    fn a_removed_worktree_stops_claiming_only_after_a_full_listing() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let disk = tempfile::tempdir()?;
        let main = project(&disk.path().join("app"));
        let feature = linked(&main, &disk.path().join("app-feature"), "feature");
        let other = linked(&main, &disk.path().join("app-other"), "other");
        store::add(root.path(), &main)?;
        let common = main.join(".git");
        spaces(root.path(), &[], &moved(&common, 0));
        let id = store::load(root.path()).spaces[0]
            .worktree(&feature)
            .map(|w| w.id.clone());
        std::fs::remove_file(common.join("worktrees/app-other/gitdir"))?;
        let path = feature.to_str().expect("a utf-8 path");
        git(&main, &["worktree", "remove", path]);
        spaces(root.path(), &[], &moved(&common, 1));
        let saved = store::load(root.path());
        assert_eq!(
            saved.owner(&feature, false),
            Some(0),
            "a partial listing retires nothing"
        );
        git(&main, &["worktree", "prune"]);
        spaces(root.path(), &[], &moved(&common, 2));
        let saved = store::load(root.path());
        assert_eq!(saved.owner(&feature, false), None);
        assert_eq!(saved.owner(&other, false), None);
        let kept = saved.spaces[0].worktree(&feature).map(|w| w.id.clone());
        assert_eq!(kept, id, "a gone worktree keeps its id");
        let back = linked(&main, &feature, "again");
        spaces(root.path(), &[], &moved(&common, 3));
        let saved = store::load(root.path());
        assert_eq!(saved.owner(&back, false), Some(0));
        assert_eq!(saved.spaces[0].worktree(&back).map(|w| w.id.clone()), id);
        Ok(())
    }

    #[test]
    fn the_listing_rereads_only_when_its_repositorys_watch_moves() {
        let disk = tempfile::tempdir().expect("a temp dir");
        let main = project(&disk.path().join("app"));
        let common = main.join(".git");
        let read = |signals: &Signals| {
            worktrees::listing(&main, signals, None);
            worktrees::reads(&common)
        };
        assert_eq!(read(&Signals::new()), 1);
        assert_eq!(read(&Signals::new()), 1);
        let watched = Signals::from([(common.clone(), (5, 0))]);
        assert_eq!(read(&watched), 2);
        assert_eq!(read(&watched), 2);
        assert_eq!(
            read(&Signals::new()),
            2,
            "a caller with no watch uses the cache"
        );
        let other = Signals::from([(disk.path().to_owned(), (9, 9))]);
        assert_eq!(
            read(&other),
            2,
            "another repository's watch changes nothing"
        );
        assert_eq!(read(&Signals::from([(common.clone(), (5, 1))])), 3);
        assert_eq!(
            read(&Signals::from([(common.clone(), (6, 1))])),
            4,
            "a new watch rereads"
        );
    }

    #[test]
    fn a_start_folders_discovery_is_cached() {
        let disk = tempfile::tempdir().expect("a temp dir");
        let plain = folder(&disk.path().join("plain"));
        let first = worktrees::start(&plain);
        assert_eq!(first.identity, None);
        git(&plain, &["init", "-q"]);
        assert_eq!(worktrees::start(&plain), first);
    }

    #[test]
    fn ids_hold_while_the_saved_file_cannot_be_written() -> anyhow::Result<()> {
        let blocked = tempfile::NamedTempFile::new()?;
        let disk = tempfile::tempdir()?;
        let main = project(&disk.path().join("app"));
        let list = typed(&json!([running("a", &main)]));
        let ids = |found: Vec<Space>| -> Vec<String> {
            found
                .iter()
                .flat_map(|space| space.worktrees.iter().map(|w| w.id.clone()))
                .collect()
        };
        let first = ids(spaces(blocked.path(), &list, &none()));
        assert_eq!(first.len(), 1);
        assert_eq!(ids(spaces(blocked.path(), &list, &none())), first);
        Ok(())
    }
}
