//! Marks tie rows an engine holds to places in the recording, so rows that
//! left memory can be rebuilt from it and joined to the ones still here.

use super::{Engine, Event};
use anyhow::{Context, Result, ensure};
use ghostty_vt::{
    screen::{Screen, TrackedGridRef},
    snapshot,
    terminal::{Mode, Point, PointCoordinate, PointSpace},
};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

/// Output between looks at how far the screen moved.
const LOOK: usize = 8 * 1024;
/// Rows between marks.
const SPACING: usize = 256;
/// A start mark set during an event, until the event's sequence is known.
const PENDING: i64 = -1;

/// The top row of the screen as it was after an event.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mark {
    pub sequence: i64,
    /// How many lines came before it, each as wide as it was printed.
    /// 0 is the first line: nothing is older.
    pub line: u64,
    /// Its row now, counted from the oldest row the engine holds.
    pub row: usize,
}

struct Pin {
    sequence: i64,
    line: u64,
    grid: TrackedGridRef,
}

impl Pin {
    fn mark(&self) -> Option<Mark> {
        let row = self.grid.point(PointSpace::Screen).ok()??.y as usize;
        Some(Mark {
            sequence: self.sequence,
            line: self.line,
            row,
        })
    }
}

/// Which line is on which row of an engine, by its marks.
pub struct Lines(Vec<Mark>);

impl Lines {
    /// The line `row` begins, counted like [`Mark::line`]. A reflow since it
    /// was printed makes it an estimate between marks.
    pub fn line_at(&self, row: usize) -> u64 {
        let marks = &self.0;
        let next = marks.partition_point(|mark| mark.row <= row);
        match (next.checked_sub(1), marks.get(next)) {
            (Some(at), next) => {
                let line = marks[at].line + (row - marks[at].row) as u64;
                next.map_or(line, |next| line.min(next.line))
            }
            (None, Some(first)) => first.line.saturating_sub((first.row - row) as u64),
            (None, None) => row as u64,
        }
    }

    /// The row [`Lines::line_at`] gives `line` for.
    pub fn row_at(&self, line: u64) -> usize {
        let marks = &self.0;
        let next = marks.partition_point(|mark| mark.line <= line);
        match (next.checked_sub(1), marks.get(next)) {
            (Some(at), next) => {
                let row = marks[at].row + (line - marks[at].line) as usize;
                next.map_or(row, |next| row.min(next.row))
            }
            (None, Some(first)) => first.row.saturating_sub((first.line - line) as usize),
            (None, None) => line as usize,
        }
    }
}

#[derive(Default)]
pub(super) struct Marks {
    pins: VecDeque<Pin>,
    output: usize,
}

impl Engine {
    fn pin(&self, sequence: i64, line: u64, row: usize) -> Result<Pin> {
        let y = u32::try_from(row)?;
        let grid = self
            .terminal
            .track_grid_ref(Point::Screen(PointCoordinate { x: 0, y }))?;
        Ok(Pin {
            sequence,
            line,
            grid,
        })
    }

    fn primary(&self) -> Result<bool> {
        Ok(self.terminal.active_screen()? == Screen::Primary)
    }

    /// Start counting lines from the oldest row held.
    pub(super) fn mark_start(&mut self) -> Result<()> {
        self.marks.pins.clear();
        let pin = self.pin(PENDING, 0, 0)?;
        self.marks.pins.push_back(pin);
        Ok(())
    }

    /// A program erased the scrollback (CSI 3 J or a full reset).
    pub(super) fn erased(&mut self) -> Result<()> {
        if self.primary()? && self.terminal.scrollback_rows()? == 0 {
            self.mark_start()?;
        }
        Ok(())
    }

    /// Note that event `sequence`, of `output` bytes, was just applied.
    pub fn applied(&mut self, sequence: i64, output: usize) -> Result<()> {
        if let Some(pin) = self.marks.pins.back_mut()
            && pin.sequence == PENDING
        {
            pin.sequence = sequence;
        }
        self.marks.output = self.marks.output.saturating_add(output);
        if self.marks.output < LOOK || !self.primary()? {
            return Ok(());
        }
        self.marks.output = 0;
        self.mark(sequence, SPACING)
    }

