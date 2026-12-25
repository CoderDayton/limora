use std::borrow::Cow;
use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use rusqlite::{Connection, OpenFlags, TransactionBehavior, params};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::archive::{self, Block, Record};
use super::history::Frames;
use crate::terminal::{Engine, Event, HELD_ROWS, Size, codec_id};

const APPLICATION_ID: i64 = 0x4c494d41;
const SCHEMA_VERSION: i64 = 3;

/// A single-session database. Writes use compare-and-swap sequence checks.
pub struct Store {
    connection: Connection,
    pub id: String,
    pub(super) path: PathBuf,
    writable: bool,
    /// Opened on first use.
    frames: Option<Frames>,
    // Drop the SQLite connection before releasing the writer's advisory lease.
    writer: Option<File>,
}

pub struct Recovery {
    pub engine: Engine,
    pub sequence: i64,
    pub runtime: Option<serde_json::Value>,
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct JournalEvent {
    pub sequence: i64,
    pub event: Event,
}

pub struct Updates {
    pub events: Vec<JournalEvent>,
    pub committed_sequence: i64,
    pub runtime: Option<serde_json::Value>,
}

/// Committed archive progress. Raw history is preserved, not discarded.
#[derive(Debug, serde::Serialize)]
pub struct Compaction {
    pub archived_events: usize,
    pub archived_through: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CompactBoundary {
    Archived,
    Deleted,
    Pruned,
    Committed,
}

impl Store {
    fn writable(&self) -> Result<()> {
        ensure!(self.writable, "session is open read-only");
        Ok(())
    }

    pub fn head(&mut self) -> Result<(i64, Option<serde_json::Value>)> {
        let transaction = self.connection.transaction()?;
        let sequence = committed_sequence(&transaction)?;
        let runtime = read_runtime(&transaction)?;
        transaction.commit()?;
        Ok((sequence, runtime))
    }
    /// Read a bounded, coherent committed prefix, including compressed history.
    pub fn updates(&mut self, after: i64) -> Result<Updates> {
        ensure!(after >= 0, "invalid attachment sequence");
        let transaction = self.connection.transaction()?;
        let committed_sequence = committed_sequence(&transaction)?;
        ensure!(
            after <= committed_sequence,
            "attachment cursor is ahead of the recording"
        );
        let through = after.saturating_add(16).min(committed_sequence);
        let mut events = Vec::new();
        visit_records(&transaction, after, through, |record| {
            events.push(JournalEvent {
                sequence: record.sequence,
                event: decode_record(record)?,
            });
            Ok(())
        })?;
        ensure!(
            events.last().map_or(after, |event| event.sequence) == through,
            "incomplete attachment journal"
        );
        let runtime = read_runtime(&transaction)?;
        transaction.commit()?;
        Ok(Updates {
            events,
            committed_sequence,
            runtime,
        })
    }
    pub fn create(path: &Path, size: Size) -> Result<Self> {
        Self::create_from(path, &Engine::new(size)?)
    }

