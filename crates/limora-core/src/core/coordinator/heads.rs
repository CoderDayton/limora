use std::collections::HashMap;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::Result;
use serde_json::Value;

pub(super) type Head = (String, i64, Option<Value>);

type Mark = Option<(u64, u64, i64, i64)>;

fn mark(path: &Path) -> Mark {
    let meta = fs::metadata(path).ok()?;
    Some((meta.ino(), meta.len(), meta.mtime(), meta.mtime_nsec()))
}

type Stamp = (Mark, Mark);

fn stamp(database: &Path) -> Stamp {
    let mut wal = database.as_os_str().to_owned();
    wal.push("-wal");
    (mark(database), mark(Path::new(&wal)))
}

#[derive(Default)]
pub(super) struct Heads {
    known: Mutex<HashMap<PathBuf, (Stamp, Head)>>,
}

impl Heads {
    pub(super) fn get(
        &self,
        database: &Path,
        read: impl FnOnce(&Path) -> Result<Head>,
    ) -> Result<Head> {
        let before = stamp(database);
        if let Some((seen, head)) = self.known.lock().unwrap().get(database)
            && *seen == before
        {
            return Ok(head.clone());
        }
        let head = read(database)?;
        if stamp(database) == before {
            self.known
                .lock()
                .unwrap()
                .insert(database.to_owned(), (before, head.clone()));
        }
        Ok(head)
    }

    pub(super) fn keep(&self, databases: &[PathBuf]) {
        let databases: std::collections::HashSet<&PathBuf> = databases.iter().collect();
        self.known
            .lock()
            .unwrap()
            .retain(|path, _| databases.contains(path));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn head(sequence: i64) -> Head {
        ("id".into(), sequence, None)
    }

    #[test]
    fn an_unchanged_recording_is_not_read_again() {
        let dir = tempfile::tempdir().unwrap();
        let database = dir.path().join("session.db");
        fs::write(&database, b"one").unwrap();
        let heads = Heads::default();
        let reads = Cell::new(0);
        let read = |_: &Path| {
            reads.set(reads.get() + 1);
            Ok(head(1))
        };
        assert_eq!(heads.get(&database, read).unwrap().1, 1);
        assert_eq!(heads.get(&database, read).unwrap().1, 1);
        assert_eq!(reads.get(), 1);
    }

    #[test]
    fn a_write_to_the_database_or_its_log_reads_again() {
        let dir = tempfile::tempdir().unwrap();
        let database = dir.path().join("session.db");
        fs::write(&database, b"one").unwrap();
        let heads = Heads::default();
        heads.get(&database, |_| Ok(head(1))).unwrap();
        fs::write(dir.path().join("session.db-wal"), b"commit").unwrap();
        assert_eq!(heads.get(&database, |_| Ok(head(2))).unwrap().1, 2);
        fs::write(&database, b"checkpointed").unwrap();
        assert_eq!(heads.get(&database, |_| Ok(head(3))).unwrap().1, 3);
        assert_eq!(heads.get(&database, |_| Ok(head(4))).unwrap().1, 3);
    }

    #[test]
    fn a_failed_read_is_tried_again() {
        let dir = tempfile::tempdir().unwrap();
        let database = dir.path().join("session.db");
        fs::write(&database, b"one").unwrap();
        let heads = Heads::default();
        assert!(heads.get(&database, |_| anyhow::bail!("locked")).is_err());
        assert_eq!(heads.get(&database, |_| Ok(head(5))).unwrap().1, 5);
    }

    #[test]
    fn removed_recordings_are_forgotten() {
        let dir = tempfile::tempdir().unwrap();
        let database = dir.path().join("session.db");
        fs::write(&database, b"one").unwrap();
        let heads = Heads::default();
        heads.get(&database, |_| Ok(head(1))).unwrap();
        heads.keep(&[]);
        assert!(heads.known.lock().unwrap().is_empty());
    }
}