    /// Apply a recorded event and note it, returning its bytes of output.
    pub fn replayed(&mut self, sequence: i64, event: &Event) -> Result<usize> {
        self.apply(event)?;
        let output = event.output();
        self.applied(sequence, output)?;
        Ok(output)
    }

    /// Rows of the main screen below `row`; the screen in use must be it.
    pub fn rows_after(&self, row: usize) -> usize {
        let total = self.terminal.total_rows().unwrap_or(0);
        total.saturating_sub(row + 1)
    }

    /// Show the main screen, as if the full-screen program in front of it
    /// had ended.
    pub fn leave_full_screen(&mut self) -> Result<()> {
        if !self.primary()? {
            self.terminal.vt_write(b"\x18\x1b[?1049l\x1b[?1047l");
        }
        Ok(())
    }

    /// Mark the top of the screen now, whatever its distance from the last mark.
    pub fn mark_now(&mut self, sequence: i64) -> Result<()> {
        if !self.primary()? {
            return Ok(());
        }
        // A screen made taller took rows back from the scrollback.
        let row = self.terminal.scrollback_rows()?;
        while let Some(last) = self.marks.pins.back().and_then(Pin::mark)
            && last.row > row
        {
            self.marks.pins.pop_back();
            if self.marks.pins.is_empty() {
                let line = last.line.saturating_sub((last.row - row) as u64);
                let pin = self.pin(sequence, line, row)?;
                self.marks.pins.push_back(pin);
            }
        }
        self.mark(sequence, 0)
    }

    /// [`Engine::mark_now`], counting on from the line another engine gave it.
    pub fn mark_as(&mut self, sequence: i64, line: u64) -> Result<()> {
        self.mark_now(sequence)?;
        if let Some(last) = self.marks.pins.back_mut()
            && last.sequence == sequence
        {
            last.line = line;
        }
        Ok(())
    }

    /// The line at the top of the screen; None behind a full-screen program.
    pub fn top_line(&self) -> Result<Option<u64>> {
        if !self.primary()? {
            return Ok(None);
        }
        let row = self.terminal.scrollback_rows()?;
        Ok(self.marks.pins.back().map(|pin| match pin.mark() {
            Some(last) => (last.line + row as u64).saturating_sub(last.row as u64),
            None => pin.line + row as u64,
        }))
    }

    /// The rows held now, by line.
    pub fn lines(&self) -> Lines {
        Lines(self.marks())
    }

    /// See [`Lines::line_at`].
    pub fn line_at(&self, row: usize) -> u64 {
        self.lines().line_at(row)
    }

    /// See [`Lines::row_at`].
    pub fn row_at(&self, line: u64) -> usize {
        self.lines().row_at(line)
    }

    /// Where the text on `row` is in `other`, by the nearest mark both have.
    pub fn row_in(&self, row: usize, other: &Self) -> usize {
        let theirs = other.marks();
        let shared = self
            .marks()
            .into_iter()
            .filter_map(|mark| {
                let same = theirs
                    .iter()
                    .find(|their| (their.sequence, their.line) == (mark.sequence, mark.line))?;
                Some((mark.row, same.row))
            })
            .min_by_key(|(mine, _)| mine.abs_diff(row));
        match shared {
            Some((mine, theirs)) => (theirs + row).saturating_sub(mine),
            None => other.row_at(self.line_at(row)),
        }
    }

    fn mark(&mut self, sequence: i64, spacing: usize) -> Result<()> {
        let row = self.terminal.scrollback_rows()?;
        let line = match self.marks.pins.back() {
            None => return Ok(()),
            Some(last) => match last.mark() {
                Some(last)
                    if row < last.row + spacing
                        || (row == last.row && last.sequence == sequence) =>
                {
                    return Ok(());
                }
                Some(last) => last.line + (row - last.row) as u64,
                None => last.line + row as u64,
            },
        };
        let pin = self.pin(sequence, line, row)?;
        self.marks.pins.push_back(pin);
        while self
            .marks
            .pins
            .front()
            .is_some_and(|pin| pin.mark().is_none())
        {
            self.marks.pins.pop_front();
        }
        Ok(())
    }

