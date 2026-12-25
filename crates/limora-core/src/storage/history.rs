//! Rows that left memory, rebuilt from the recording.
//!
//! Beside a recording lies a file of keyframes: the terminal's state without
//! its scrollback, every few MiB of output. Replaying from one of them gives
//! the rows printed after it. The file also holds the marks of the saved
//! states. All of it can be made again from the recording, so losing the file
//! costs time, not history.

use std::collections::HashMap;
use std::fs::OpenOptions;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use super::Store;
use super::journal::{checksum, connect, verify_checksum};
use crate::terminal::marks::Mark;
use crate::terminal::{Engine, Event};

/// Output between keyframes.
pub(crate) const FRAME_BYTES: usize = 4 * 1024 * 1024;
/// Rows a page of older history should hold.
const PAGE_ROWS: u64 = 20_000;
/// Rows it settles for once that takes a longer replay than `FAR` keyframes.
const LEAST_ROWS: u64 = 200;
const FAR: usize = 4;
/// Keyframes to go back at most while the program prints next to no lines.
const FARTHEST: usize = 64;
/// Rows a page holds past the place it joins the newer ones, so a screen of
/// rows never has to be put together from two.
const OVERLAP_ROWS: usize = 300;
const OVERLAP_BYTES: usize = 256 * 1024;
/// Revived sessions to follow back at most.
const CHAIN: usize = 1_000;

/// The keyframes and marks of one recording.
pub(crate) struct Frames(Connection);

impl Frames {
    fn path(recording: &Path) -> PathBuf {
        recording.with_extension("frames.db")
    }

    /// The file of the recording `id` at `recording`, if there is one.
    pub(super) fn open(recording: &Path, id: &str) -> Result<Option<Self>> {
        let path = Self::path(recording);
        if !path.exists() {
            return Ok(None);
        }
        let connection = connect(&path, false)?;
        let of: Option<String> = connection
            .query_row("SELECT id FROM recording", [], |row| row.get(0))
            .optional()?;
        Ok((of.as_deref() == Some(id)).then_some(Self(connection)))
    }

