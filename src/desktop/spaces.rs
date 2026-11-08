//! Spaces are folders saved in `<root>/spaces.json`, in sidebar order. A space
//! stays listed with nothing running in it, and new tabs open in its folder.
//! The coordinator ignores this file.
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
};

const FILE: &str = "spaces.json";

/// Serializes read-modify-write: the refresh thread and the add dialog both
/// update the list.
static LOCK: Mutex<()> = Mutex::new(());

pub(super) fn load(root: &Path) -> Vec<PathBuf> {
    fs::read(root.join(FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn save(root: &Path, spaces: &[PathBuf]) -> Result<()> {
    let temporary = root.join(format!("{FILE}.tmp"));
    fs::write(&temporary, serde_json::to_vec_pretty(spaces)?).context("write spaces")?;
    fs::rename(&temporary, root.join(FILE)).context("replace spaces")
}

/// Apply `change` to the saved list and store it if it changed.
pub(super) fn update(root: &Path, change: impl FnOnce(&mut Vec<PathBuf>)) -> Result<Vec<PathBuf>> {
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
        if !spaces.contains(&folder) {
            spaces.push(folder.clone());
        }
    })?;
    Ok(folder)
}

/// The saved space that holds `path`: the deepest one containing it.
pub(super) fn owner<'a>(spaces: &'a [PathBuf], path: &Path) -> Option<&'a PathBuf> {
    spaces
        .iter()
        .filter(|space| path.starts_with(space))
        .max_by_key(|space| space.components().count())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adds_once_in_order_and_survives_reload() -> Result<()> {
        let root = tempfile::tempdir()?;
        let (a, b) = (root.path().join("a"), root.path().join("b"));
        fs::create_dir(&a)?;
        fs::create_dir(&b)?;
        add(root.path(), &b)?;
        add(root.path(), &a)?;
        add(root.path(), &b)?;
        assert_eq!(load(root.path()), [b.canonicalize()?, a.canonicalize()?]);
        assert!(add(root.path(), &root.path().join("missing")).is_err());
        Ok(())
    }

    #[test]
    fn the_deepest_space_owns_a_path() {
        let spaces = [PathBuf::from("/p"), PathBuf::from("/p/inner")];
        assert_eq!(owner(&spaces, Path::new("/p/inner/src")), Some(&spaces[1]));
        assert_eq!(owner(&spaces, Path::new("/p/other")), Some(&spaces[0]));
        assert_eq!(owner(&spaces, Path::new("/elsewhere")), None);
        // A sibling that only shares a prefix is not inside.
        assert_eq!(owner(&spaces, Path::new("/pp")), None);
    }
}
