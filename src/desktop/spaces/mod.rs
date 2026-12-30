//! Spaces are folders saved in `<root>/spaces.json`, in sidebar order. A space
//! stays listed with nothing running in it, and new tabs open in its folder.
//! The coordinator ignores this file.
//!
//! The file is `{"spaces": [{"path", "name"?}], "removed": [{"path", "at"}]}`.
//! Fields this build does not know are kept on save, so a newer build's
//! per-space settings survive an older one; the first format, a bare list of
//! paths, still loads.
mod add;
pub(crate) mod clone;
pub(crate) mod drag;
pub(crate) mod edit;
mod menu;
pub(crate) mod project;

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};

const FILE: &str = "spaces.json";
/// Removal records kept; older ones only matter for sessions long gone.
const REMOVED_KEPT: usize = 64;

/// Serializes read-modify-write: the refresh thread and the dialogs both
/// update the list.
static LOCK: Mutex<()> = Mutex::new(());

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Saved {
    pub path: PathBuf,
    /// A custom name; the folder's name otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// An icon's name (see `theme::SPACE_ICONS`); the name's initial otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub worktrees: Vec<SavedWorktree>,
    #[serde(flatten)]
    rest: Map<String, Value>,
}

impl Saved {
    fn new(path: PathBuf) -> Self {
        Self {
            path,
            name: None,
            icon: None,
            worktrees: Vec::new(),
            rest: Map::new(),
        }
    }

    pub fn worktree(&self, path: &Path) -> Option<&SavedWorktree> {
        self.worktrees.iter().find(|worktree| worktree.path == path)
    }

    pub fn remember(
        &mut self,
        paths: &[PathBuf],
        show_new: bool,
        mut id: impl FnMut(&Path) -> String,
    ) {
        let first = self.worktrees.is_empty();
        for (at, path) in paths.iter().enumerate() {
            match self
                .worktrees
                .iter_mut()
                .find(|worktree| &worktree.path == path)
            {
                Some(worktree) => {
                    // Back in a folder used before: someone else may have made it.
                    if std::mem::take(&mut worktree.gone) {
                        worktree.maker = None;
                    }
                }
                None => {
                    let home = at == 0 || self.path.starts_with(path);
                    let (new, hidden) = arrival(first, home, show_new);
                    let mut worktree = SavedWorktree::new(path.clone(), id(path));
                    worktree.new = new;
                    worktree.hidden = hidden;
                    self.worktrees.push(worktree);
                }
            }
        }
    }

    pub fn opened(&mut self, path: &Path) -> bool {
        match self
            .worktrees
            .iter_mut()
            .find(|worktree| worktree.path == path)
        {
            Some(worktree) if worktree.new => {
                worktree.new = false;
                true
            }
            _ => false,
        }
    }

    pub fn hide(&mut self, path: &Path) -> bool {
        if self.path.starts_with(path) {
            return false;
        }
        match self
            .worktrees
            .iter_mut()
            .find(|worktree| worktree.path == path)
        {
            Some(worktree) if !worktree.hidden => {
                worktree.hidden = true;
                worktree.new = false;
                true
            }
            _ => false,
        }
    }

    pub fn show_hidden(&mut self) -> usize {
        let mut shown = 0;
        for worktree in self.worktrees.iter_mut().filter(|worktree| worktree.hidden) {
            worktree.hidden = false;
            shown += 1;
        }
        shown
    }

    pub fn created(&mut self, path: PathBuf, id: String) {
        if self.worktree(&path).is_none() {
            self.worktrees.push(SavedWorktree::new(path.clone(), id));
        }
        for worktree in self.worktrees.iter_mut().filter(|w| w.path == path) {
            worktree.created_here = true;
            worktree.hidden = false;
            worktree.new = false;
            worktree.gone = false;
        }
    }

    pub fn made_by(&mut self, path: &Path, maker: Maker) {
        for worktree in self.worktrees.iter_mut().filter(|w| w.path == path) {
            worktree.maker = Some(maker.clone());
        }
    }

    pub fn removed(&mut self, path: &Path) {
        if !self.path.starts_with(path) {
            self.worktrees.retain(|worktree| worktree.path != path);
        }
    }

    pub fn retire(&mut self, listed: &[PathBuf], present: impl Fn(&Path) -> bool) {
        for worktree in &mut self.worktrees {
            if !listed.contains(&worktree.path) && worktree.path != self.path {
                worktree.gone = !present(&worktree.path);
            }
        }
    }
}