    /// A new recording whose first snapshot is `engine`'s state, such as
    /// another recording's history.
    pub fn create_from(path: &Path, engine: &Engine) -> Result<Self> {
        let size = engine.size()?;
        let snapshot = engine.snapshot()?;
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options
            .open(path)
            .with_context(|| format!("create {} (must not already exist)", path.display()))?;
        lock_writer(&file)?;
        let mut connection = connect(path, true)?;
        configure_writer(&connection)?;
        let id = Uuid::new_v4().to_string();
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        transaction.execute_batch(
            "CREATE TABLE session (
                singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
                id TEXT NOT NULL,
                codec TEXT NOT NULL,
                cols INTEGER NOT NULL,
                rows INTEGER NOT NULL,
                sequence INTEGER NOT NULL CHECK (sequence >= 0)
            ) STRICT;
            CREATE TABLE events (
                sequence INTEGER PRIMARY KEY CHECK (sequence > 0),
                kind TEXT NOT NULL CHECK (kind IN ('output', 'resize')),
                payload BLOB NOT NULL,
                digest BLOB NOT NULL CHECK (length(digest) = 32)
            ) STRICT;
            CREATE TABLE snapshots (
                sequence INTEGER PRIMARY KEY CHECK (sequence >= 0),
                payload BLOB NOT NULL,
                digest BLOB NOT NULL CHECK (length(digest) = 32)
            ) STRICT;",
        )?;
        transaction.execute_batch(archive::SCHEMA)?;
        transaction.execute_batch(
            "CREATE TABLE runtime (
            singleton INTEGER PRIMARY KEY CHECK (singleton = 1), payload TEXT NOT NULL
        ) STRICT;
        CREATE TABLE input_receipts (
            id TEXT PRIMARY KEY, payload TEXT NOT NULL
        ) STRICT;",
        )?;
        transaction.pragma_update(None, "application_id", APPLICATION_ID)?;
        transaction.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        transaction.execute(
            "INSERT INTO session VALUES (1, ?1, ?2, ?3, ?4, 0)",
            params![id, codec_id(), size.cols, size.rows],
        )?;
        transaction.execute(
            "INSERT INTO snapshots VALUES (0, ?1, ?2)",
            params![snapshot, checksum(0, "snapshot", &snapshot)],
        )?;
        transaction.commit().context("commit new session")?;
        file.sync_all()?;
        super::sync_folder(super::parent_directory(path))?;
        Ok(Self {
            connection,
            id,
            path: path.to_owned(),
            writable: true,
            frames: None,
            writer: Some(file),
        })
    }

    pub fn open(path: &Path, writable: bool) -> Result<Self> {
        let writer = if writable {
            let file = OpenOptions::new().read(true).write(true).open(path)?;
            lock_writer(&file)?;
            Some(file)
        } else {
            None
        };
        let connection = connect(path, writable)?;
        let application: i64 =
            connection.pragma_query_value(None, "application_id", |row| row.get(0))?;
        let version = user_version(&connection)?;
        ensure!(
            application == APPLICATION_ID,
            "not a Limora session database"
        );
        ensure!(
            (1..=SCHEMA_VERSION).contains(&version),
            "unsupported database schema {version}; supported versions are 1..={SCHEMA_VERSION}"
        );
        let (id, codec): (String, String) = connection.query_row(
            "SELECT id, codec FROM session WHERE singleton = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        ensure!(
            codec == codec_id(),
            "incompatible terminal codec {codec}; preserve this database and use its original engine version"
        );
        if writable {
            configure_writer(&connection)?;
        }
        Ok(Self {
            connection,
            id,
            path: path.to_owned(),
            writable,
            frames: None,
            writer,
        })
    }

    #[cfg(unix)]
    pub(crate) fn deleted(&self) -> bool {
        use std::os::unix::fs::MetadataExt;
        self.writer
            .as_ref()
            .and_then(|file| file.metadata().ok())
            .is_some_and(|metadata| metadata.nlink() == 0)
    }