    /// The marks on rows of the main screen the engine still holds, oldest
    /// first.
    pub fn marks(&self) -> Vec<Mark> {
        self.marks.pins.iter().filter_map(Pin::mark).collect()
    }

    /// Restore with the marks the engine had when `bytes` was made.
    pub fn restore_marked(bytes: &[u8], marks: &[Mark]) -> Result<Self> {
        Self::restore(bytes)?.with_marks(bytes, marks)
    }

    /// Restore a state whose rows are the first of a recording: at `sequence`,
    /// nothing is older than its oldest row.
    pub fn restore_first(bytes: &[u8], sequence: i64, whole: bool) -> Result<Self> {
        let rows = history_rows(bytes)?;
        let mut marks = vec![Mark {
            sequence,
            line: 0,
            row: 0,
        }];
        if rows > 0 {
            marks.push(Mark {
                sequence,
                line: rows as u64,
                row: rows,
            });
        }
        let engine = if whole {
            Self::restore_whole(bytes)?
        } else {
            Self::restore(bytes)?
        };
        engine.with_marks(bytes, &marks)
    }

    /// Whether marks can be set again after a restore: not while a
    /// full-screen program's output is cut off inside a character.
    pub fn markable(&self) -> Result<bool> {
        Ok(self.primary()?
            || self
                .terminal
                .continuation()?
                .first()
                .is_none_or(|&byte| byte == 0x1b))
    }

    /// Rows are counted from the oldest row in `bytes`; the restored engine
    /// may have dropped some of them.
    fn with_marks(mut self, bytes: &[u8], marks: &[Mark]) -> Result<Self> {
        let rows = history_rows(bytes)?;
        self.set_marks(marks, rows)?;
        Ok(self)
    }

    fn set_marks(&mut self, marks: &[Mark], rows: usize) -> Result<()> {
        self.marks.pins.clear();
        if self.primary()? {
            return self.pin_all(marks, rows);
        }
        // Rows can be pinned only on the screen in use. Mode 47 swaps the
        // screens and nothing else; an unfinished sequence is taken back and
        // written again after.
        let open = self.terminal.continuation()?;
        if open.first().is_some_and(|&byte| byte != 0x1b) {
            return Ok(());
        }
        if !open.is_empty() {
            self.terminal.vt_write(b"\x18");
        }
        let legacy = self.terminal.mode(Mode::ALT_SCREEN_LEGACY)?;
        self.terminal.vt_write(b"\x1b[?47l");
        let pinned = self.pin_all(marks, rows);
        self.terminal.vt_write(b"\x1b[?47h");
        self.terminal.set_mode(Mode::ALT_SCREEN_LEGACY, legacy)?;
        self.terminal.vt_write(&open);
        pinned
    }

    fn pin_all(&mut self, marks: &[Mark], rows: usize) -> Result<()> {
        let dropped = rows.saturating_sub(self.terminal.scrollback_rows()?);
        let total = self.terminal.total_rows()?;
        for mark in marks {
            let Some(row) = mark.row.checked_sub(dropped) else {
                continue;
            };
            ensure!(row < total, "mark outside the scrollback");
            let pin = self.pin(mark.sequence, mark.line, row)?;
            self.marks.pins.push_back(pin);
        }
        Ok(())
    }

    /// Whether every row since the first is still held.
    pub fn holds_all(&self) -> bool {
        self.marks().first().is_some_and(|mark| mark.line == 0)
    }

    pub fn scrollback_rows(&self) -> Result<usize> {
        Ok(self.terminal.scrollback_rows()?)
    }

    /// The oldest mark, when rows above the oldest one held exist only in
    /// the recording.
    pub fn older(&self) -> Option<Mark> {
        if !self.primary().ok()? {
            return None;
        }
        self.marks
            .pins
            .iter()
            .find_map(Pin::mark)
            .filter(|mark| mark.line > 0)
    }

