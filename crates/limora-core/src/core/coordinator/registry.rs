//! The coordinator's index of recordings under its root.
//!
//! Listing the root and opening every `session.db` to learn its identity used
//! to happen on each request. The index keeps the directory list for a short
//! time and each recording's identity until its database file is replaced, so
//! a lookup costs a map read instead of an open per recording.

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{Result, ensure};

use crate::limits::limits;
use crate::storage::Store;

/// How long a directory listing is reused before the root is read again.
const FRESH: Duration = Duration::from_millis(500);

#[derive(Clone)]
struct Known {
    /// The database file's inode when its identity was read.
    inode: u64,
    id: Option<String>,
}

#[derive(Default)]
struct Inner {
    dirs: BTreeMap<PathBuf, Known>,
    scanned: Option<Instant>,
}

pub(super) struct Registry {
    root: PathBuf,
    inner: Mutex<Inner>,
}

impl Registry {
    pub(super) fn new(root: PathBuf) -> Self {
        Self {
            root,
            inner: Mutex::new(Inner::default()),
        }
    }

    pub(super) fn root(&self) -> &Path {
        &self.root
    }

    /// Recording directories in name order, rescanning the root when the last
    /// scan is older than [`FRESH`] or `force` is set.
    pub(super) fn list(&self, force: bool) -> Result<Vec<PathBuf>> {
        let mut inner = self.inner.lock().unwrap();
        if force || inner.scanned.is_none_or(|at| at.elapsed() >= FRESH) {
            self.scan(&mut inner)?;
        }
        Ok(inner.dirs.keys().cloned().collect())
    }

    fn scan(&self, inner: &mut Inner) -> Result<()> {
        let mut dirs = BTreeMap::new();
        for entry in fs::read_dir(&self.root)? {
            let entry = entry?;
            if !entry.file_type()?.is_dir() {
                continue;
            }
            let path = entry.path();
            let Ok(meta) = fs::metadata(path.join("session.db")) else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            let id = inner
                .dirs
                .get(&path)
                .filter(|known| known.inode == meta.ino())
                .and_then(|known| known.id.clone());
            dirs.insert(
                path,
                Known {
                    inode: meta.ino(),
                    id,
                },
            );
            ensure!(
                dirs.len() <= limits().max_recordings,
                "coordinator supports at most {} recordings per root (raise max_recordings in core.json)",
                limits().max_recordings
            );
        }
        inner.dirs = dirs;
        inner.scanned = Some(Instant::now());
        Ok(())
    }

    /// The directory and identity of the recording named or identified by
    /// `session`. A recording created moments ago is found by rescanning once.
    pub(super) fn resolve(&self, session: &str) -> Result<(PathBuf, String)> {
        match self.find(session, false)? {
            Some(found) => Ok(found),
            None => self.find(session, true)?.ok_or_else(|| {
                anyhow::anyhow!("session was not found under this coordinator root")
            }),
        }
    }

    fn find(&self, session: &str, force: bool) -> Result<Option<(PathBuf, String)>> {
        let mut found: Option<(PathBuf, String)> = None;
        let mut unknown = Vec::new();
        {
            // One lock over the cached identities; only matches are cloned.
            let mut inner = self.inner.lock().unwrap();
            if force || inner.scanned.is_none_or(|at| at.elapsed() >= FRESH) {
                self.scan(&mut inner)?;
            }
            for (path, known) in &inner.dirs {
                let by_name = path.file_name().is_some_and(|name| name == session);
                match &known.id {
                    Some(id) if by_name || id == session => {
                        ensure!(
                            found.is_none(),
                            "ambiguous session identity; use its directory name"
                        );
                        found = Some((path.clone(), id.clone()));
                    }
                    Some(_) => {}
                    None => unknown.push((path.clone(), known.inode, by_name)),
                }
            }
        }
        for (path, inode, by_name) in unknown {
            let id = match Store::open(&path.join("session.db"), false) {
                Ok(store) => store.id,
                Err(error) if by_name => return Err(error.context("open requested recording")),
                Err(_) => continue,
            };
            if let Some(known) = self.inner.lock().unwrap().dirs.get_mut(&path)
                && known.inode == inode
            {
                known.id = Some(id.clone());
            }
            if by_name || id == session {
                ensure!(
                    found.is_none(),
                    "ambiguous session identity; use its directory name"
                );
                found = Some((path, id));
            }
        }
        Ok(found)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_recording_is_found_without_waiting_for_the_listing_to_expire() {
        let root = tempfile::tempdir().unwrap();
        let registry = Registry::new(root.path().to_owned());
        assert!(registry.list(false).unwrap().is_empty());
        let dir = root.path().join("first");
        fs::create_dir(&dir).unwrap();
        crate::core::Session::create(
            &dir.join("session.db"),
            crate::terminal::Size::new(20, 5).unwrap(),
        )
        .unwrap();
        // The cached empty listing is under FRESH old, so only the forced
        // rescan inside resolve can see the directory.
        let (path, id) = registry.resolve("first").unwrap();
        assert_eq!(path, dir);
        assert_eq!(registry.resolve(&id).unwrap().0, dir);
        assert!(registry.resolve("missing").is_err());
    }
}
