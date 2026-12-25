//! Transactional, versioned per-session storage.

mod archive;
mod journal;

use std::fs::{self, File};
use std::io;
use std::path::Path;

pub use journal::{Compaction, JournalEvent, Store, Updates};

/// Wait until the names in `folder` are on disk. Syncing a new or renamed
/// file does not cover its name.
pub fn sync_folder(folder: &Path) -> io::Result<()> {
    if cfg!(unix) {
        File::open(folder)?.sync_all()?;
    }
    Ok(())
}

/// Create `folder` and its missing parents, each on disk before this returns.
pub fn create_folders(folder: &Path) -> io::Result<()> {
    if folder.is_dir() {
        return Ok(());
    }
    let parent = parent_directory(folder);
    create_folders(parent)?;
    match fs::create_dir(folder) {
        Err(_) if folder.is_dir() => {}
        made => made?,
    }
    sync_folder(parent)
}

/// Create the core's data folder, private to the user, if it is missing.
#[cfg(unix)]
pub fn create_root(root: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    if root.exists() {
        return Ok(());
    }
    let parent = parent_directory(root);
    create_folders(parent)?;
    fs::DirBuilder::new().mode(0o700).create(root)?;
    sync_folder(parent)
}

pub(crate) fn parent_directory(path: &Path) -> &Path {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}
