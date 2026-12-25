//! Rows older than the live engine holds. The core rebuilds them a page at a
//! time from the recording; each page is an engine of its own, and the view
//! moves between them by the lines they share.

use super::{Message, Mirror};
use crate::{
    attach,
    storage::Past,
    terminal::{
        Engine, Event, Size,
        find::{self, Finder, Hit},
        marks::Mark,
    },
};
use anyhow::{Context, Result};
use std::{
    sync::Mutex,
    time::{Duration, Instant},
};

/// Pages kept: the one shown and one to either side.
const HELD: usize = 3;
/// A page is asked for once the view is this near the end of the rows held.
const NEAR: usize = 2_000;
/// How long a refused page is not asked for again.
const RETRY: Duration = Duration::from_secs(5);
/// Pages one move can cross.
const HOPS: usize = 8;

/// A page to ask the core for; see [`crate::storage::past`].
#[derive(Clone, Debug)]
pub(super) struct Ask {
    pub recording: String,
    pub mark: Mark,
    pub line: Option<u64>,
}

impl PartialEq for Ask {
    /// The mark's row changes as rows leave; the mark stays the same.
    fn eq(&self, other: &Self) -> bool {
        let key = |ask: &Self| (ask.mark.sequence, ask.mark.line, ask.line);
        key(self) == key(other) && self.recording == other.recording
    }
}

impl Ask {
    pub fn fetch(&self, root: &std::path::Path, selector: &str) -> Result<Past> {
        attach::past(root, selector, self.recording.clone(), self.mark, self.line)
    }
}

/// What a search found in a page.
struct Hits {
    search: u64,
    cols: u16,
    hits: Vec<Hit>,
}

pub(super) struct Page {
    id: u64,
    pub engine: Engine,
    recording: String,
    /// The mark where newer rows take over; a few more follow it.
    joint: Mark,
    hits: Option<Hits>,
}

impl Page {
    fn new(id: u64, past: Past) -> Result<Self> {
        Ok(Self {
            id,
            engine: Engine::restore_marked(&past.snapshot, &past.marks)?,
            recording: past.recording,
            joint: *past.marks.last().context("a page without marks")?,
            hits: None,
        })
    }

    pub fn covers(&self, line: u64) -> bool {
        line < self.joint.line && self.engine.line_at(0) <= line
    }

    /// Give the page the live engine's size, keeping the top row in place.
    fn fit(&mut self, size: Size, cell: (u32, u32)) -> Result<()> {
        if cell != (0, 0) {
            self.engine.set_cell_pixels(cell.0, cell.1)?;
        }
        if self.engine.size()? != size {
            let (top, _) = self.engine.viewport()?;
            let line = self.engine.line_at(top);
            self.engine.apply(&Event::Resize(size))?;
            self.engine.view_row(self.engine.row_at(line));
        }
        Ok(())
    }

    /// What `finder`, of the search `search`, finds here.
    pub fn hits(&mut self, search: u64, finder: &Mutex<Finder>) -> &[Hit] {
        let cols = self.engine.size().map_or(0, |size| size.cols);
        let known = |found: &Hits| (found.search, found.cols) == (search, cols);
        if !self.hits.as_ref().is_some_and(known) {
            let history = self.engine.history().map_err(|error| error.to_string());
            let hits = history
                .and_then(|history| find::look(finder, &history))
                .unwrap_or_default();
            self.hits = Some(Hits { search, cols, hits });
        }
        self.hits.as_ref().map_or(&[], |found| &found.hits)
    }
}

/// The pages held and the one on its way.
#[derive(Default)]
pub(super) struct Pages {
    held: Vec<Page>,
    shown: Option<u64>,
    made: u64,
    /// The recording the live engine shows.
    live: String,
    asked: Option<Ask>,
    /// The page that came last, until the view had its turn with it.
    answered: Option<Ask>,
    failed: Option<(Ask, String, Instant)>,
    /// Changes whenever another engine is shown; row ids do not carry over.
    pub source: u64,
}

impl Pages {
    pub fn page(&self) -> Option<&Page> {
        let shown = self.shown?;
        self.held.iter().find(|page| page.id == shown)
    }

