//! Find in rows older than the live engine holds. A thread walks the pages of
//! the recording from the newest to the first and reports the lines with
//! matches; the matches themselves are found again in the page on screen.

use super::{
    Message, Mirror,
    past::{Ask, Asked},
};
use crate::terminal::{
    Engine, Event, Size,
    find::{self, Finder, Found, Hit, LIMIT, Search},
};
use anyhow::{Result, ensure};
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

/// Rows that left the live engine are searched this often while more come.
const GAP: Duration = Duration::from_secs(2);
/// After a reflow, the line of the oldest row held is known to this many.
const UNSURE: u64 = 1_000;

/// News from the walk through the older pages.
pub(super) enum Walk {
    /// The line of each match in a page, oldest first.
    Hits(Vec<u64>),
    Done(Option<String>),
}

/// The part of a search that covers rows out of memory.
pub(super) struct Older {
    id: u64,
    finder: Arc<Mutex<Finder>>,
    stop: Arc<AtomicBool>,
    cols: u16,
    /// Where each match is, oldest first.
    lines: Vec<u64>,
    /// Matches of this walk go in before those of earlier ones.
    at: usize,
    /// Lines before this one are searched, or about to be.
    border: u64,
    walking: bool,
    walked: Instant,
    pub current: Option<usize>,
    /// The match to show once its page is here.
    jump: bool,
    /// Select the newest match up to this line once it is found.
    aim: Option<u64>,
}

impl Drop for Older {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

struct Walker {
    id: u64,
    root: PathBuf,
    selector: String,
    finder: Arc<Mutex<Finder>>,
    stop: Arc<AtomicBool>,
    size: Size,
    ask: Ask,
    /// The lines to search: from `lo` to before `hi`.
    lo: u64,
    hi: u64,
    budget: usize,
}

impl Walker {
    fn run(mut self, mut report: impl FnMut(Message) -> bool) {
        let id = self.id;
        let result = self.walk(&mut |walk| report(Message::Walk(id, walk)));
        let error = result.err().map(|error| format!("{error:#}"));
        report(Message::Walk(id, Walk::Done(error)));
    }

    fn walk(&mut self, report: &mut dyn FnMut(Walk) -> bool) -> Result<()> {
        while !self.stop.load(Ordering::Relaxed) {
            let past = self.ask.fetch(&self.root, &self.selector)?;
            let mut engine = Engine::restore_marked(&past.snapshot, &past.marks)?;
            engine.apply(&Event::Resize(self.size))?;
            let base = engine.marks().first().map_or(0, |mark| mark.line);
            ensure!(base < self.ask.mark.line, "no older rows in the recording");
            let from = base.max(self.lo).min(self.hi);
            let mut lines = self.search(&engine, from).map_err(anyhow::Error::msg)?;
            lines.drain(..lines.len().saturating_sub(self.budget));
            self.budget -= lines.len();
            let more = report(Walk::Hits(lines));
            let Some(mark) = engine.older() else {
                return Ok(());
            };
            if !more || from == self.lo || self.budget == 0 {
                return Ok(());
            }
            self.ask = Ask {
                recording: past.recording,
                mark,
                line: None,
            };
            self.hi = from;
        }
        Ok(())
    }

    fn search(&self, engine: &Engine, from: u64) -> Result<Vec<u64>, String> {
        let history = engine.history().map_err(|error| error.to_string())?;
        let hits = find::look(&self.finder, &history)?;
        let rows = engine.lines();
        let rows_in = rows.row_at(from)..rows.row_at(self.hi);
        Ok(hits
            .iter()
            .filter(|hit| rows_in.contains(&hit.from.0))
            .map(|hit| rows.line_at(hit.from.0))
            .collect())
    }
}

/// Which of a page's hits is match `index` of `lines`: the same line and the
/// same place among the matches there, or else the nearest.
fn hit_of(engine: &Engine, hits: &[Hit], lines: &[u64], index: usize) -> Option<usize> {
    let line = *lines.get(index)?;
    let nth = index - lines.partition_point(|&at| at < line);
    let rows = engine.lines();
    let row = rows.row_at(line);
    let first = hits.partition_point(|hit| hit.from.0 < row);
    let same = hits[first..]
        .iter()
        .take_while(|hit| rows.line_at(hit.from.0) == line)
        .count();
    if nth < same {
        return Some(first + nth);
    }
    (0..hits.len()).min_by_key(|&at| hits[at].from.0.abs_diff(row))
}

impl Mirror {
    /// Start a search from what is on screen.
    pub(super) fn start_find(&mut self, finder: Option<Finder>, generation: u64) {
        self.older = None;
        self.aim = None;
        self.search = finder.map(|finder| Search::new(finder, generation));
        if let (Some(search), Some(page)) = (&mut self.search, self.pages.page())
            && let Ok((top, len)) = page.engine.viewport()
        {
            search.unselect();
            self.aim = Some(page.engine.line_at(top + len));
        }
        self.dirty = true;
    }

