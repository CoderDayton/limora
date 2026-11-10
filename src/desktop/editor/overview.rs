//! The minimap and scrollbar at the editor's right edge: where they sit, and
//! how a drag on either moves the text.

/// The minimap's width, the scrollbar's grab width, and the width its thumb
/// shows at rest and while hovered or dragged, in pixels.
pub(crate) const MINIMAP_WIDTH: f32 = 96.;
pub(crate) const SCROLLBAR_WIDTH: f32 = 14.;
pub(crate) const THUMB_REST: f32 = 6.;
pub(crate) const THUMB_ACTIVE: f32 = 10.;
/// A minimap line's height and a character's width.
pub(crate) const MINI_ROW: f32 = 3.;
pub(crate) const MINI_CHAR: f32 = 1.25;
/// Text narrower than this hides the minimap.
pub(crate) const MINIMAP_MIN_TEXT: f32 = 480.;
const MIN_THUMB: f32 = 24.;

use super::core::syntax::{Run, Token};
use std::{collections::HashMap, sync::Arc};

/// A run of visible characters on one minimap line, in character columns,
/// of one token's colour (`None` while the line is not coloured yet).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Block {
    pub start: usize,
    pub length: usize,
    pub token: Option<Token>,
}

pub(crate) type Blocks = Arc<[Block]>;

/// A line as blocks, up to `columns` wide. Tabs span to the next multiple
/// of `tab`; blanks leave gaps. One pass over the sorted `runs`.
pub(crate) fn blocks(
    line: impl Iterator<Item = char>,
    runs: Option<&[Run]>,
    tab: usize,
    columns: usize,
) -> Blocks {
    let mut blocks: Vec<Block> = Vec::new();
    let (mut column, mut byte, mut next) = (0, 0, 0);
    for ch in line {
        if column >= columns || ch == '\n' || ch == '\r' {
            break;
        }
        let width = if ch == '\t' { tab - column % tab } else { 1 };
        if !ch.is_whitespace() {
            let token = runs.and_then(|runs| {
                while runs.get(next).is_some_and(|run| run.bytes.end <= byte) {
                    next += 1;
                }
                runs.get(next)
                    .filter(|run| run.bytes.contains(&byte))
                    .map(|run| run.token)
            });
            match blocks.last_mut() {
                Some(last) if last.start + last.length == column && last.token == token => {
                    last.length += width;
                }
                _ => blocks.push(Block {
                    start: column,
                    length: width,
                    token,
                }),
            }
        }
        column += width;
        byte += ch.len_utf8();
    }
    blocks.into()
}

/// The minimap's lines already turned into blocks. Colours that were not
/// ready are not kept, so the line is redone once they are.
#[derive(Default)]
pub(crate) struct MinimapCache {
    key: (u64, usize),
    rows: HashMap<usize, Blocks>,
}

const CACHED_ROWS: usize = 4096;

impl MinimapCache {
    /// Row `row`'s blocks at text `revision` and `tab` width; `make` builds
    /// them and says whether the colours it used are final.
    pub fn row(
        &mut self,
        key: (u64, usize),
        row: usize,
        make: impl FnOnce() -> (Blocks, bool),
    ) -> Blocks {
        if self.key != key || self.rows.len() > CACHED_ROWS {
            self.rows.clear();
            self.key = key;
        }
        if let Some(blocks) = self.rows.get(&row) {
            return blocks.clone();
        }
        let (blocks, settled) = make();
        if settled {
            self.rows.insert(row, blocks.clone());
        }
        blocks
    }
}

/// Where the minimap and scrollbar sat last frame, for clicks and drags.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Layout {
    pub extent: Extent,
    pub minimap: Option<gpui::Bounds<gpui::Pixels>>,
    pub scrollbar: gpui::Bounds<gpui::Pixels>,
}

impl Layout {
    /// The strip at the right edge both take.
    pub fn contains(&self, at: gpui::Point<gpui::Pixels>) -> bool {
        self.scrollbar.contains(&at) || self.minimap.is_some_and(|m| m.contains(&at))
    }
}

/// A drag on the scrollbar thumb or the minimap slider: where the pointer
/// went down and the scroll then.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Drag {
    Thumb { y: f32, from: f32 },
    Slider { y: f32, from: f32 },
}