    pub fn page_mut(&mut self) -> Option<&mut Page> {
        let shown = self.shown?;
        self.held.iter_mut().find(|page| page.id == shown)
    }

    fn get(&mut self, id: u64) -> Option<&mut Page> {
        self.held.iter_mut().find(|page| page.id == id)
    }

    /// The held page with `line` that goes on the furthest after it.
    fn covering(&self, line: u64) -> Option<u64> {
        self.held
            .iter()
            .filter(|page| page.covers(line))
            .max_by_key(|page| page.joint.line)
            .map(|page| page.id)
    }

    pub fn engines(&mut self) -> impl Iterator<Item = &mut Engine> {
        self.held.iter_mut().map(|page| &mut page.engine)
    }
}

/// How asking for a page went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Asked {
    /// It comes, or another one does first.
    Waiting,
    Refused(String),
}

impl Mirror {
    /// The engine whose rows are on screen.
    pub(super) fn shown(&self) -> Option<&Engine> {
        match self.pages.page() {
            Some(page) => Some(&page.engine),
            None => self.replica.engine.as_ref(),
        }
    }

    pub(super) fn shown_mut(&mut self) -> Option<&mut Engine> {
        match self.pages.shown {
            Some(_) => self.pages.page_mut().map(|page| &mut page.engine),
            None => self.replica.engine.as_mut(),
        }
    }

    /// The rows above the live engine's.
    pub(super) fn live_older(&self) -> Option<Ask> {
        Some(Ask {
            mark: self.replica.engine.as_ref()?.older()?,
            recording: self.replica.cursor()?.session_id,
            line: None,
        })
    }

    /// The rows above the shown engine's.
    pub(super) fn older(&self) -> Option<Ask> {
        match self.pages.page() {
            Some(page) => Some(Ask {
                mark: page.engine.older()?,
                recording: page.recording.clone(),
                line: None,
            }),
            None => self.live_older(),
        }
    }

    /// What to ask for to see `line`, the one above the shown engine's rows.
    fn above(&self, line: u64) -> Option<Ask> {
        let mut ask = self.older()?;
        // The page above that mark may be too short to have it.
        if self.pages.answered.as_ref() == Some(&ask) {
            ask.line = Some(line);
        }
        Some(ask)
    }

    /// Put row `row` of a page, or of the live engine, at the top.
    pub(super) fn show(&mut self, page: Option<u64>, row: usize) {
        self.dirty = true;
        if self.pages.shown != page {
            self.pages.shown = page;
            self.pages.source += 1;
            self.pixels.clear();
            if let Err(error) = self.surface.reset() {
                self.fault = Some(format!("Render failed: {error:#}"));
            }
        }
        let live = page.is_none();
        let Some(engine) = self.shown_mut() else {
            return;
        };
        let last = engine
            .scrollbar()
            .map_or(0, |bar| bar.total.saturating_sub(bar.len));
        if live && row as u64 >= last {
            engine.follow_output();
        } else {
            engine.view_row(row);
        }
    }

    /// Show the live screen.
    pub fn follow(&mut self) {
        self.lean = 0.;
        self.show(None, usize::MAX);
    }

    /// Drop pages that no longer lead up to the live rows, such as once a
    /// program erased the scrollback or took over the screen.
    pub(super) fn check_pages(&mut self) {
        if self.pages.held.is_empty() {
            return;
        }
        let live = self.live_older().map(|ask| ask.recording);
        if live.as_deref() == Some(&self.pages.live[..]) {
            if self.pages.shown.is_some()
                && let Err(error) = self.fit_page(self.pages.shown)
            {
                self.fault = Some(format!("Older rows not shown: {error:#}"));
            }
            return;
        }
        if self.pages.shown.is_some() {
            self.follow();
        }
        self.pages.held.clear();
    }

    fn fit_page(&mut self, id: Option<u64>) -> Result<()> {
        let size = match &self.replica.engine {
            Some(engine) => engine.size()?,
            None => return Ok(()),
        };
        let cell = self.cell;
        match id.and_then(|id| self.pages.get(id)) {
            Some(page) => page.fit(size, cell),
            None => Ok(()),
        }
    }