    /// The state saved at `sequence`.
    pub(super) fn snapshot(&self, sequence: i64) -> Result<Vec<u8>> {
        let (bytes, digest): (Vec<u8>, Vec<u8>) = self.connection.query_row(
            "SELECT payload, digest FROM snapshots WHERE sequence = ?1",
            [sequence],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        verify_checksum(sequence, "snapshot", &bytes, &digest)?;
        Ok(bytes)
    }

    /// Call `visit` with each event after `after`, through `through`.
    pub(super) fn visit(
        &mut self,
        after: i64,
        through: i64,
        mut visit: impl FnMut(i64, Event) -> Result<()>,
    ) -> Result<()> {
        let transaction = self.connection.transaction()?;
        visit_records(&transaction, after, through, |record| {
            visit(record.sequence, decode_record(record)?)
        })?;
        transaction.commit()?;
        Ok(())
    }

    /// The newest saved state and its sequence, with its marks. A state whose
    /// marks are lost serves only if it has every row; else the first one
    /// does, for a full replay.
    fn base(&mut self, through: i64) -> Result<(i64, Engine)> {
        // A live session may have saved a newer one since `through`.
        let base: i64 = self.connection.query_row(
            "SELECT max(sequence) FROM snapshots WHERE sequence <= ?1",
            [through],
            |row| row.get(0),
        )?;
        if base == 0 {
            return Ok((0, self.first(false)?));
        }
        let bytes = self.snapshot(base)?;
        let marks = self
            .frames()
            .and_then(|frames| frames.map_or(Ok(None), |frames| frames.marks(base)));
        if let Ok(Some(marks)) = marks {
            return Ok((base, Engine::restore_marked(&bytes, &marks)?));
        }
        let engine = Engine::restore_first(&bytes, base, false)?;
        if engine.scrollback_rows()? < HELD_ROWS {
            return Ok((base, engine));
        }
        Ok((0, self.first(false)?))
    }

    /// Recover the newest rows and the state, as of one committed sequence.
    pub fn recover(&mut self) -> Result<Recovery> {
        let (sequence, _) = self.head()?;
        let (base, mut engine) = self.base(sequence)?;
        let transaction = self.connection.transaction()?;
        let last = replay(&transaction, &mut engine, base, sequence)?;
        ensure!(
            last == sequence,
            "journal ends before committed sequence {sequence}"
        );
        let runtime = read_runtime(&transaction)?;
        transaction.commit()?;
        Ok(Recovery {
            engine,
            sequence,
            runtime,
        })
    }

    /// Returns only after the event and sequence have committed together.
    pub fn append(&mut self, expected: i64, event: &Event) -> Result<i64> {
        self.writable()?;
        event.validate()?;
        let next = expected
            .checked_add(1)
            .context("session sequence exhausted")?;
        let (kind, payload) = encode_event(event)?;
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        check_sequence(&transaction, expected)?;
        transaction
            .prepare_cached("INSERT INTO events VALUES (?1, ?2, ?3, ?4)")?
            .execute(params![
                next,
                kind,
                &payload[..],
                checksum(next, kind, &payload)
            ])?;
        transaction
            .prepare_cached("UPDATE session SET sequence = ?1 WHERE singleton = 1")?
            .execute([next])?;
        transaction
            .commit()
            .context("commit terminal event; state was not published")?;
        Ok(next)
    }

    pub fn checkpoint(&mut self, expected: i64, bytes: &[u8]) -> Result<()> {
        self.writable()?;
        Engine::restore(bytes).context("verify new snapshot")?;
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        check_sequence(&transaction, expected)?;
        transaction.execute(
            "INSERT INTO snapshots VALUES (?1, ?2, ?3)
             ON CONFLICT(sequence) DO UPDATE SET payload = excluded.payload, digest = excluded.digest",
            params![expected, bytes, checksum(expected, "snapshot", bytes)],
        )?;
        transaction.commit().context("commit terminal snapshot")?;
        Ok(())
    }

    fn frames_mut(&mut self) -> Result<&Frames> {
        self.writable()?;
        if self.frames.is_none() {
            self.frames = Some(Frames::create(&self.path, &self.id)?);
        }
        self.frames.as_ref().context("keyframe file")
    }

    /// Keep a keyframe of `engine`, at `sequence`, for its older rows. False
    /// if none can be made of the state it is in.
    pub(crate) fn keyframe(&mut self, sequence: i64, engine: &Engine) -> Result<bool> {
        let Some((bytes, mark)) = engine.keyframe(sequence)? else {
            return Ok(false);
        };
        self.frames_mut()?.save(mark, &bytes)?;
        Ok(true)
    }

    /// Keep the marks of the state about to be saved at `sequence`. Without
    /// them opening it takes a full replay, so a failure is only reported.
    pub(crate) fn save_marks(&mut self, sequence: i64, engine: &Engine) {
        let marks = engine.marks();
        let saved = self
            .frames_mut()
            .and_then(|frames| frames.save_marks(sequence, &marks));
        if let Err(error) = saved {
            eprintln!("marks not saved: {error:#}");
        }
    }

    /// Drop saved states but the first and the newest two.
    pub(crate) fn prune(&mut self) -> Result<()> {
        self.writable()?;
        let floor: i64 = self.connection.query_row(
            "SELECT coalesce(min(sequence), 0) FROM
                (SELECT sequence FROM snapshots ORDER BY sequence DESC LIMIT 2)",
            [],
            |row| row.get(0),
        )?;
        self.connection.execute(
            "DELETE FROM snapshots WHERE sequence > 0 AND sequence < ?1",
            [floor],
        )?;
        if let Ok(frames) = self.frames_mut() {
            let _ = frames.prune_marks(floor);
        }
        Ok(())
    }

    /// Atomically archive events covered by the previous checkpoint. Keep the
    /// initial snapshot, the latest two checkpoints, and their journal suffix.
    pub fn compact(&mut self, expected: i64) -> Result<Compaction> {
        self.compact_with(expected, |_| Ok(()))
    }

    fn compact_with(
        &mut self,
        expected: i64,
        mut boundary: impl FnMut(CompactBoundary) -> Result<()>,
    ) -> Result<Compaction> {
        self.writable()?;
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        check_sequence(&transaction, expected)?;
        verify_database(&transaction)?;
        let newest: i64 =
            transaction.query_row("SELECT max(sequence) FROM snapshots", [], |row| row.get(0))?;
        ensure!(
            newest == expected,
            "checkpoint current state before compacting"
        );
        let floor: i64 = transaction.query_row(
            "SELECT coalesce(max(sequence), 0) FROM snapshots WHERE sequence < ?1",
            [newest],
            |row| row.get(0),
        )?;
        if !has_archives(&transaction)? {
            // Version 1 remains readable. Upgrade only as part of this explicit,
            // atomic operation; interruption rolls back both schema and data.
            transaction.execute_batch(archive::SCHEMA)?;
            transaction.pragma_update(None, "user_version", 2)?;
        }
        let mut archived_events = 0;
        loop {
            let records = {
                let mut statement = transaction.prepare(
                    "SELECT sequence, kind, payload, digest FROM events WHERE sequence <= ?1 ORDER BY sequence LIMIT ?2")?;
                statement
                    .query_map(
                        params![floor, archive::BLOCK_EVENTS as i64],
                        record_from_row,
                    )?
                    .collect::<rusqlite::Result<Vec<_>>>()?
            };
            if records.is_empty() {
                break;
            }
            let block = Block::encode(&records)?;
            // Validate the compressed round trip before removing any source rows.
            let decoded = block.decode()?;
            for (before, after) in records.iter().zip(decoded.iter()) {
                ensure!(
                    before.sequence == after.sequence
                        && before.kind == after.kind
                        && before.payload == after.payload
                        && before.digest == after.digest,
                    "archive round-trip mismatch"
                );
            }
            transaction.execute(
                "INSERT INTO event_archives VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    block.first,
                    block.last,
                    block.count as i64,
                    block.payload,
                    block.digest
                ],
            )?;
            boundary(CompactBoundary::Archived)?;
            let deleted = transaction.execute(
                "DELETE FROM events WHERE sequence BETWEEN ?1 AND ?2",
                params![block.first, block.last],
            )?;
            ensure!(deleted == records.len(), "archive deletion count mismatch");
            archived_events += deleted;
            boundary(CompactBoundary::Deleted)?;
        }
        transaction.execute(
            "DELETE FROM snapshots WHERE sequence > 0 AND sequence < ?1",
            [floor],
        )?;
        boundary(CompactBoundary::Pruned)?;
        // Check the new layout, including archived event checksums and replay,
        // while a failure can still roll back the entire operation.
        verify_database(&transaction)?;
        let archived_through = transaction.query_row(
            "SELECT coalesce(max(last_sequence), 0) FROM event_archives",
            [],
            |row| row.get(0),
        )?;
        transaction.commit().context("commit journal compaction")?;
        boundary(CompactBoundary::Committed)?;
        Ok(Compaction {
            archived_events,
            archived_through,
        })
    }

