//! Transactional, versioned per-session storage.

mod archive;
mod history;
mod journal;

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::Path;

use anyhow::{Context, Result};
use serde::Serialize;

pub(crate) use history::{Earlier, FRAME_BYTES};
pub use history::{Past, past};
pub use journal::{Compaction, JournalEvent, Store, Updates};

/// Wait until the names in `folder` are on disk. Syncing a new or renamed
/// file does not cover its name.
pub fn sync_folder(folder: &Path) -> io::Result<()> {
    if cfg!(unix) {
        File::open(folder)?.sync_all()?;
    }
    Ok(())
}

/// Replace `folder/name` with `value`, private to the user: a reader, or a
/// machine that loses power, sees the old file or the new one.
pub(crate) fn save_json(folder: &Path, name: &str, value: &impl Serialize) -> Result<()> {
    let path = folder.join(name);
    let temporary = folder.join(format!(".{name}.{}", std::process::id()));
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let write = || -> Result<()> {
        let mut file = options.open(&temporary)?;
        file.write_all(&serde_json::to_vec_pretty(value)?)?;
        file.write_all(b"\n")?;
        file.sync_all()?;
        fs::rename(&temporary, &path)?;
        sync_folder(folder)?;
        Ok(())
    };
    write().with_context(|| format!("save {}", path.display()))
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