    /// The same, made if it is missing.
    pub(super) fn create(recording: &Path, id: &str) -> Result<Self> {
        let path = Self::path(recording);
        let mut options = OpenOptions::new();
        options.write(true).create(true).truncate(false);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        options
            .open(&path)
            .with_context(|| format!("create {}", path.display()))?;
        let mut connection = connect(&path, true)?;
        let _: String = connection.query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))?;
        connection.pragma_update(None, "synchronous", "NORMAL")?;
        let transaction =
            connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        transaction.execute_batch(
            "CREATE TABLE IF NOT EXISTS recording (id TEXT NOT NULL) STRICT;
            CREATE TABLE IF NOT EXISTS frames (
                sequence INTEGER PRIMARY KEY, line INTEGER NOT NULL, row INTEGER NOT NULL,
                payload BLOB NOT NULL, digest BLOB NOT NULL
            ) STRICT;
            CREATE TABLE IF NOT EXISTS marks (
                sequence INTEGER PRIMARY KEY, payload TEXT NOT NULL
            ) STRICT;",
        )?;
        let of: Option<String> = transaction
            .query_row("SELECT id FROM recording", [], |row| row.get(0))
            .optional()?;
        if of.as_deref() != Some(id) {
            // Another recording's, such as after a file was copied over.
            transaction
                .execute_batch("DELETE FROM recording; DELETE FROM frames; DELETE FROM marks;")?;
            transaction.execute("INSERT INTO recording VALUES (?1)", [id])?;
        }
        transaction.commit()?;
        Ok(Self(connection))
    }

    pub(super) fn save(&self, mark: Mark, bytes: &[u8]) -> Result<()> {
        self.0.execute(
            "INSERT OR IGNORE INTO frames VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                mark.sequence,
                i64::try_from(mark.line)?,
                i64::try_from(mark.row)?,
                bytes,
                checksum(mark.sequence, "frame", bytes)
            ],
        )?;
        Ok(())
    }

    /// Keep the marks of the state saved at `sequence`.
    pub(super) fn save_marks(&self, sequence: i64, marks: &[Mark]) -> Result<()> {
        self.0.execute(
            "INSERT OR REPLACE INTO marks VALUES (?1, ?2)",
            params![sequence, serde_json::to_string(marks)?],
        )?;
        Ok(())
    }

    /// Forget the marks of saved states before `floor`.
    pub(super) fn prune_marks(&self, floor: i64) -> Result<()> {
        self.0
            .execute("DELETE FROM marks WHERE sequence < ?1", [floor])?;
        Ok(())
    }

    pub(super) fn marks(&self, sequence: i64) -> Result<Option<Vec<Mark>>> {
        let json: Option<String> = self
            .0
            .query_row(
                "SELECT payload FROM marks WHERE sequence = ?1",
                [sequence],
                |row| row.get(0),
            )
            .optional()?;
        json.map(|json| serde_json::from_str(&json).context("decode saved marks"))
            .transpose()
    }

    /// Where to replay from for the rows above `line`, printed by `sequence`.
    fn before(&self, sequence: i64, line: u64) -> Result<Option<i64>> {
        let mut statement = self.0.prepare(
            "SELECT sequence, line FROM frames WHERE sequence < ?1 ORDER BY sequence DESC",
        )?;
        let mut rows = statement.query([sequence])?;
        let mut newer = line;
        let mut back = 0;
        while let Some(row) = rows.next()? {
            let (at, first): (i64, i64) = (row.get(0)?, row.get(1)?);
            let first = first.unsigned_abs();
            back += 1;
            // Lines count from 0 again where a program erased the scrollback.
            let erased = first > newer;
            let enough = first + PAGE_ROWS <= line
                || (back >= FAR && first + LEAST_ROWS <= line)
                || (back >= FARTHEST && first < line);
            if erased || enough {
                return Ok(Some(at));
            }
            newer = first;
        }
        Ok(None)
    }

    /// Where to replay from for `line` and what follows, up to `mark`, and
    /// the line there. None if it is older than every keyframe; then the line
    /// is the oldest one's.
    fn holding(&self, mark: Mark, line: u64) -> Result<(Option<i64>, u64)> {
        let mut statement = self.0.prepare(
            "SELECT sequence, line FROM frames WHERE sequence < ?1 ORDER BY sequence DESC",
        )?;
        let mut rows = statement.query([mark.sequence])?;
        let mut newer = mark.line;
        while let Some(row) = rows.next()? {
            let (at, first): (i64, i64) = (row.get(0)?, row.get(1)?);
            let first = first.unsigned_abs();
            if first > newer || first <= line {
                return Ok((Some(at), first));
            }
            newer = first;
        }
        Ok((None, newer))
    }

    /// The lines keyframes began at, so engines replayed from different ones
    /// count alike.
    fn lines(&self, after: i64, before: i64) -> Result<HashMap<i64, u64>> {
        let mut statement = self
            .0
            .prepare("SELECT sequence, line FROM frames WHERE sequence > ?1 AND sequence < ?2")?;
        let rows = statement.query_map([after, before], |row| {
            Ok((row.get(0)?, row.get::<_, i64>(1)?.unsigned_abs()))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn engine(&self, sequence: i64) -> Result<Engine> {
        let (line, row, bytes, digest): (i64, i64, Vec<u8>, Vec<u8>) = self.0.query_row(
            "SELECT line, row, payload, digest FROM frames WHERE sequence = ?1",
            [sequence],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )?;
        verify_checksum(sequence, "frame", &bytes, &digest)?;
        let mark = Mark {
            sequence,
            line: line.unsigned_abs(),
            row: usize::try_from(row)?,
        };
        Engine::restore_marked(&bytes, &[mark])
    }
}

/// The recording that a revived session's one continues, for the rows that
/// were already out of memory then.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Earlier {
    id: String,
    /// Relative to this recording's folder.
    recording: PathBuf,
    sequence: i64,
    /// The marks on the rows this recording began with. Their sequences are
    /// the earlier recording's.
    pub marks: Vec<Mark>,
}

impl Earlier {
    fn name(recording: &Path) -> Result<String> {
        let stem = recording.file_stem().context("recording name")?;
        Ok(format!("{}.earlier.json", stem.to_string_lossy()))
    }

    /// Note that the recording to be made at `recording` begins with
    /// `engine`, the state of `from` at `sequence`.
    pub fn save(
        recording: &Path,
        from: &Path,
        id: &str,
        sequence: i64,
        engine: &Engine,
    ) -> Result<()> {
        let folder = super::parent_directory(recording).canonicalize()?;
        let from = from.canonicalize()?;
        // Relative where it can be, so a moved data folder keeps the link.
        let beside = folder
            .parent()
            .and_then(|root| from.strip_prefix(root).ok())
            .map(|name| Path::new("..").join(name));
        let earlier = Self {
            id: id.to_owned(),
            recording: beside.unwrap_or(from),
            sequence,
            marks: engine.marks(),
        };
        super::save_json(&folder, &Self::name(recording)?, &earlier)
    }

    pub(super) fn load(recording: &Path) -> Result<Option<Self>> {
        let folder = super::parent_directory(recording);
        let path = folder.join(Self::name(recording)?);
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error).with_context(|| format!("read {}", path.display())),
        };
        let mut earlier: Self =
            serde_json::from_slice(&bytes).with_context(|| format!("decode {}", path.display()))?;
        let up = matches!(
            earlier.recording.components().next(),
            Some(Component::ParentDir | Component::RootDir | Component::Prefix(_))
        );
        ensure!(up, "invalid earlier recording in {}", path.display());
        earlier.recording = folder.join(&earlier.recording);
        Ok(Some(earlier))
    }

    /// The earlier recording, unless it is gone or is not the same any more.
    fn open(&self) -> Result<Store> {
        let mut store = Store::open(&self.recording, false)
            .context("the recording this session continues is gone")?;
        ensure!(
            store.id == self.id && store.head()?.0 == self.sequence,
            "the recording this session continues was changed"
        );
        Ok(store)
    }
}

