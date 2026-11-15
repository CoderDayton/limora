use super::{
    sessions::{Session, State, session},
    toplevel,
};
use crate::desktop::spaces as store;
use limora_core::api::Recording;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug)]
pub struct Space {
    pub name: String,
    /// The saved icon's name, when the user picked one.
    pub icon: Option<String>,
    pub path: PathBuf,
    pub sessions: Vec<Session>,
}

/// The saved spaces in order, each with the sessions started inside it. A
/// running session started outside every space saves its git project (or
/// folder) as a new space, so nothing running is hidden; old ended
/// recordings never add spaces.
pub(super) fn spaces(root: &Path, list: &[Recording]) -> Vec<Space> {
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
    let paths = saved.paths();
    let mut tops: HashMap<&Path, PathBuf> = HashMap::new();
    for (start, session) in &started {
        if session.state != State::Ended
            && start.is_absolute()
            && store::owner(&paths, start).is_none()
            && !saved.dismissed(start, session.created)
        {
            tops.entry(start)
                .or_insert_with(|| toplevel(start).unwrap_or_else(|| start.clone()));
        }
    }
    let saved = if tops.is_empty() {
        saved
    } else {
        // Deepest first, so a nested project is not swallowed by an outer
        // folder adopted earlier; sorted, so the saved order is stable.
        let mut adopted: Vec<&PathBuf> = tops.values().collect();
        adopted.sort_by(|a, b| (b.components().count(), a).cmp(&(a.components().count(), b)));
        let adopt = |spaces: &mut store::Spaces| {
            for &top in &adopted {
                if store::owner(&spaces.paths(), top).is_none() {
                    spaces.insert(top.clone());
                }
            }
        };
        // Unsaved, the new spaces still show for this refresh.
        store::update(root, adopt).unwrap_or_else(|_| {
            let mut spaces = saved;
            adopt(&mut spaces);
            spaces
        })
    };
    let paths = saved.paths();
    let mut spaces: Vec<Space> = saved
        .spaces
        .iter()
        .map(|space| Space {
            name: space
                .name
                .clone()
                .unwrap_or_else(|| folder_name(&space.path)),
            icon: space.icon.clone(),
            path: space.path.clone(),
            sessions: Vec::new(),
        })
        .collect();
    for (start, session) in started {
        if let Some(owner) = store::owner(&paths, &start)
            && let Some(space) = spaces.iter_mut().find(|space| &space.path == owner)
        {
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
        let found = spaces(root.path(), &list);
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
        let found = spaces(root.path(), &list);
        assert!(found.iter().all(|space| space.path != other));
        // A custom name replaces the folder's.
        store::edit(root.path(), &project, Some("api".into()), None)?;
        let found = spaces(root.path(), &list);
        assert_eq!(found[1].name, "api");
        Ok(())
    }
}