/// The agent that made a worktree. A session's conversation outlives it, and
/// a session outlives its conversations, so either one names the agent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Maker {
    pub session: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct SavedWorktree {
    pub id: String,
    pub path: PathBuf,
    #[serde(default)]
    pub hidden: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default)]
    pub created_here: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub gone: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub new: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maker: Option<Maker>,
    #[serde(flatten)]
    rest: Map<String, Value>,
}

pub(super) fn arrival(first: bool, home: bool, show_new: bool) -> (bool, bool) {
    match (first || home, show_new) {
        (true, _) => (false, false),
        (false, true) => (true, false),
        (false, false) => (false, true),
    }
}

impl SavedWorktree {
    pub fn new(path: PathBuf, id: String) -> Self {
        Self {
            id,
            path,
            hidden: false,
            name: None,
            created_here: false,
            gone: false,
            new: false,
            maker: None,
            rest: Map::new(),
        }
    }
}

/// A space the user removed. Sessions created before `at` (unix seconds) do
/// not bring it back, even if they could not be ended.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Removed {
    pub path: PathBuf,
    pub at: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Spaces {
    #[serde(default)]
    pub spaces: Vec<Saved>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub removed: Vec<Removed>,
    #[serde(flatten)]
    rest: Map<String, Value>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Stored {
    Current(Spaces),
    Paths(Vec<PathBuf>),
}

impl Spaces {
    pub fn paths(&self) -> Vec<PathBuf> {
        self.spaces.iter().map(|space| space.path.clone()).collect()
    }

    pub fn get(&self, path: &Path) -> Option<&Saved> {
        self.spaces.iter().find(|space| space.path == path)
    }

    /// Append `path` unless it is already a space; returns whether it was new.
    pub fn insert(&mut self, path: PathBuf) -> bool {
        if self.get(&path).is_some() {
            return false;
        }
        self.removed.retain(|removed| removed.path != path);
        self.spaces.push(Saved::new(path));
        true
    }

    /// Whether a session created at `created` in `path` belongs to a space the
    /// user removed after it started.
    pub fn dismissed(&self, path: &Path, created: SystemTime) -> bool {
        let created = unix(created);
        self.removed
            .iter()
            .any(|removed| path.starts_with(&removed.path) && created <= removed.at)
    }
}

pub(super) fn load(root: &Path) -> Spaces {
    let stored = fs::read(root.join(FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok());
    match stored {
        Some(Stored::Current(spaces)) => spaces,
        Some(Stored::Paths(paths)) => Spaces {
            spaces: paths.into_iter().map(Saved::new).collect(),
            ..Spaces::default()
        },
        None => Spaces::default(),
    }
}

fn save(root: &Path, spaces: &Spaces) -> Result<()> {
    super::replace_file(
        &root.join(FILE),
        &serde_json::to_vec_pretty(spaces)?,
        "spaces",
    )
}

/// Apply `change` to the saved spaces and store them if they changed.
pub(super) fn update(root: &Path, change: impl FnOnce(&mut Spaces)) -> Result<Spaces> {
    let _guard = LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let before = load(root);
    let mut spaces = before.clone();
    change(&mut spaces);
    if spaces != before {
        save(root, &spaces)?;
    }
    Ok(spaces)
}

/// Save `folder` as a space, at the end unless it is already one; returns
/// its canonical path.
pub(super) fn add(root: &Path, folder: &Path) -> Result<PathBuf> {
    let folder = folder
        .canonicalize()
        .with_context(|| format!("open {}", folder.display()))?;
    ensure!(folder.is_dir(), "{} is not a folder", folder.display());
    update(root, |spaces| {
        spaces.insert(folder.clone());
    })?;
    Ok(folder)
}

pub(super) fn change_space(
    root: &Path,
    space: &Path,
    change: impl FnOnce(&mut Saved),
) -> Result<()> {
    update(root, |spaces| {
        if let Some(saved) = spaces.spaces.iter_mut().find(|saved| saved.path == space) {
            change(saved);
        }
    })?;
    Ok(())
}

/// Set a space's custom name and icon; `None` restores the defaults.
pub(super) fn edit(
    root: &Path,
    path: &Path,
    name: Option<String>,
    icon: Option<String>,
) -> Result<()> {
    update(root, |spaces| {
        if let Some(space) = spaces.spaces.iter_mut().find(|space| space.path == path) {
            space.name = name;
            space.icon = icon;
        }
    })?;
    Ok(())
}

/// Move a space so it sits before `before`, or last with `None`.
pub(super) fn reorder(root: &Path, path: &Path, before: Option<&Path>) -> Result<()> {
    update(root, |spaces| spaces.reorder(path, before))?;
    Ok(())
}

impl Spaces {
    pub fn reorder(&mut self, path: &Path, before: Option<&Path>) {
        move_before(&mut self.spaces, |space| &space.path, path, before);
    }

    pub fn owner(&self, path: &Path, settled: bool) -> Option<usize> {
        limora_core::claims::owner(
            &self.spaces,
            path,
            settled,
            |space| &space.path,
            |space| {
                space
                    .worktrees
                    .iter()
                    .map(|worktree| (worktree.path.as_path(), worktree.gone))
                    .collect()
            },
        )
    }
}

/// Move the item keyed `path` so it sits before the one keyed `before`, or
/// last with `None`. Shared by the saved list and the shown one.
pub(super) fn move_before<T>(
    items: &mut Vec<T>,
    key: impl Fn(&T) -> &Path,
    path: &Path,
    before: Option<&Path>,
) {
    if before == Some(path) {
        return;
    }
    let Some(from) = items.iter().position(|item| key(item) == path) else {
        return;
    };
    let moved = items.remove(from);
    let to = before
        .and_then(|before| items.iter().position(|item| key(item) == before))
        .unwrap_or(items.len());
    items.insert(to, moved);
}

/// Forget a space. Its folder is untouched.
pub(super) fn remove(root: &Path, path: &Path) -> Result<()> {
    update(root, |spaces| {
        spaces.spaces.retain(|space| space.path != path);
        spaces.removed.retain(|removed| removed.path != path);
        spaces.removed.push(Removed {
            path: path.to_path_buf(),
            at: unix(SystemTime::now()),
        });
        let excess = spaces.removed.len().saturating_sub(REMOVED_KEPT);
        spaces.removed.drain(..excess);
    })?;
    Ok(())
}

fn unix(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn adds_once_in_order_and_survives_reload() -> Result<()> {
        let root = tempfile::tempdir()?;
        let (a, b) = (root.path().join("a"), root.path().join("b"));
        fs::create_dir(&a)?;
        fs::create_dir(&b)?;
        add(root.path(), &b)?;
        add(root.path(), &a)?;
        add(root.path(), &b)?;
        assert_eq!(
            load(root.path()).paths(),
            [b.canonicalize()?, a.canonicalize()?]
        );
        assert!(add(root.path(), &root.path().join("missing")).is_err());
        Ok(())
    }

    #[test]
    fn renames_and_removes_keep_the_rest() -> Result<()> {
        let root = tempfile::tempdir()?;
        let (a, b) = (root.path().join("a"), root.path().join("b"));
        fs::create_dir(&a)?;
        fs::create_dir(&b)?;
        let (a, b) = (add(root.path(), &a)?, add(root.path(), &b)?);
        edit(root.path(), &a, Some("api".into()), None)?;
        assert_eq!(
            load(root.path()).get(&a).and_then(|s| s.name.clone()),
            Some("api".into())
        );
        edit(root.path(), &a, None, None)?;
        assert_eq!(load(root.path()).get(&a).and_then(|s| s.name.clone()), None);
        remove(root.path(), &a)?;
        let spaces = load(root.path());
        assert_eq!(spaces.paths(), [b]);
        // Sessions from before the removal stay out; later ones may return.
        let before = SystemTime::now() - Duration::from_secs(60);
        let after = SystemTime::now() + Duration::from_secs(60);
        assert!(spaces.dismissed(&a.join("src"), before));
        assert!(!spaces.dismissed(&a, after));
        // Adding it again clears the removal.
        add(root.path(), &a)?;
        assert!(!load(root.path()).dismissed(&a, before));
        Ok(())
    }

    #[test]
    fn reorder_moves_before_a_space_or_to_the_end() {
        let paths = |spaces: &Spaces| spaces.paths();
        let p = |name: &str| PathBuf::from(format!("/{name}"));
        let mut spaces = Spaces::default();
        for name in ["a", "b", "c"] {
            spaces.insert(p(name));
        }
        spaces.reorder(&p("c"), Some(&p("a")));
        assert_eq!(paths(&spaces), [p("c"), p("a"), p("b")]);
        spaces.reorder(&p("c"), None);
        assert_eq!(paths(&spaces), [p("a"), p("b"), p("c")]);
        // Moving a space before itself changes nothing.
        spaces.reorder(&p("b"), Some(&p("b")));
        assert_eq!(paths(&spaces), [p("a"), p("b"), p("c")]);
        spaces.reorder(&p("a"), Some(&p("c")));
        assert_eq!(paths(&spaces), [p("b"), p("a"), p("c")]);
    }

    #[test]
    fn the_first_format_still_loads() -> Result<()> {
        let root = tempfile::tempdir()?;
        fs::write(root.path().join(FILE), r#"["/p", "/q"]"#)?;
        assert_eq!(
            load(root.path()).paths(),
            [PathBuf::from("/p"), PathBuf::from("/q")]
        );
        // Fields from a newer build load and survive a save.
        fs::write(
            root.path().join(FILE),
            r#"{"spaces": [{"path": "/p", "name": "P", "color": "red"}], "layout": {}}"#,
        )?;
        let spaces = load(root.path());
        assert_eq!(
            spaces.get(Path::new("/p")).and_then(|s| s.name.as_deref()),
            Some("P")
        );
        edit(root.path(), Path::new("/p"), Some("Q".into()), None)?;
        let saved: Value = serde_json::from_slice(&fs::read(root.path().join(FILE))?)?;
        assert_eq!(saved["spaces"][0]["color"], "red");
        assert_eq!(saved["spaces"][0]["name"], "Q");
        assert!(saved["layout"].is_object());
        Ok(())
    }

    #[test]
    fn the_deepest_space_owns_a_path() {
        let mut spaces = Spaces::default();
        spaces.insert(PathBuf::from("/p"));
        spaces.insert(PathBuf::from("/p/inner"));
        let owner = |path: &str| spaces.owner(Path::new(path), false);
        assert_eq!(owner("/p/inner/src"), Some(1));
        assert_eq!(owner("/p/other"), Some(0));
        assert_eq!(owner("/elsewhere"), None);
        assert_eq!(owner("/pp"), None);
    }

    #[test]
    fn only_worktrees_found_after_the_first_listing_are_new() {
        assert_eq!(arrival(true, false, true), (false, false), "first listing");
        assert_eq!(arrival(false, true, true), (false, false), "main worktree");
        assert_eq!(arrival(false, false, true), (true, false), "detected later");
        assert_eq!(arrival(false, false, false), (false, true), "setting off");
        let id = |path: &Path| path.display().to_string();
        let mut space = Saved::new(PathBuf::from("/p"));
        space.remember(&[PathBuf::from("/p"), PathBuf::from("/p-old")], true, id);
        assert!(space.worktrees.iter().all(|w| !w.new && !w.hidden));
        space.remember(&[PathBuf::from("/p"), PathBuf::from("/p-fix")], true, id);
        assert!(space.worktree(Path::new("/p-fix")).is_some_and(|w| w.new));
        space.remember(&[PathBuf::from("/p"), PathBuf::from("/p-quiet")], false, id);
        let quiet = space.worktree(Path::new("/p-quiet"));
        assert!(quiet.is_some_and(|w| w.hidden && !w.new));
        assert!(space.opened(Path::new("/p-fix")));
        assert!(
            !space.opened(Path::new("/p-fix")),
            "opening twice changes nothing"
        );
        assert!(space.worktree(Path::new("/p-fix")).is_some_and(|w| !w.new));
        let mut sub = Saved::new(PathBuf::from("/r/sub"));
        sub.remember(&[PathBuf::from("/r")], true, id);
        sub.worktrees.clear();
        sub.remember(&[PathBuf::from("/x"), PathBuf::from("/r")], true, id);
        sub.remember(&[PathBuf::from("/x"), PathBuf::from("/r")], true, id);
        assert!(sub.worktrees.iter().all(|w| !w.new));
    }

    #[test]
    fn hiding_skips_the_main_worktree_and_showing_unhides_all() {
        let id = |path: &Path| path.display().to_string();
        let mut space = Saved::new(PathBuf::from("/p/src"));
        let found = [
            PathBuf::from("/p"),
            PathBuf::from("/p-a"),
            PathBuf::from("/p-b"),
        ];
        space.remember(&found[..1], true, id);
        space.remember(&found, true, id);
        assert!(!space.hide(Path::new("/p")), "the main worktree stays");
        assert!(!space.hide(Path::new("/elsewhere")));
        assert!(space.hide(Path::new("/p-a")));
        assert!(space.hide(Path::new("/p-b")));
        assert!(!space.hide(Path::new("/p-b")), "already hidden");
        assert!(space.worktrees.iter().all(|w| !w.new));
        assert_eq!(space.show_hidden(), 2);
        assert_eq!(space.show_hidden(), 0);
        assert!(space.worktrees.iter().all(|w| !w.hidden));
    }

    #[test]
    fn a_worktree_made_here_is_shown_at_once_and_forgotten_when_removed() {
        let id = |path: &Path| path.display().to_string();
        let mut space = Saved::new(PathBuf::from("/p"));
        space.remember(&[PathBuf::from("/p")], false, id);
        space.remember(&[PathBuf::from("/p"), PathBuf::from("/w/old")], false, id);
        assert!(
            space
                .worktree(Path::new("/w/old"))
                .is_some_and(|w| w.hidden)
        );
        space.created(PathBuf::from("/w/new"), "n".into());
        space.created(PathBuf::from("/w/old"), "ignored".into());
        for path in ["/w/new", "/w/old"] {
            let made = space.worktree(Path::new(path)).expect("saved");
            assert!(made.created_here && !made.hidden && !made.new, "{path}");
        }
        assert_eq!(
            space.worktree(Path::new("/w/new")).map(|w| w.id.as_str()),
            Some("n")
        );
        assert_eq!(
            space.worktree(Path::new("/w/old")).map(|w| w.id.as_str()),
            Some("/w/old")
        );
        space.removed(Path::new("/w/new"));
        space.removed(Path::new("/p"));
        let left: Vec<_> = space.worktrees.iter().map(|w| w.path.clone()).collect();
        assert_eq!(left, [PathBuf::from("/p"), PathBuf::from("/w/old")]);
    }

    #[test]
    fn worktrees_claim_for_their_space_and_keep_their_ids() -> Result<()> {
        let root = tempfile::tempdir()?;
        fs::write(
            root.path().join(FILE),
            r#"{"spaces": [{"path": "/r/sub"}, {"path": "/p", "worktrees": [
                {"id": "w1", "path": "/p", "hidden": false, "created_here": false},
                {"id": "w2", "path": "/elsewhere/p-fix", "hidden": true, "name": "Fix",
                 "created_here": true, "color": "red"}]}]}"#,
        )?;
        let fresh = || uuid::Uuid::new_v4().to_string();
        let spaces = update(root.path(), |spaces| {
            spaces.spaces[0].remember(&[PathBuf::from("/r")], true, |_| fresh());
            let listed = [PathBuf::from("/p"), PathBuf::from("/elsewhere/p-new")];
            spaces.spaces[1].remember(&listed, true, |_| fresh());
        })?;
        let owner = |path: &str| spaces.owner(Path::new(path), false);
        assert_eq!(owner("/elsewhere/p-fix/src"), Some(1));
        assert_eq!(owner("/elsewhere/p-new"), Some(1));
        assert_eq!(owner("/r/other"), None);
        let mut retired = spaces.clone();
        let listed = [PathBuf::from("/p")];
        retired.spaces[1].retire(&listed, |path| path == Path::new("/elsewhere/p-fix"));
        assert_eq!(retired.owner(Path::new("/elsewhere/p-new"), false), None);
        assert_eq!(retired.owner(Path::new("/elsewhere/p-fix"), false), Some(1));
        assert_eq!(
            retired.spaces[1].worktrees[2].id,
            spaces.spaces[1].worktrees[2].id
        );
        retired.spaces[1].remember(&[PathBuf::from("/elsewhere/p-new")], true, |_| fresh());
        assert_eq!(retired.owner(Path::new("/elsewhere/p-new"), false), Some(1));
        assert_eq!(
            retired.spaces[1].worktrees[2].id,
            spaces.spaces[1].worktrees[2].id
        );
        let saved: Value = serde_json::from_slice(&fs::read(root.path().join(FILE))?)?;
        let kept = &saved["spaces"][1]["worktrees"];
        assert_eq!(kept[0]["id"], "w1");
        assert_eq!(kept[1]["id"], "w2");
        assert_eq!(kept[1]["hidden"], true);
        assert_eq!(kept[1]["name"], "Fix");
        assert_eq!(kept[1]["created_here"], true);
        assert_eq!(kept[1]["color"], "red");
        assert_eq!(kept[2]["path"], "/elsewhere/p-new");
        let fresh = kept[2]["id"].as_str().unwrap_or_default();
        assert!(uuid::Uuid::parse_str(fresh).is_ok());
        assert_eq!(saved["spaces"][0]["worktrees"][0]["path"], "/r");
        let again = load(root.path());
        assert_eq!(again.spaces[1].worktrees[2].id, fresh);
        Ok(())
    }
}