/// A page of older history, joined to newer rows at a mark.
pub struct Past {
    /// The recording its marks are of: the one asked, or one it continues.
    pub recording: String,
    /// The terminal as it was a little after the mark.
    pub snapshot: Vec<u8>,
    /// Its marks up to the one asked for, which is the last; the first says
    /// whether there is more to ask for.
    pub marks: Vec<Mark>,
}

/// The rows above `mark`, held by an engine of the recording `of`: the one
/// at `recording`, or one it continues. With `line`, a page that has that
/// line and those after it instead, for the way back down.
pub fn past(recording: &Path, of: &str, mark: Mark, line: Option<u64>) -> Result<Past> {
    let mut store = printer(Store::open(recording, false)?, of, mark)?;
    let Some(line) = line else {
        return store.past(mark);
    };
    let mut mark = mark;
    for _ in 0..CHAIN {
        if let Some(page) = store.reaching(mark, line)? {
            return Ok(page);
        }
        let earlier = Earlier::load(&store.path)?.context("the recording has no such line")?;
        mark = *earlier.marks.first().context("no marks to go on from")?;
        store = printer(earlier.open()?, &earlier.id, mark)?;
    }
    anyhow::bail!("too many earlier recordings")
}

/// The recording that set `mark`, which the recording `of` holds: `store` or
/// one it continues.
fn printer(mut store: Store, of: &str, mark: Mark) -> Result<Store> {
    let mut found = store.id == of;
    for _ in 0..CHAIN {
        let Some(earlier) = Earlier::load(&store.path)? else {
            break;
        };
        // A recording's first rows carry the marks of the one before.
        let begins_with_it = earlier
            .marks
            .iter()
            .any(|theirs| (theirs.sequence, theirs.line) == (mark.sequence, mark.line));
        if found && !begins_with_it {
            break;
        }
        store = earlier.open()?;
        found |= store.id == of;
    }
    ensure!(found, "the session does not continue recording {of}");
    Ok(store)
}

impl Store {
    pub(super) fn frames(&self) -> Result<Option<Frames>> {
        Frames::open(&self.path, &self.id)
    }

    /// The state the recording began with.
    pub(super) fn first(&mut self, whole: bool) -> Result<Engine> {
        let bytes = self.snapshot(0)?;
        match Earlier::load(&self.path)? {
            Some(earlier) if !whole => Engine::restore_marked(&bytes, &earlier.marks),
            _ => Engine::restore_first(&bytes, 0, whole),
        }
    }

    /// The final state with every row since the first, however many.
    pub fn whole(&mut self) -> Result<Engine> {
        // Oldest last.
        let mut chain = Vec::new();
        let mut earlier = Earlier::load(&self.path)?;
        while let Some(link) = earlier
            && chain.len() < CHAIN
            && let Ok(store) = link.open()
        {
            earlier = Earlier::load(&store.path)?;
            chain.push(store);
        }
        let mut engine = match chain.last_mut() {
            Some(oldest) => oldest.first(true)?,
            None => self.first(true)?,
        };
        for store in chain.iter_mut().rev().chain([self]) {
            let (head, _) = store.head()?;
            store.visit(0, head, |_, event| engine.apply(&event))?;
        }
        Ok(engine)
    }

    fn past(&mut self, mark: Mark) -> Result<Past> {
        let (engine, marks) = match self.page(mark, true)? {
            Some(page) => page,
            // What came after the mark wiped the rows.
            None => self
                .page(mark, false)?
                .context("the recording has no such mark")?,
        };
        Ok(Past {
            recording: self.id.clone(),
            snapshot: engine.attachment_snapshot()?,
            marks,
        })
    }