    /// Verify every retained event and checkpoint against uninterrupted replay.
    pub fn verify(&mut self) -> Result<()> {
        let transaction = self.connection.transaction()?;
        verify_database(&transaction)?;
        transaction.commit()?;
        Ok(())
    }

    pub(crate) fn set_runtime(&mut self, runtime: &impl serde::Serialize) -> Result<()> {
        self.writable()?;
        self.connection.execute(
            "INSERT INTO runtime VALUES (1, ?1)
            ON CONFLICT(singleton) DO UPDATE SET payload = excluded.payload",
            [serde_json::to_string(runtime)?],
        )?;
        Ok(())
    }

    pub(crate) fn input_receipt(&self, id: &str) -> Result<Option<serde_json::Value>> {
        if user_version(&self.connection)? < 3 {
            return Ok(None);
        }
        optional_json(
            &self.connection,
            "SELECT payload FROM input_receipts WHERE id = ?1",
            [id],
        )
    }

    pub(crate) fn set_input_receipt(
        &mut self,
        id: &str,
        receipt: &impl serde::Serialize,
    ) -> Result<()> {
        self.writable()?;
        self.connection.execute(
            "INSERT INTO input_receipts VALUES (?1, ?2)
            ON CONFLICT(id) DO UPDATE SET payload = excluded.payload",
            params![id, serde_json::to_string(receipt)?],
        )?;
        Ok(())
    }
}

