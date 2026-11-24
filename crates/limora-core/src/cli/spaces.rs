//! The spaces the window saved in `ROOT/spaces.json`, read-only here.
use std::path::{Path, PathBuf};

#[derive(Debug, PartialEq, Eq)]
pub struct Space {
    pub name: String,
    pub path: PathBuf,
    pub worktrees: Vec<(PathBuf, bool)>,
}

/// The saved spaces in sidebar order; none when the file is missing or unreadable.
pub fn load(root: &Path) -> Vec<Space> {
    let Ok(text) = std::fs::read(root.join("spaces.json")) else {
        return Vec::new();
    };
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(&text) else {
        return Vec::new();
    };
    // The first format was a bare list of paths.
    let items = value
        .get("spaces")
        .unwrap_or(&value)
        .as_array()
        .cloned()
        .unwrap_or_default();
    items
        .iter()
        .filter_map(|item| {
            let path = PathBuf::from(item.get("path").unwrap_or(item).as_str()?);
            let name = item
                .get("name")
                .and_then(|name| name.as_str())
                .map(str::to_owned)
                .or_else(|| Some(path.file_name()?.to_string_lossy().into_owned()))
                .unwrap_or_else(|| path.display().to_string());
            let worktrees = item
                .get("worktrees")
                .and_then(|worktrees| worktrees.as_array())
                .into_iter()
                .flatten()
                .filter_map(|worktree| {
                    let gone = worktree.get("gone").and_then(|gone| gone.as_bool());
                    let at = PathBuf::from(worktree.get("path")?.as_str()?);
                    Some((at, gone.unwrap_or(false)))
                })
                .collect();
            Some(Space {
                name,
                path,
                worktrees,
            })
        })
        .collect()
}

/// The space a folder belongs to: the deepest one holding it.
pub fn owner<'a>(spaces: &'a [Space], path: &Path, settled: bool) -> Option<&'a Space> {
    let at = crate::claims::owner(
        spaces,
        path,
        settled,
        |space| &space.path,
        |space| {
            space
                .worktrees
                .iter()
                .map(|(worktree, gone)| (worktree.as_path(), *gone))
                .collect()
        },
    )?;
    spaces.get(at)
}
