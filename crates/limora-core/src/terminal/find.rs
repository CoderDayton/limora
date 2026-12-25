use super::Engine;
use anyhow::Result;
use ghostty_vt::{
    fmt::{Format, Formatter, FormatterOptions},
    screen::{Screen, TrackedGridRef},
    selection::Selection,
    terminal::{Point, PointCoordinate, PointSpace, ScrollViewport},
};
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const REFRESH: Duration = Duration::from_millis(120);
pub const LIMIT: usize = 10_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Hit {
    pub from: (usize, usize),
    pub to: (usize, usize),
}

impl Hit {
    fn up(self, rows: usize) -> Self {
        let point =
            |(row, col): (usize, usize)| row.checked_sub(rows).map_or((0, 0), |row| (row, col));
        Self {
            from: point(self.from),
            to: point(self.to),
        }
    }

    fn down(self, rows: usize) -> Self {
        Self {
            from: (self.from.0 + rows, self.from.1),
            to: (self.to.0 + rows, self.to.1),
        }
    }
}

pub type Finder = Box<dyn FnMut(&History) -> Result<Vec<Hit>, String> + Send>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub row: usize,
    pub cols: (usize, usize),
    pub current: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Found {
    pub spans: Vec<Span>,
    pub total: usize,
    pub current: Option<usize>,
    pub error: Option<String>,
    pub generation: u64,
}

struct Tail {
    mark: TrackedGridRef,
    row: usize,
    layout: (Screen, u16),
}

impl Tail {
    fn new(engine: &Engine) -> Option<Self> {
        let origin = Point::Active(PointCoordinate { x: 0, y: 0 });
        let mark = engine.terminal.track_grid_ref(origin).ok()?;
        let row = mark.point(PointSpace::Screen).ok()??.y as usize;
        Some(Self {
            mark,
            row,
            layout: engine.layout()?,
        })
    }

    fn resume(&self, engine: &Engine) -> Option<(usize, usize)> {
        if engine.layout()? != self.layout {
            return None;
        }
        let now = self.mark.point(PointSpace::Screen).ok()??.y as usize;
        Some((now, self.row.checked_sub(now)?))
    }
}

pub struct Search {
    /// Shared with the search of older rows, on its own thread.
    finder: Arc<Mutex<Finder>>,
    generation: u64,
    tail: Option<Tail>,
    hits: Vec<Hit>,
    current: Option<usize>,
    error: Option<String>,
    stale: bool,
    searched: Option<Instant>,
    aim: bool,
}

impl Search {
    pub fn new(finder: Finder, generation: u64) -> Self {
        Self {
            finder: Arc::new(Mutex::new(finder)),
            generation,
            tail: None,
            hits: Vec::new(),
            current: None,
            error: None,
            stale: true,
            searched: None,
            aim: true,
        }
    }

    pub(crate) fn finder(&self) -> Arc<Mutex<Finder>> {
        Arc::clone(&self.finder)
    }

    pub(crate) fn count(&self) -> usize {
        self.hits.len()
    }

    pub(crate) fn current(&self) -> Option<usize> {
        self.current
    }

    /// Select none, and none by itself later.
    pub(crate) fn unselect(&mut self) {
        self.current = None;
        self.aim = false;
    }

    /// Whether a search has run and found nothing.
    pub(crate) fn empty(&self) -> bool {
        self.searched.is_some() && self.hits.is_empty() && self.error.is_none()
    }

    pub fn touch(&mut self) {
        self.stale = true;
    }

    pub fn wait(&self) -> Option<Duration> {
        self.stale.then(|| {
            self.searched
                .map_or(Duration::ZERO, |at| REFRESH.saturating_sub(at.elapsed()))
        })
    }

    pub fn refresh(&mut self, engine: &mut Engine) {
        if self.wait() != Some(Duration::ZERO) {
            return;
        }
        self.stale = false;
        self.searched = Some(Instant::now());
        let kept = self.current.and_then(|index| self.hits.get(index).copied());
        let dropped = match self.update(engine) {
            Ok(dropped) => {
                self.error = None;
                dropped
            }
            Err(error) => {
                self.hits.clear();
                self.tail = None;
                self.error = Some(error);
                0
            }
        };
        self.current = kept.and_then(|hit| {
            let hit = hit.up(dropped);
            let last = self.hits.len().checked_sub(1)?;
            Some(
                self.hits
                    .binary_search(&hit)
                    .unwrap_or_else(|at| at.min(last)),
            )
        });
        if self.aim && !self.hits.is_empty() {
            self.aim = false;
            let bottom = engine.viewport().map_or(usize::MAX, |(top, len)| top + len);
            let index = self
                .hits
                .iter()
                .rposition(|hit| hit.from.0 < bottom)
                .unwrap_or(self.hits.len() - 1);
            self.select(engine, index);
        }
    }