    /// The complete state with at most a page of scrollback, and the mark at
    /// the top of its main screen. None before any mark was set, or while
    /// marks could not be set again.
    pub fn keyframe(&self, sequence: i64) -> Result<Option<(Vec<u8>, Mark)>> {
        /// Stops the encoder, which writes the screen before the history.
        struct Prefix(Vec<u8>, usize);
        impl std::io::Write for Prefix {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                if self.0.len() >= self.1 {
                    return Err(std::io::Error::other("enough"));
                }
                self.0.extend_from_slice(bytes);
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        if !self.markable()? {
            return Ok(None);
        }
        let mut limit = 256 * 1024;
        loop {
            let mut prefix = Prefix(Vec::new(), limit);
            let whole = snapshot::encode_to(&self.terminal, &mut prefix).is_ok();
            let mut decoder = snapshot::Decoder::from_slice(&prefix.0);
            decoder.set_max_continuation_bytes(super::CONTINUATION_BYTES)?;
            decoder.set_retain_continuation(true)?;
            match decoder.ready() {
                Ok(_) => {
                    let rows = decoder.history_rows_primary()?.unwrap_or(0) as usize;
                    let terminal = decoder
                        .into_terminal()
                        .context("decode terminal keyframe")?;
                    let bytes = snapshot::encode(&terminal)?.to_vec();
                    let Some(pin) = self.marks.pins.back() else {
                        return Ok(None);
                    };
                    let line = match pin.mark() {
                        Some(last) => last.line + rows.saturating_sub(last.row) as u64,
                        None => pin.line + rows as u64,
                    };
                    let row = history_rows(&bytes).context("decode terminal keyframe")?;
                    let mark = Mark {
                        sequence,
                        line,
                        row,
                    };
                    return Ok(Some((bytes, mark)));
                }
                Err(error) if whole => return Err(error).context("decode terminal keyframe"),
                Err(_) => limit *= 4,
            }
        }
    }
}

/// The main screen's rows above the screen in an encoded terminal.
fn history_rows(bytes: &[u8]) -> Result<usize> {
    let mut decoder = snapshot::Decoder::from_slice(bytes);
    decoder.set_max_continuation_bytes(super::CONTINUATION_BYTES)?;
    decoder.ready()?;
    Ok(decoder.history_rows_primary()?.unwrap_or(0) as usize)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::Size;

    fn feed(engine: &mut Engine, sequence: &mut i64, bytes: &[u8]) -> Result<()> {
        *sequence += 1;
        engine.apply(&Event::Output(bytes.to_vec()))?;
        engine.applied(*sequence, bytes.len())
    }

    fn numbered(from: usize, count: usize) -> Vec<u8> {
        (from..from + count)
            .flat_map(|n| format!("line {n} {}\r\n", "x".repeat(50)).into_bytes())
            .collect()
    }

    /// The number printed on the row at `row`.
    fn number(engine: &mut Engine, row: usize) -> Result<usize> {
        engine.view_row(row);
        let frame = crate::terminal::surface::Frame::capture(engine)?;
        let text: String = frame.cells[0].iter().map(|cell| &cell.text[..]).collect();
        Ok(text.split_whitespace().nth(1).unwrap_or("0").parse()?)
    }

    #[test]
    fn marks_follow_their_rows_while_older_ones_leave() -> Result<()> {
        let mut engine = Engine::new(Size::new(80, 24)?)?;
        engine.set_scrollback_lines(Some(5_000))?;
        let mut sequence = 0;
        assert_eq!(engine.older(), None);
        for step in 0..200 {
            feed(&mut engine, &mut sequence, &numbered(step * 100, 100))?;
        }
        let marks = engine.marks();
        assert!(marks.len() > 10 && marks.len() < 60, "{}", marks.len());
        for mark in &marks {
            assert_eq!(number(&mut engine, mark.row)?, mark.line as usize);
        }
        assert_eq!(engine.older(), marks.first().copied());

        // They survive a snapshot, and a reflow to another width.
        let mut restored = Engine::restore_marked(&engine.snapshot()?, &marks)?;
        assert_eq!(restored.marks(), marks);
        restored.apply(&Event::Resize(Size::new(30, 24)?))?;
        for mark in restored.marks() {
            assert_eq!(number(&mut restored, mark.row)?, mark.line as usize);
        }

        // Erasing the scrollback leaves nothing older.
        feed(&mut engine, &mut sequence, b"\x1b[H\x1b[2J\x1b[3J")?;
        assert_eq!(engine.older(), None);
        for step in 0..100 {
            feed(&mut engine, &mut sequence, &numbered(step * 100, 100))?;
        }
        assert!(engine.older().is_some());
        feed(&mut engine, &mut sequence, b"\x1bc")?;
        assert_eq!(engine.older(), None);
        Ok(())
    }

    #[test]
    fn marks_are_set_behind_a_full_screen_program() -> Result<()> {
        // Entered by either mode, and with a sequence cut off halfway.
        for (enter, leave) in [
            ("\x1b[?1049h", "\x1b[?1049l"),
            ("\x1b[?1047h", "\x1b[?1047l"),
        ] {
            let mut engine = Engine::new(Size::new(80, 24)?)?;
            let mut sequence = 0;
            for step in 0..20 {
                feed(&mut engine, &mut sequence, &numbered(step * 100, 100))?;
            }
            let screen =
                format!("\x1b[31m$ vim{enter}\x1b[5;9H\x1b[1;44mtext\x1b[2;20r\x1b[7;3H\x1b[3");
            feed(&mut engine, &mut sequence, screen.as_bytes())?;
            let marks = engine.marks();
            assert!(marks.len() > 3);
            let mut restored = Engine::restore_marked(&engine.snapshot()?, &marks)?;
            assert_eq!(restored.marks(), marks);
            let tail = |engine: &Engine| -> Result<String> {
                let state = engine.comparison_state()?;
                Ok(String::from_utf8_lossy(&state[state.len().saturating_sub(500)..]).into_owned())
            };
            assert_eq!(tail(&restored)?, tail(&engine)?);
            for engine in [&mut engine, &mut restored] {
                engine.apply(&Event::Output(format!("2mmore{leave}back").into_bytes()))?;
            }
            assert_eq!(tail(&restored)?, tail(&engine)?, "{enter:?}");
            for mark in restored.marks() {
                assert_eq!(number(&mut restored, mark.row)?, mark.line as usize);
            }
        }
        Ok(())
    }

    #[test]
    fn a_keyframe_is_the_state_without_its_scrollback() -> Result<()> {
        let mut engine = Engine::new(Size::new(80, 24)?)?;
        let mut sequence = 0;
        for step in 0..600 {
            feed(&mut engine, &mut sequence, &numbered(step * 100, 100))?;
        }
        feed(
            &mut engine,
            &mut sequence,
            b"\x1b[1;31mred \x1b[?2004h\x1b[3",
        )?;
        let (bytes, mark) = engine.keyframe(sequence)?.unwrap();
        let mut keyed = Engine::restore(&bytes)?;
        assert_eq!(keyed.terminal.scrollback_rows()?, mark.row);
        assert_eq!(number(&mut keyed, mark.row)?, mark.line as usize);
        assert_eq!(mark.line, 60_000 - 23);
        keyed.follow_output();

        // The same mark from inside a full-screen program.
        engine.apply(&Event::Output(b"0m\x1b[?1049h\x1b[Hvim".to_vec()))?;
        let (inside, within) = engine.keyframe(sequence)?.unwrap();
        assert_eq!((within.line, within.row), (mark.line, mark.row));
        let mut inside = Engine::restore(&inside)?;
        assert_eq!(inside.view()?.text, engine.view()?.text);
        inside.apply(&Event::Output(b"\x1b[?1049l".to_vec()))?;
        assert_eq!(number(&mut inside, within.row)?, within.line as usize);
        engine.apply(&Event::Output(b"\x1b[?1049l\x1b[3".to_vec()))?;

        // Both go on alike.
        for engine in [&mut engine, &mut keyed] {
            engine.apply(&Event::Output([b"2mgreen", &numbered(0, 40)[..]].concat()))?;
            engine.follow_output();
        }
        let screen = |engine: &Engine| -> Result<_> {
            let frame = crate::terminal::surface::Frame::capture(engine)?;
            Ok(format!(
                "{:?}{:?}{:?}",
                frame.cells, frame.wraps, frame.cursor
            ))
        };
        assert_eq!(screen(&engine)?, screen(&keyed)?);
        assert_eq!(engine.cursor()?, keyed.cursor()?);
        Ok(())
    }
}