fn lock_writer(file: &File) -> Result<()> {
    try_lock(file).context("recording already has a writer or live worker; use read-only inspection or the worker controls")
}

#[cfg(not(target_os = "macos"))]
fn try_lock(file: &File) -> std::io::Result<()> {
    Ok(file.try_lock()?)
}

/// Locks one byte far past any database. macOS keeps `flock` and `fcntl`
/// locks in one list, so locking the whole file would lock SQLite out.
#[cfg(target_os = "macos")]
fn try_lock(file: &File) -> std::io::Result<()> {
    use nix::libc;
    use std::os::fd::AsRawFd;

    let byte = libc::flock {
        l_start: 1 << 62,
        l_len: 1,
        l_pid: 0,
        l_type: libc::F_WRLCK,
        l_whence: libc::SEEK_SET as libc::c_short,
    };
    // SAFETY: the descriptor is open and `byte` outlives the call.
    if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_OFD_SETLK, &byte) } == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

fn read_runtime(connection: &Connection) -> Result<Option<serde_json::Value>> {
    if user_version(connection)? < 3 {
        return Ok(None);
    }
    optional_json(
        connection,
        "SELECT payload FROM runtime WHERE singleton = 1",
        [],
    )
}

fn optional_json(
    connection: &Connection,
    sql: &str,
    params: impl rusqlite::Params,
) -> Result<Option<serde_json::Value>> {
    use rusqlite::OptionalExtension;
    let json: Option<String> = connection
        .prepare_cached(sql)?
        .query_row(params, |row| row.get(0))
        .optional()?;
    json.map(|value| serde_json::from_str(&value).map_err(Into::into))
        .transpose()
}

fn committed_sequence(connection: &Connection) -> Result<i64> {
    Ok(connection
        .prepare_cached("SELECT sequence FROM session")?
        .query_row([], |row| row.get(0))?)
}

fn user_version(connection: &Connection) -> Result<i64> {
    Ok(connection
        .prepare_cached("PRAGMA user_version")?
        .query_row([], |row| row.get(0))?)
}

fn record_from_row(row: &rusqlite::Row) -> rusqlite::Result<Record> {
    Ok(Record {
        sequence: row.get(0)?,
        kind: row.get(1)?,
        payload: row.get(2)?,
        digest: row.get(3)?,
    })
}

fn verify_database(connection: &Connection) -> Result<()> {
    let integrity: String =
        connection.pragma_query_value(None, "integrity_check", |row| row.get(0))?;
    ensure!(
        integrity == "ok",
        "SQLite integrity check failed: {integrity}"
    );
    let (cols, rows, end): (u16, u16, i64) =
        connection.query_row("SELECT cols, rows, sequence FROM session", [], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })?;
    let mut engine = Engine::new(Size::new(cols, rows)?)?;
    let mut previous = 0;
    {
        let mut statement = connection
            .prepare("SELECT sequence, payload, digest FROM snapshots ORDER BY sequence")?;
        let mut snapshots = statement.query([])?;
        while let Some(row) = snapshots.next()? {
            let sequence: i64 = row.get(0)?;
            let bytes: Vec<u8> = row.get(1)?;
            let digest: Vec<u8> = row.get(2)?;
            ensure!(sequence <= end, "snapshot is ahead of committed sequence");
            verify_checksum(sequence, "snapshot", &bytes, &digest)?;
            ensure!(
                replay(connection, &mut engine, previous, sequence)? == sequence,
                "incomplete journal before checkpoint"
            );
            let restored = Engine::restore(&bytes)?;
            ensure!(
                engine.matches(&restored)?,
                "snapshot at sequence {sequence} differs from journal replay"
            );
            previous = sequence;
        }
    }
    ensure!(
        replay(connection, &mut engine, previous, end)? == end,
        "incomplete journal"
    );
    let extra: i64 = connection.query_row(
        "SELECT count(*) FROM events WHERE sequence > ?1",
        [end],
        |row| row.get(0),
    )?;
    ensure!(
        extra == 0,
        "journal contains events beyond committed sequence"
    );
    if has_archives(connection)? {
        let extra: i64 = connection.query_row(
            "SELECT count(*) FROM event_archives WHERE last_sequence > ?1",
            [end],
            |row| row.get(0),
        )?;
        ensure!(
            extra == 0,
            "archive contains events beyond committed sequence"
        );
    }
    Ok(())
}