    fn update(&mut self, engine: &Engine) -> Result<usize, String> {
        let resume = self.tail.as_ref().and_then(|tail| tail.resume(engine));
        let (from, dropped) = resume.unwrap_or((0, 0));
        let end = from + dropped;
        self.hits
            .retain(|hit| resume.is_some() && hit.from.0 >= dropped && hit.to.0 < end);
        for hit in &mut self.hits {
            *hit = hit.up(dropped);
        }
        let history = engine
            .history_from(from)
            .map_err(|error| error.to_string())?;
        let found = look(&self.finder, &history)?;
        self.hits
            .extend(found.into_iter().map(|hit| hit.down(from)));
        let over = self.hits.len().saturating_sub(LIMIT);
        self.hits.drain(..over);
        self.tail = Tail::new(engine);
        Ok(dropped)
    }

    pub fn step(&mut self, engine: &mut Engine, older: bool) {
        let count = self.hits.len();
        if count == 0 {
            return;
        }
        let index = match (self.current, older) {
            (None, _) => count - 1,
            (Some(index), true) => (index + count - 1) % count,
            (Some(index), false) => (index + 1) % count,
        };
        self.select(engine, index);
    }

    pub(crate) fn select(&mut self, engine: &mut Engine, index: usize) {
        self.current = Some(index);
        let hit = self.hits[index];
        let Ok((top, len)) = engine.viewport() else {
            return;
        };
        if hit.from.0 < top || hit.to.0 >= top + len {
            engine.view_row(hit.from.0.saturating_sub(len / 3));
        }
    }

    pub fn found(&self, engine: &Engine) -> Found {
        let (top, len) = engine.viewport().unwrap_or((0, 0));
        let bottom = top + len;
        Found {
            spans: spans(&self.hits, self.current, top, bottom),
            total: self.hits.len(),
            current: self.current,
            error: self.error.clone(),
            generation: self.generation,
        }
    }
}

pub(crate) fn look(finder: &Mutex<Finder>, history: &History) -> Result<Vec<Hit>, String> {
    let mut finder = finder.lock().unwrap_or_else(|broken| broken.into_inner());
    (*finder)(history)
}

/// The parts of `hits` on the rows from `top` to before `bottom`.
pub(crate) fn spans(hits: &[Hit], current: Option<usize>, top: usize, bottom: usize) -> Vec<Span> {
    let first = hits.partition_point(|hit| hit.to.0 < top);
    let mut spans = Vec::new();
    for (index, hit) in hits.iter().enumerate().skip(first) {
        if hit.from.0 >= bottom {
            break;
        }
        let current = current == Some(index);
        for row in hit.from.0.max(top)..=hit.to.0.min(bottom - 1) {
            let start = if row == hit.from.0 { hit.from.1 } else { 0 };
            let end = if row == hit.to.0 {
                hit.to.1
            } else {
                usize::MAX
            };
            spans.push(Span {
                row: row - top,
                cols: (start, end),
                current,
            });
        }
    }
    spans
}

pub struct History {
    pub text: String,
    starts: Vec<usize>,
}

impl History {
    fn new(text: String) -> Self {
        let starts = std::iter::once(0)
            .chain(text.match_indices('\n').map(|(at, _)| at + 1))
            .collect();
        Self { text, starts }
    }

    pub fn rows(&self) -> usize {
        self.starts.len()
    }

    pub fn row_of(&self, byte: usize) -> usize {
        self.starts.partition_point(|&start| start <= byte) - 1
    }

    pub fn start(&self, row: usize) -> usize {
        self.starts[row]
    }
}

impl Engine {
    pub fn history(&self) -> Result<History> {
        self.history_from(0)
    }

    fn history_from(&self, row: usize) -> Result<History> {
        let options = FormatterOptions::new()
            .with_format(Format::Plain)
            .with_unwrap(false)
            .with_trim(true);
        let total = self.terminal.total_rows()?;
        let bytes = if row == 0 {
            Formatter::new(&self.terminal, options)?.format_alloc()?
        } else if row < total {
            let at = |x, y: usize| {
                let y = u32::try_from(y)?;
                Ok::<_, anyhow::Error>(
                    self.terminal
                        .grid_ref(Point::Screen(PointCoordinate { x, y }))?,
                )
            };
            let cols = self.terminal.cols()?;
            let selection = Selection::new(at(0, row)?, at(cols - 1, total - 1)?, false);
            Formatter::new(&self.terminal, options.with_selection(&selection))?.format_alloc()?
        } else {
            return Ok(History::new(String::new()));
        };
        Ok(History::new(String::from_utf8_lossy(&bytes).into_owned()))
    }