/// The text's scroll range and the view onto it, in pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Extent {
    pub rows: usize,
    pub row_height: f32,
    pub viewport: f32,
    pub scroll: f32,
}

impl Extent {
    /// The furthest the text scrolls: the last line may rise to the top
    /// less one row.
    pub fn max_scroll(&self) -> f32 {
        (self.rows as f32 * self.row_height - self.viewport + self.row_height).max(0.)
    }

    fn progress(&self) -> f32 {
        let max = self.max_scroll();
        if max <= 0. {
            0.
        } else {
            (self.scroll / max).clamp(0., 1.)
        }
    }

    /// The scrollbar thumb's top and length, `None` when everything fits.
    pub fn thumb(&self) -> Option<(f32, f32)> {
        let max = self.max_scroll();
        if max <= 0. || self.viewport <= 0. {
            return None;
        }
        let content = max + self.viewport;
        let length = (self.viewport / content * self.viewport)
            .max(MIN_THUMB)
            .min(self.viewport);
        Some((self.progress() * (self.viewport - length), length))
    }

    /// The scroll after the thumb, grabbed at `scroll`, moves `dy`.
    pub fn thumb_drag(&self, from: f32, dy: f32) -> f32 {
        let Some((_, length)) = self.thumb() else {
            return 0.;
        };
        let track = (self.viewport - length).max(1.);
        (from + dy * self.max_scroll() / track).clamp(0., self.max_scroll())
    }

    /// The scroll that centres the thumb on `y`, a click on the track.
    pub fn thumb_jump(&self, y: f32) -> f32 {
        let Some((_, length)) = self.thumb() else {
            return 0.;
        };
        let track = (self.viewport - length).max(1.);
        ((y - length / 2.) / track * self.max_scroll()).clamp(0., self.max_scroll())
    }

    /// How far the minimap is scrolled: it follows the text when its lines
    /// are taller than the view.
    pub fn minimap_offset(&self) -> f32 {
        let content = self.rows as f32 * MINI_ROW;
        (content - self.viewport).max(0.) * self.progress()
    }

    /// The box over the minimap marking the lines on screen: top and length.
    pub fn slider(&self) -> (f32, f32) {
        let top = self.scroll / self.row_height * MINI_ROW - self.minimap_offset();
        (top, self.viewport / self.row_height * MINI_ROW)
    }

    /// How far the slider moves per pixel of scroll: the minimap scrolls
    /// too, so it is less than the minimap's scale.
    fn slider_rate(&self) -> f32 {
        let max = self.max_scroll().max(1.);
        let content = self.rows as f32 * MINI_ROW;
        let rate = MINI_ROW / self.row_height - (content - self.viewport).max(0.) / max;
        if rate > 1e-4 {
            rate
        } else {
            self.viewport / max
        }
    }

    /// The scroll after the slider, grabbed at `from`, moves `dy`.
    pub fn slider_drag(&self, from: f32, dy: f32) -> f32 {
        (from + dy / self.slider_rate()).clamp(0., self.max_scroll())
    }

    /// The scroll that puts the slider's middle at `y`, a minimap click.
    pub fn minimap_jump(&self, y: f32) -> f32 {
        let (_, length) = self.slider();
        ((y - length / 2.) / self.slider_rate()).clamp(0., self.max_scroll())
    }