fn has_archives(connection: &Connection) -> Result<bool> {
    Ok(user_version(connection)? >= 2)
}

pub(super) fn connect(path: &Path, writable: bool) -> Result<Connection> {
    let flags = if writable {
        OpenFlags::SQLITE_OPEN_READ_WRITE
    } else {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    };
    let connection = Connection::open_with_flags(path, flags)
        .with_context(|| format!("open {}", path.display()))?;
    connection.busy_timeout(Duration::from_secs(5))?;
    connection.pragma_update(None, "trusted_schema", false)?;
    Ok(connection)
}

fn configure_writer(connection: &Connection) -> Result<()> {
    let mode: String = connection.query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))?;
    ensure!(mode == "wal", "SQLite could not enable WAL mode");
    connection.pragma_update(None, "synchronous", "FULL")?;
    let sync: i64 = connection.pragma_query_value(None, "synchronous", |row| row.get(0))?;
    ensure!(sync == 2, "SQLite FULL synchronization is required");
    // On macOS `fsync` leaves the data in the drive's cache; this gets it out.
    #[cfg(target_os = "macos")]
    connection.pragma_update(None, "fullfsync", true)?;
    Ok(())
}

fn check_sequence(connection: &Connection, expected: i64) -> Result<()> {
    let actual = committed_sequence(connection)?;
    ensure!(
        actual == expected,
        "session changed from sequence {expected} to {actual}; reopen before writing"
    );
    Ok(())
}

fn replay(connection: &Connection, engine: &mut Engine, after: i64, through: i64) -> Result<i64> {
    let mut last = after;
    visit_records(connection, after, through, |record| {
        let sequence = record.sequence;
        engine.replayed(sequence, &decode_record(record)?)?;
        last = sequence;
        Ok(())
    })?;
    Ok(last)
}

fn visit_records(
    connection: &Connection,
    after: i64,
    through: i64,
    mut visit: impl FnMut(Record) -> Result<()>,
) -> Result<()> {
    let mut previous = after;
    if has_archives(connection)? {
        let mut statement = connection.prepare_cached(
            "SELECT first_sequence, last_sequence, event_count, payload, digest FROM event_archives
             WHERE last_sequence > ?1 AND first_sequence <= ?2 ORDER BY first_sequence",
        )?;
        let mut rows = statement.query(params![after, through])?;
        while let Some(row) = rows.next()? {
            let block = Block {
                first: row.get(0)?,
                last: row.get(1)?,
                count: usize::from(row.get::<_, u16>(2)?),
                payload: row.get(3)?,
                digest: row.get(4)?,
            };
            for record in block.decode()? {
                if record.sequence > after && record.sequence <= through {
                    validate_record(previous, &record)?;
                    previous = record.sequence;
                    visit(record)?;
                }
            }
        }
    }
    let mut statement = connection.prepare_cached(
        "SELECT sequence, kind, payload, digest FROM events WHERE sequence > ?1 AND sequence <= ?2 ORDER BY sequence"
    )?;
    let mut rows = statement.query(params![after, through])?;
    while let Some(row) = rows.next()? {
        let record = record_from_row(row)?;
        validate_record(previous, &record)?;
        previous = record.sequence;
        visit(record)?;
    }
    ensure!(
        previous == through,
        "journal ends before sequence {through}"
    );
    Ok(())
}

fn validate_record(previous: i64, record: &Record) -> Result<()> {
    let Record {
        sequence,
        kind,
        payload,
        digest,
    } = record;
    ensure!(
        *sequence == previous + 1,
        "journal sequence gap after {previous}"
    );
    verify_checksum(*sequence, kind, payload, digest)?;
    Ok(())
}