    fn layout(&self) -> Option<(Screen, u16)> {
        Some((
            self.terminal.active_screen().ok()?,
            self.terminal.cols().ok()?,
        ))
    }

    pub fn viewport(&self) -> Result<(usize, usize)> {
        let bar = self.terminal.scrollbar()?;
        Ok((bar.offset as usize, bar.len as usize))
    }

    pub fn view_row(&mut self, row: usize) {
        self.terminal.scroll_viewport(ScrollViewport::Row(row));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::{Event, Size};

    fn every(word: &'static str) -> Finder {
        Box::new(move |history: &History| {
            Ok(history
                .text
                .match_indices(word)
                .map(|(at, _)| {
                    let row = history.row_of(at);
                    let col = at - history.start(row);
                    Hit {
                        from: (row, col),
                        to: (row, col + word.len()),
                    }
                })
                .collect())
        })
    }

    fn scrolled(lines: usize) -> Result<Engine> {
        let mut engine = Engine::new(Size::new(20, 3)?)?;
        print(&mut engine, 0..lines, true)?;
        Ok(engine)
    }

    fn print(engine: &mut Engine, lines: std::ops::Range<usize>, first: bool) -> Result<()> {
        let text: Vec<String> = lines.map(|line| format!("line {line} hit")).collect();
        let lead = if first { "" } else { "\r\n" };
        engine.apply(&Event::Output(
            format!("{lead}{}", text.join("\r\n")).into_bytes(),
        ))
    }

    fn again(search: &mut Search, engine: &mut Engine) {
        search.touch();
        search.searched = None;
        search.refresh(engine);
    }

    fn line_of(engine: &Engine, hit: Hit) -> Result<String> {
        let history = engine.history()?;
        Ok(history
            .text
            .split('\n')
            .nth(hit.from.0)
            .unwrap_or_default()
            .to_owned())
    }

    #[test]
    fn the_tail_of_the_history_starts_at_any_row() -> Result<()> {
        let mut engine = Engine::new(Size::new(10, 3)?)?;
        engine.apply(&Event::Output(b"a\r\n\r\nc\r\nd\r\n\r\nf\r\ng".to_vec()))?;
        let full = engine.history()?;
        let lines: Vec<&str> = full.text.split('\n').collect();
        for row in 0..lines.len() {
            let tail = engine.history_from(row)?;
            assert_eq!(
                tail.text.split('\n').collect::<Vec<_>>(),
                lines[row..],
                "row {row}"
            );
        }
        assert_eq!(engine.history_from(lines.len())?.text, "");
        Ok(())
    }

    #[test]
    fn new_output_searches_only_the_screen_and_the_new_rows() -> Result<()> {
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut finder = every("hit");
        let rows = seen.clone();
        let counting: Finder = Box::new(move |history: &History| {
            rows.lock().unwrap().push(history.rows());
            finder(history)
        });
        let mut engine = scrolled(50)?;
        let mut search = Search::new(counting, 0);
        search.refresh(&mut engine);
        print(&mut engine, 50..52, false)?;
        again(&mut search, &mut engine);
        assert!(seen.lock().unwrap()[1] <= 5, "{:?}", seen.lock().unwrap());
        let mut full = Search::new(every("hit"), 0);
        full.refresh(&mut engine);
        assert_eq!(search.hits, full.hits);
        assert_eq!(search.hits.len(), 52);
        Ok(())
    }

    #[test]
    fn the_selected_hit_stays_on_its_text_when_old_rows_drop() -> Result<()> {
        let mut engine = Engine::new(Size::new(20, 3)?)?;
        engine.set_scrollback_lines(Some(10_000))?;
        print(&mut engine, 0..1, true)?;
        let mut printed = 1;
        let mut until_drop = |engine: &mut Engine| -> Result<()> {
            let before = line_of(engine, Hit::default())?;
            while line_of(engine, Hit::default())? == before {
                anyhow::ensure!(printed < 200_000, "rows never dropped");
                print(engine, printed..printed + 100, false)?;
                printed += 100;
            }
            Ok(())
        };
        until_drop(&mut engine)?;
        let mut search = Search::new(every("hit"), 0);
        search.refresh(&mut engine);
        search.step(&mut engine, true);
        let chosen = line_of(&engine, search.hits[search.current.unwrap()])?;
        until_drop(&mut engine)?;
        again(&mut search, &mut engine);
        let current = search.hits[search.current.unwrap()];
        assert_eq!(line_of(&engine, current)?, chosen);
        let mut full = Search::new(every("hit"), 0);
        full.refresh(&mut engine);
        assert_eq!(search.hits, full.hits);
        Ok(())
    }

    #[test]
    fn a_resize_searches_everything_again() -> Result<()> {
        let mut engine = scrolled(12)?;
        let mut search = Search::new(every("hit"), 0);
        search.refresh(&mut engine);
        engine.apply(&Event::Resize(Size::new(6, 3)?))?;
        again(&mut search, &mut engine);
        let mut full = Search::new(every("hit"), 0);
        full.refresh(&mut engine);
        assert_eq!(search.hits, full.hits);
        Ok(())
    }

    #[test]
    fn results_carry_the_search_they_belong_to() -> Result<()> {
        let mut engine = scrolled(3)?;
        let mut search = Search::new(every("hit"), 7);
        search.refresh(&mut engine);
        assert_eq!(search.found(&engine).generation, 7);
        Ok(())
    }

    #[test]
    fn a_new_search_selects_the_newest_hit_in_view_and_steps_up_through_history() -> Result<()> {
        let mut engine = scrolled(10)?;
        let mut search = Search::new(every("hit"), 0);
        search.refresh(&mut engine);
        let found = search.found(&engine);
        assert_eq!((found.total, found.current), (10, Some(9)));
        assert_eq!(
            found.spans,
            [7, 8, 9]
                .map(|line| Span {
                    row: line - 7,
                    cols: (7, 10),
                    current: line == 9,
                })
                .to_vec()
        );
        for _ in 0..5 {
            search.step(&mut engine, true);
        }
        assert_eq!(search.found(&engine).current, Some(4));
        let (top, len) = engine.viewport()?;
        assert!((top..top + len).contains(&4));
        search.step(&mut engine, false);
        assert_eq!(search.found(&engine).current, Some(5));
        Ok(())
    }

    #[test]
    fn stepping_wraps_around_both_ends() -> Result<()> {
        let mut engine = scrolled(4)?;
        let mut search = Search::new(every("hit"), 0);
        search.refresh(&mut engine);
        search.step(&mut engine, false);
        assert_eq!(search.found(&engine).current, Some(0));
        search.step(&mut engine, true);
        assert_eq!(search.found(&engine).current, Some(3));
        Ok(())
    }

    #[test]
    fn new_output_is_searched_again_and_keeps_the_selected_hit() -> Result<()> {
        let mut engine = scrolled(6)?;
        let mut search = Search::new(every("hit"), 0);
        search.refresh(&mut engine);
        search.step(&mut engine, true);
        engine.apply(&Event::Output(b"\r\nmore hit".to_vec()))?;
        again(&mut search, &mut engine);
        let found = search.found(&engine);
        assert_eq!((found.total, found.current), (7, Some(4)));
        Ok(())
    }

    #[test]
    fn a_finder_error_is_shown_with_no_hits() -> Result<()> {
        let mut engine = scrolled(3)?;
        let mut search = Search::new(Box::new(|_: &History| Err("bad pattern".into())), 0);
        search.refresh(&mut engine);
        let found = search.found(&engine);
        assert_eq!(found.total, 0);
        assert_eq!(found.error.as_deref(), Some("bad pattern"));
        Ok(())
    }

    #[test]
    fn history_has_a_line_per_row_from_the_oldest() -> Result<()> {
        let mut engine = Engine::new(Size::new(10, 3)?)?;
        engine.apply(&Event::Output(
            b"one\r\n\r\nthree\r\nfour\r\nfive\r\nsix".to_vec(),
        ))?;
        let history = engine.history()?;
        let lines: Vec<&str> = history.text.split('\n').collect();
        assert_eq!(lines, ["one", "", "three", "four", "five", "six"]);
        assert_eq!(history.rows(), 6);
        assert_eq!(history.row_of(history.text.find("four").unwrap()), 3);
        assert_eq!(engine.viewport()?, (3, 3));
        engine.view_row(1);
        assert_eq!(engine.viewport()?, (1, 3));
        Ok(())
    }
}