    /// The state at `mark`, `overlap`ping what came after it. None if the
    /// mark's row is not in it.
    fn page(&mut self, mark: Mark, overlap: bool) -> Result<Option<(Engine, Vec<Mark>)>> {
        let frames = self.frames().unwrap_or_default();
        let start = match &frames {
            Some(frames) => frames.before(mark.sequence, mark.line)?,
            None => None,
        };
        let mut engine = match (&frames, start) {
            (Some(frames), Some(start)) => frames.engine(start)?,
            _ => self.first(mark.sequence == 0)?,
        };
        let start = start.unwrap_or(0);
        let lines = match &frames {
            Some(frames) => frames.lines(start, mark.sequence)?,
            None => HashMap::new(),
        };
        // A recording without keyframes gets them on the way.
        let fill = if lines.is_empty() {
            Frames::create(&self.path, &self.id).ok()
        } else {
            None
        };
        let mut since = 0;
        self.visit(start, mark.sequence, |sequence, event| {
            since += engine.replayed(sequence, &event)?;
            if let Some(&line) = lines.get(&sequence) {
                engine.mark_as(sequence, line)?;
            }
            if since >= FRAME_BYTES
                && let Some(fill) = &fill
                && let Some((bytes, at)) = engine.keyframe(sequence)?
            {
                since = 0;
                let _ = fill.save(at, &bytes);
            }
            Ok(())
        })?;
        engine.mark_as(mark.sequence, mark.line)?;
        if overlap {
            self.overlap(&mut engine, mark.sequence)?;
        }
        engine.leave_full_screen()?;
        Ok(marks_to(&engine, mark.sequence).map(|marks| (engine, marks)))
    }

    /// A page from `line` on, ending at `mark` at the latest. None if an
    /// earlier recording printed the line.
    fn reaching(&mut self, mark: Mark, line: u64) -> Result<Option<Past>> {
        let frames = self.frames().unwrap_or_default();
        let (start, from) = match &frames {
            Some(frames) => frames.holding(mark, line)?,
            None => (None, mark.line),
        };
        let (mut engine, from) = match (&frames, start) {
            (Some(frames), Some(start)) => (frames.engine(start)?, from),
            _ => {
                let engine = self.first(false)?;
                let marks = engine.marks();
                let first = marks.first().map_or(0, |mark| mark.line);
                let last = marks.last().map_or(0, |mark| mark.line);
                if line < first && last <= from {
                    return Ok(None);
                }
                (engine, last)
            }
        };
        let start = start.unwrap_or(0);
        let lines = match &frames {
            Some(frames) => frames.lines(start, mark.sequence)?,
            None => HashMap::new(),
        };
        // Until the scrollback is erased, if that comes first, lines are not
        // the ones asked for.
        let mut counting = from <= mark.line;
        let (mut sequence, mut top) = (start, from);
        'replay: while sequence < mark.sequence {
            let events = self.updates(sequence)?.events;
            ensure!(!events.is_empty(), "the recording has no such mark");
            for next in events {
                sequence = next.sequence;
                engine.replayed(sequence, &next.event)?;
                if let Some(&line) = lines.get(&sequence) {
                    engine.mark_as(sequence, line)?;
                }
                if let Some(now) = engine.top_line()? {
                    counting |= now < top;
                    top = now;
                    if counting && now >= line + PAGE_ROWS {
                        break 'replay;
                    }
                }
                if sequence >= mark.sequence {
                    break 'replay;
                }
            }
        }
        if sequence == mark.sequence {
            engine.mark_as(sequence, mark.line)?;
        } else {
            engine.mark_now(sequence)?;
        }
        self.overlap(&mut engine, sequence)?;
        engine.leave_full_screen()?;
        let marks = marks_to(&engine, sequence).context("the recording has no such line")?;
        Ok(Some(Past {
            recording: self.id.clone(),
            snapshot: engine.attachment_snapshot()?,
            marks,
        }))
    }

    /// Go on for a few rows past the mark at `joint`, but not over an erased
    /// scrollback.
    fn overlap(&mut self, engine: &mut Engine, joint: i64) -> Result<()> {
        let mut sequence = joint;
        let mut bytes = 0;
        while bytes < OVERLAP_BYTES {
            let events = self.updates(sequence)?.events;
            if events.is_empty() {
                return Ok(());
            }
            for next in events {
                if let Event::Output(output) = &next.event
                    && (contains(output, b"\x1b[3J") || contains(output, b"\x1bc"))
                {
                    return Ok(());
                }
                sequence = next.sequence;
                bytes += engine.replayed(sequence, &next.event)?.max(1);
                let below = marks_to(engine, joint)
                    .and_then(|marks| marks.last().map(|mark| engine.rows_after(mark.row)));
                if below.is_none_or(|below| below >= OVERLAP_ROWS) {
                    return Ok(());
                }
            }
        }
        Ok(())
    }
}

/// The marks up to the one of event `joint`; None if its row is gone.
fn marks_to(engine: &Engine, joint: i64) -> Option<Vec<Mark>> {
    let mut marks = engine.marks();
    let last = marks.iter().rposition(|mark| mark.sequence == joint)?;
    marks.truncate(last + 1);
    Some(marks)
}

fn contains(bytes: &[u8], part: &[u8]) -> bool {
    bytes.windows(part.len()).any(|window| window == part)
}

#[cfg(test)]
mod tests;