    /// Ask for a page unless one is on its way.
    pub(super) fn ask(&mut self, ask: Ask) -> Asked {
        if self.pages.asked.is_some() {
            return Asked::Waiting;
        }
        if self.pages.answered.as_ref() == Some(&ask) {
            // It came, and did not have the rows.
            let error = "no older rows in the recording".to_owned();
            self.pages.failed = Some((ask.clone(), error, Instant::now()));
        }
        if let Some((failed, error, at)) = &self.pages.failed
            && *failed == ask
            && at.elapsed() < RETRY
        {
            return Asked::Refused(error.clone());
        }
        self.pages.asked = Some(ask.clone());
        let (root, selector) = (self.root.clone(), self.selector.clone());
        let inbox = self.inbox.clone();
        std::thread::spawn(move || {
            let past = ask.fetch(&root, &selector);
            let _ = inbox.send(Message::Past(ask, past));
        });
        Asked::Waiting
    }

    /// Take a page that was asked for.
    pub(super) fn arrived(&mut self, ask: Ask, past: Result<Past>) {
        self.pages.asked = None;
        let kept = past.and_then(|past| self.keep(past));
        match kept {
            Ok(()) => self.pages.answered = Some(ask),
            Err(error) => {
                self.pages.failed = Some((ask, format!("{error:#}"), Instant::now()));
            }
        }
        self.pursue();
        self.prefetch();
        self.pages.answered = None;
        // The view may be able to scroll further now.
        self.dirty = true;
    }

    fn keep(&mut self, past: Past) -> Result<()> {
        let Some(live) = self.live_older() else {
            return Ok(());
        };
        if live.recording != self.pages.live {
            self.pages.held.clear();
            self.pages.live = live.recording;
        }
        self.pages.made += 1;
        let id = self.pages.made;
        let mut page = Page::new(id, past)?;
        if let Some(colors) = &self.colors {
            page.engine.set_default_colors(colors)?;
        }
        self.pages.held.push(page);
        self.fit_page(Some(id))?;
        // The furthest from the view goes.
        let shown = self.shown().map_or(0, |engine| engine.line_at(0));
        while self.pages.held.len() > HELD {
            let far = |page: &Page| page.engine.line_at(0).abs_diff(shown);
            let furthest = (0..self.pages.held.len() - 1)
                .filter(|&at| Some(self.pages.held[at].id) != self.pages.shown)
                .max_by_key(|&at| far(&self.pages.held[at]));
            match furthest {
                Some(at) => drop(self.pages.held.remove(at)),
                None => break,
            }
        }
        Ok(())
    }

    /// Have the rows to either side ready before the view gets there.
    pub(super) fn prefetch(&mut self) {
        let Some((engine, bar)) = self
            .shown()
            .and_then(|engine| Some((engine, engine.scrollbar()?)))
        else {
            return;
        };
        let offset = bar.offset as usize;
        if offset < NEAR
            && let Some(line) = engine.line_at(0).checked_sub(1)
            && self.pages.covering(line).is_none()
            && let Some(above) = self.above(line)
        {
            self.ask(above);
        }
        if let Some(page) = self.pages.page()
            && page.engine.row_at(page.joint.line) < offset + NEAR
            && let Some(live) = &self.replica.engine
        {
            let line = page.joint.line;
            if live.line_at(0) > line
                && self.pages.covering(line).is_none()
                && let Some(newer) = self.live_older()
            {
                self.ask(Ask {
                    line: Some(line),
                    ..newer
                });
            }
        }
    }

    /// Show the same rows in the page above; the view is at row 0.
    fn enter_older(&mut self) -> bool {
        let Some(line) = self
            .shown()
            .and_then(|engine| engine.line_at(0).checked_sub(1))
        else {
            return false;
        };
        let Some(above) = self.above(line) else {
            return false;
        };
        let Some(id) = self.pages.covering(line) else {
            if let Asked::Refused(error) = self.ask(above) {
                self.report(Some(format!("Older rows not shown: {error}")));
            }
            return false;
        };
        let row = self.row_in(0, Some(id));
        let entered = row.is_some_and(|row| row > 0);
        if entered {
            self.show(Some(id), row.unwrap_or(0));
        }
        entered
    }