    /// Search the rows the live engine does not hold, and the ones that left
    /// it since.
    pub(super) fn find_older(&mut self) {
        let (Some(search), Some(engine)) = (&self.search, &self.replica.engine) else {
            self.older = None;
            return;
        };
        let (Some(ask), Ok(size)) = (self.live_older(), engine.size()) else {
            self.older = None;
            return;
        };
        let base = engine.line_at(0);
        let lo = match &self.older {
            Some(older) if older.cols == size.cols && older.border <= base + UNSURE => {
                if older.walking || base <= older.border || older.walked.elapsed() < GAP {
                    return;
                }
                older.border
            }
            _ => 0,
        };
        let found = if lo == 0 {
            0
        } else {
            self.older.as_ref().map_or(0, |older| older.lines.len())
        };
        let budget = LIMIT.saturating_sub(search.count() + found);
        if budget == 0 {
            return;
        }
        let finder = search.finder();
        if lo == 0 {
            // Nothing in memory: the newest older match is selected instead.
            let none = search.empty().then_some(u64::MAX);
            self.walks += 1;
            self.older = Some(Older {
                id: self.walks,
                finder: Arc::clone(&finder),
                stop: Arc::default(),
                cols: size.cols,
                lines: Vec::new(),
                at: 0,
                border: base,
                walking: true,
                walked: Instant::now(),
                current: None,
                jump: false,
                aim: self.aim.take().or(none),
            });
        }
        let Some(older) = &mut self.older else {
            return;
        };
        (older.border, older.at, older.walking) = (base, older.lines.len(), true);
        let walker = Walker {
            id: older.id,
            root: self.root.clone(),
            selector: self.selector.clone(),
            finder,
            stop: Arc::clone(&older.stop),
            size,
            ask,
            lo,
            hi: base,
            budget,
        };
        let inbox = self.inbox.clone();
        std::thread::spawn(move || walker.run(|message| inbox.send(message).is_ok()));
    }

    /// Take news from a walk.
    pub(super) fn walked(&mut self, id: u64, walk: Walk) {
        let Some(older) = self.older.as_mut().filter(|older| older.id == id) else {
            return;
        };
        self.dirty = true;
        match walk {
            Walk::Hits(lines) => {
                let (at, count) = (older.at, lines.len());
                older.lines.splice(at..at, lines);
                if let Some(current) = older.current.as_mut().filter(|current| **current >= at) {
                    *current += count;
                }
                if let Some(aim) = older.aim
                    && let Some(index) = older
                        .lines
                        .partition_point(|&line| line <= aim)
                        .checked_sub(1)
                {
                    self.select_older(index);
                }
            }
            Walk::Done(error) => {
                older.walking = false;
                older.walked = Instant::now();
                if let Some(error) = error {
                    self.report(Some(format!("Older rows not searched: {error}")));
                }
            }
        }
    }

    fn select_older(&mut self, index: usize) {
        if let Some(older) = &mut self.older {
            (older.current, older.jump, older.aim) = (Some(index), true, None);
        }
        if let Some(search) = &mut self.search {
            search.unselect();
        }
        self.pursue();
    }

    /// Show the selected older match, asking for its page if need be.
    pub(super) fn pursue(&mut self) {
        let Some(older) = self.older.as_ref().filter(|older| older.jump) else {
            return;
        };
        let Some(&line) = older.current.and_then(|index| older.lines.get(index)) else {
            return;
        };
        let (id, finder, index) = (older.id, Arc::clone(&older.finder), older.current);
        let lines = older.lines.clone();
        let held = self.reveal(line, |page, row| {
            let hits = page.hits(id, &finder).to_vec();
            index
                .and_then(|index| hit_of(&page.engine, &hits, &lines, index))
                .map_or(row, |at| hits[at].from.0)
        });
        let asked = match (held, self.live_older()) {
            (true, _) => None,
            (false, Some(older)) => Some(self.ask(Ask {
                line: Some(line),
                ..older
            })),
            (false, None) => return,
        };
        if asked == Some(Asked::Waiting) {
            return;
        }
        if let Some(older) = &mut self.older {
            older.jump = false;
        }
        match asked {
            Some(Asked::Refused(error)) => {
                self.report(Some(format!("Match not shown: {error}")));
            }
            _ => self.prefetch(),
        }
    }

    /// Step to the next match over old and live rows, around both ends.
    pub(super) fn step_find(&mut self, older: bool) {
        let (Some(search), Some(engine)) = (&mut self.search, &mut self.replica.engine) else {
            return;
        };
        search.refresh(engine);
        let before = self.older.as_ref().map_or(0, |older| older.lines.len());
        let count = before + search.count();
        if count == 0 {
            return;
        }
        let selected = self.older.as_ref().and_then(|older| older.current);
        let current = selected.or(search.current().map(|index| before + index));
        let next = match (current, older) {
            (None, _) => count - 1,
            (Some(index), true) => (index + count - 1) % count,
            (Some(index), false) => (index + 1) % count,
        };
        self.dirty = true;
        let Some(live) = next.checked_sub(before) else {
            return self.select_older(next);
        };
        if let Some(older) = &mut self.older {
            (older.current, older.jump, older.aim) = (None, false, None);
        }
        self.lean = 0.;
        if self.pages.page().is_some() {
            self.follow();
        }
        if let (Some(search), Some(engine)) = (&mut self.search, &mut self.replica.engine) {
            search.select(engine, live);
        }
    }

    pub(super) fn found(&mut self) -> Option<Found> {
        let (search, engine) = (self.search.as_ref()?, self.replica.engine.as_ref()?);
        let mut found = search.found(engine);
        let Some(older) = &self.older else {
            if self.pages.page().is_some() {
                found.spans.clear();
            }
            return Some(found);
        };
        found.total = (found.total + older.lines.len()).min(LIMIT);
        found.current = older
            .current
            .or(found.current.map(|index| index + older.lines.len()));
        if let Some(page) = self.pages.page_mut() {
            let hits = page.hits(older.id, &older.finder).to_vec();
            let current = older
                .current
                .filter(|&index| page.covers(older.lines[index]))
                .and_then(|index| hit_of(&page.engine, &hits, &older.lines, index));
            let (top, len) = page.engine.viewport().unwrap_or((0, 0));
            found.spans = find::spans(&hits, current, top, top + len);
        }
        Some(found)
    }
}