    /// The text rows the minimap shows.
    pub fn minimap_rows(&self) -> std::ops::Range<usize> {
        let first = (self.minimap_offset() / MINI_ROW).floor() as usize;
        let count = (self.viewport / MINI_ROW).ceil() as usize + 1;
        first.min(self.rows)..(first + count).min(self.rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn extent(rows: usize, scroll: f32) -> Extent {
        Extent {
            rows,
            row_height: 20.,
            viewport: 600.,
            scroll,
        }
    }

    #[test]
    fn short_text_has_no_thumb_and_an_unscrolled_minimap() {
        let short = extent(10, 0.);
        assert_eq!(short.thumb(), None);
        assert_eq!(short.minimap_offset(), 0.);
        assert_eq!(short.minimap_rows(), 0..10);
    }

    #[test]
    fn the_thumb_spans_the_track_and_drags_back_to_where_it_went() {
        let top = extent(1000, 0.);
        let (y, length) = top.thumb().unwrap();
        assert_eq!(y, 0.);
        assert!(length >= MIN_THUMB);
        let max = top.max_scroll();
        let bottom = extent(1000, max);
        let (y, length) = bottom.thumb().unwrap();
        assert!((y + length - 600.).abs() < 0.01);
        // Dragging the whole track scrolls the whole text.
        assert!((top.thumb_drag(0., 600. - length) - max).abs() < 0.01);
        assert_eq!(top.thumb_drag(0., -50.), 0.);
        assert_eq!(top.thumb_drag(0., 10_000.), max);
        // A click centres the thumb.
        let middle = top.thumb_jump(300.);
        let (y, length) = extent(1000, middle).thumb().unwrap();
        assert!((y + length / 2. - 300.).abs() < 0.5);
    }

    #[test]
    fn the_slider_follows_the_scroll_and_drags_it_back() {
        for rows in [100, 5000] {
            let at = extent(rows, 0.);
            let max = at.max_scroll();
            let (top, _) = at.slider();
            assert_eq!(top, 0.);
            // Wherever it is grabbed, moving the slider by `d` moves it by `d`.
            for from in [0., max / 3.] {
                let scroll = at.slider_drag(from, 40.);
                let before = extent(rows, from).slider().0;
                let after = extent(rows, scroll).slider().0;
                assert!(
                    (after - before - 40.).abs() < 0.5,
                    "{rows} rows from {from}"
                );
            }
        }
        // A long text scrolls the minimap so the slider stays in view.
        let end = extent(5000, extent(5000, 0.).max_scroll());
        let (top, length) = end.slider();
        assert!(top >= 0. && top + length <= 600. + MINI_ROW);
    }

    fn run(start: usize, end: usize, token: Token) -> Run {
        Run {
            bytes: start..end,
            token,
        }
    }

    #[test]
    fn blocks_follow_runs_gaps_and_tabs() {
        let runs = [run(0, 2, Token::Keyword), run(3, 6, Token::String)];
        let line = "fn \"ab\"\n";
        let got = blocks(line.chars(), Some(&runs), 4, 40);
        let want = [
            Block {
                start: 0,
                length: 2,
                token: Some(Token::Keyword),
            },
            Block {
                start: 3,
                length: 3,
                token: Some(Token::String),
            },
            Block {
                start: 6,
                length: 1,
                token: None,
            },
        ];
        assert_eq!(&*got, want);
        // A tab spans to the next stop; the line stops at the column limit.
        let tabbed = blocks("\tx".chars(), None, 4, 40);
        assert_eq!(tabbed[0].start, 4);
        assert!(
            blocks("abcdefgh".chars(), None, 4, 3)
                .iter()
                .all(|b| b.start + b.length <= 3)
        );
    }

    #[test]
    fn the_cache_keeps_settled_rows_until_the_text_changes() {
        let mut cache = MinimapCache::default();
        let built = std::cell::Cell::new(0);
        let make = |settled| {
            built.set(built.get() + 1);
            (blocks("a".chars(), None, 4, 8), settled)
        };
        cache.row((1, 4), 0, || make(true));
        cache.row((1, 4), 0, || make(true));
        assert_eq!(built.get(), 1);
        cache.row((1, 4), 5, || make(false));
        cache.row((1, 4), 5, || make(false));
        assert_eq!(built.get(), 3, "an unsettled row is rebuilt");
        cache.row((2, 4), 0, || make(true));
        assert_eq!(built.get(), 4, "a new revision starts over");
        cache.row((2, 8), 0, || make(true));
        assert_eq!(built.get(), 5, "a new tab width starts over");
    }

    #[test]
    fn a_minimap_click_centres_its_line() {
        let at = extent(100, 0.);
        let scroll = at.minimap_jump(50. * MINI_ROW);
        assert!((scroll - (50. * 20. - 300.)).abs() < 0.01);
        assert_eq!(at.minimap_jump(0.), 0.);
        // On a minimap that scrolls too, the slider lands under the click.
        let long = extent(5000, 0.);
        let (top, length) = extent(5000, long.minimap_jump(400.)).slider();
        assert!((top + length / 2. - 400.).abs() < 0.5);
    }
}
