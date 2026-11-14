//! Transactional, versioned per-session storage.

mod archive;
mod journal;

use std::path::Path;

pub use journal::{Compaction, JournalEvent, Store, Updates};

pub(crate) fn parent_directory(path: &Path) -> &Path {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}