    /// Show the rows from row `top` on in the page below, or live again.
    fn enter_newer(&mut self, top: usize) -> bool {
        let (Some(page), Some(live)) = (self.pages.page(), &self.replica.engine) else {
            return false;
        };
        let (line, joint) = (page.engine.line_at(top), page.joint.line);
        let next = if live.line_at(0) <= line {
            None
        } else {
            let newer = self.pages.covering(line).filter(|&id| {
                self.pages
                    .held
                    .iter()
                    .any(|p| p.id == id && p.joint.line > joint)
            });
            match (newer, self.live_older()) {
                (Some(id), _) => Some(id),
                (None, Some(older)) => {
                    let line = Some(line);
                    if let Asked::Refused(error) = self.ask(Ask { line, ..older }) {
                        self.report(Some(format!("Newer rows not shown: {error}")));
                    }
                    return false;
                }
                (None, None) => return false,
            }
        };
        let Some(row) = self.row_in(top, next) else {
            return false;
        };
        // A view between two rows also needs the one above.
        if row == 0 && self.lean > 0. {
            return false;
        }
        self.show(next, row);
        true
    }

    /// The shown engine's row `row` in a page, or in the live engine.
    fn row_in(&mut self, row: usize, page: Option<u64>) -> Option<usize> {
        self.fit_page(page).ok()?;
        let other = match page {
            Some(id) => &self.pages.held.iter().find(|page| page.id == id)?.engine,
            None => self.replica.engine.as_ref()?,
        };
        Some(self.shown()?.row_in(row, other))
    }

    /// Change engines if the view is about to leave the shown one's rows by
    /// moving `rows`. Returns the rows left to move from there.
    pub(super) fn cross(&mut self, mut rows: f64) -> f64 {
        for _ in 0..HOPS {
            let Some(bar) = self.shown().and_then(Engine::scrollbar) else {
                break;
            };
            let at = bar.offset as f64 - self.lean;
            let last = bar.total.saturating_sub(bar.len);
            if at + rows < 0. {
                let lean = std::mem::take(&mut self.lean);
                if !self.enter_older() {
                    self.lean = lean;
                    break;
                }
                rows += at;
            } else if rows > 0.
                && let Some(page) = self.pages.page()
            {
                let past_end = at + rows > last as f64;
                let past_joint = bar.offset as usize >= page.engine.row_at(page.joint.line);
                if past_joint && self.enter_newer(bar.offset as usize) {
                    continue;
                }
                if !past_end {
                    break;
                }
                let lean = std::mem::take(&mut self.lean);
                if !self.enter_newer(last as usize) {
                    self.lean = lean;
                    break;
                }
                rows -= last as f64 - at;
            } else {
                break;
            }
        }
        rows
    }

    /// The scrollbar over the whole session, in lines.
    pub(super) fn whole_scrollbar(&self) -> Option<ghostty_vt::terminal::Scrollbar> {
        let live = self.replica.engine.as_ref()?;
        let mut bar = live.scrollbar()?;
        if live.older().is_some() {
            let base = live.line_at(0);
            bar.total += base;
            bar.offset += base;
        }
        if let Some(page) = self.pages.page() {
            let (top, _) = page.engine.viewport().ok()?;
            bar.offset = page.engine.line_at(top);
        }
        Some(bar)
    }

    /// Show the held page with `line`; `row` picks what must be on screen,
    /// from the page and the row the line is on.
    pub(super) fn reveal(
        &mut self,
        line: u64,
        row: impl FnOnce(&mut Page, usize) -> usize,
    ) -> bool {
        let Some(id) = self.pages.covering(line) else {
            return false;
        };
        if let Err(error) = self.fit_page(Some(id)) {
            self.report(Some(format!("Older rows not shown: {error:#}")));
            return true;
        }
        let shown = self.pages.shown == Some(id);
        let Some(page) = self.pages.get(id) else {
            return false;
        };
        let at = page.engine.row_at(line);
        let row = row(page, at);
        let (top, len) = page.engine.viewport().unwrap_or((0, 0));
        if !shown || row < top || row >= top + len {
            self.lean = 0.;
            self.show(Some(id), row.saturating_sub(len / 3));
        }
        self.dirty = true;
        true
    }
}