fn decode_record(record: Record) -> Result<Event> {
    let Record { kind, payload, .. } = record;
    let event = match kind.as_str() {
        "output" => Event::Output(payload),
        "resize" => Event::Resize(serde_json::from_slice(&payload).context("decode resize event")?),
        _ => bail!("unsupported journal event {kind}"),
    };
    event.validate()?;
    Ok(event)
}

fn encode_event(event: &Event) -> Result<(&'static str, Cow<'_, [u8]>)> {
    Ok(match event {
        Event::Output(bytes) => ("output", bytes.into()),
        Event::Resize(size) => ("resize", serde_json::to_vec(size)?.into()),
    })
}

pub(super) fn checksum(sequence: i64, kind: &str, bytes: &[u8]) -> Vec<u8> {
    let mut hash = Sha256::new();
    hash.update(sequence.to_le_bytes());
    hash.update((kind.len() as i64).to_le_bytes());
    hash.update(kind.as_bytes());
    hash.update(bytes);
    hash.finalize().to_vec()
}

pub(super) fn verify_checksum(
    sequence: i64,
    kind: &str,
    bytes: &[u8],
    expected: &[u8],
) -> Result<()> {
    ensure!(
        checksum(sequence, kind, bytes) == expected,
        "{kind} checksum mismatch at sequence {sequence}"
    );
    Ok(())
}

#[cfg(test)]
mod compaction_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sqlite_full_preserves_the_previous_commit() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let mut store = Store::create(&directory.path().join("session.db"), Size::new(20, 4)?)?;
        let pages: i64 = store
            .connection
            .pragma_query_value(None, "page_count", |row| row.get(0))?;
        store
            .connection
            .pragma_update(None, "max_page_count", pages)?;
        let error = store
            .append(0, &Event::Output(vec![b'x'; 64 * 1024]))
            .unwrap_err();
        assert!(error.chain().any(|cause| {
            cause
                .downcast_ref::<rusqlite::Error>()
                .is_some_and(|error| {
                    error.sqlite_error_code() == Some(rusqlite::ErrorCode::DiskFull)
                })
        }));
        assert_eq!(store.recover()?.sequence, 0);
        store.verify()?;
        Ok(())
    }

    #[test]
    fn an_older_schema_has_no_input_receipts() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("session.db");
        drop(Store::create(&path, Size::new(20, 4)?)?);
        Connection::open(&path)?.execute_batch(
            "DROP TABLE runtime; DROP TABLE input_receipts; PRAGMA user_version = 2;",
        )?;
        let store = Store::open(&path, false)?;
        assert_eq!(store.input_receipt("x")?, None);
        Ok(())
    }

    #[test]
    fn sqlite_full_rolls_back_compaction() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let mut store = Store::create(&directory.path().join("session.db"), Size::new(80, 24)?)?;
        let mut seed = 1_u32;
        let bytes = (0..crate::terminal::MAX_OUTPUT_BYTES)
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                b' ' + ((seed >> 24) % 95) as u8
            })
            .collect::<Vec<_>>();
        for sequence in 0..2 {
            let next = store.append(sequence, &Event::Output(bytes.clone()))?;
            let state = store.recover()?;
            store.checkpoint(next, &state.engine.snapshot()?)?;
        }
        let pages: i64 = store
            .connection
            .pragma_query_value(None, "page_count", |row| row.get(0))?;
        store
            .connection
            .pragma_update(None, "max_page_count", pages)?;
        let error = store.compact(2).unwrap_err();
        assert!(error.chain().any(|cause| {
            cause
                .downcast_ref::<rusqlite::Error>()
                .is_some_and(|error| {
                    error.sqlite_error_code() == Some(rusqlite::ErrorCode::DiskFull)
                })
        }));
        let archives: i64 =
            store
                .connection
                .query_row("SELECT count(*) FROM event_archives", [], |row| row.get(0))?;
        let events: i64 = store
            .connection
            .query_row("SELECT count(*) FROM events", [], |row| row.get(0))?;
        assert_eq!((archives, events), (0, 2));
        assert_eq!(store.recover()?.sequence, 2);
        store.verify()?;
        Ok(())
    }
}
