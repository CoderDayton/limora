//! Word wrap: how many screen rows each line takes, and where each line's
//! first row is. Edits recount only the lines they touch.
use super::core::{LineType, Rope, buffer::Change, display::DisplayLine};

/// Past this size the editor scrolls sideways instead of wrapping, so
/// counting rows never costs a keystroke.
pub(crate) const WRAP_MAX_BYTES: usize = 4 * 1024 * 1024;
/// Past this size a new width is counted off the UI thread.
pub(crate) const WRAP_IN_BACKGROUND: usize = 512 * 1024;

pub(crate) struct WrapMap {
    pub columns: usize,
    pub tab_size: usize,
    max_line: usize,
    counts: Vec<u32>,
    /// Each line's first screen row; one more entry for the end.
    starts: Vec<usize>,
}

/// A line's text as drawn: cut at `max_line` bytes, without its newline.
pub(crate) fn line_source(text: &Rope, row: usize, max_line: usize) -> String {
    let slice = text.line(row, LineType::LF);
    let mut length = slice.len().min(max_line);
    while length > 0 && !slice.is_char_boundary(length) {
        length -= 1;
    }
    let mut source = slice.slice(..length).to_string();
    source.truncate(source.trim_end_matches(['\r', '\n']).len());
    source
}

fn rows_of(text: &Rope, row: usize, columns: usize, tab_size: usize, max_line: usize) -> u32 {
    let source = line_source(text, row, max_line);
    let tabs = source.contains('\t');
    // Most lines fit, and one column per byte at most.
    if source.len() <= columns && !tabs {
        return 1;
    }
    // Without tabs, the line is drawn as written.
    let breaks = if tabs {
        DisplayLine::new(&source, tab_size).wrap(columns)
    } else {
        super::core::display::wrap_breaks(&source, columns)
    };
    breaks.len() as u32 + 1
}

impl WrapMap {
    pub fn new(text: &Rope, columns: usize, tab_size: usize, max_line: usize) -> Self {
        let lines = text.len_lines(LineType::LF);
        let counts = (0..lines)
            .map(|row| rows_of(text, row, columns, tab_size, max_line))
            .collect();
        let mut map = Self {
            columns,
            tab_size,
            max_line,
            counts,
            starts: Vec::new(),
        };
        map.sum();
        map
    }
    fn sum(&mut self) {
        self.starts.clear();
        self.starts.reserve(self.counts.len() + 1);
        let mut at = 0;
        for &count in &self.counts {
            self.starts.push(at);
            at += count as usize;
        }
        self.starts.push(at);
    }
    /// Recount the lines `change` touched.
    pub fn edit(&mut self, change: &Change) {
        let mut before = change.before.clone();
        for edit in &change.edits {
            let first = before.byte_to_line_idx(edit.start.min(before.len()), LineType::LF);
            let old_last = before.byte_to_line_idx(edit.old_end.min(before.len()), LineType::LF);
            let after = &edit.after;
            let new_last = after.byte_to_line_idx(edit.new_end.min(after.len()), LineType::LF);
            let old_last = old_last.min(self.counts.len().saturating_sub(1));
            let fresh: Vec<u32> = (first..=new_last)
                .map(|row| rows_of(after, row, self.columns, self.tab_size, self.max_line))
                .collect();
            if first <= old_last {
                self.counts.splice(first..=old_last, fresh);
            } else {
                self.counts.splice(first..first, fresh);
            }
            before = after.clone();
        }
        // An edit list that does not cover the text cannot be trusted.
        if self.counts.len() != before.len_lines(LineType::LF) {
            *self = Self::new(&before, self.columns, self.tab_size, self.max_line);
            return;
        }
        self.sum();
    }
    /// Screen rows in all.
    pub fn total(&self) -> usize {
        *self.starts.last().unwrap_or(&0)
    }
    /// The screen row a line starts on.
    pub fn top(&self, row: usize) -> usize {
        self.starts[row.min(self.starts.len() - 1)]
    }
    /// The line on a screen row, and which of its rows that is.
    pub fn locate(&self, visual: usize) -> (usize, usize) {
        let lines = self.counts.len();
        let row = self
            .starts
            .partition_point(|&start| start <= visual)
            .saturating_sub(1)
            .min(lines.saturating_sub(1));
        (row, visual.saturating_sub(self.starts[row]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::editor::core::buffer::Buffer;

    #[test]
    #[ignore = "timing"]
    fn rewrapping_a_large_file() {
        let line = "let value = some_function(argument_one, argument_two) + other; ".repeat(3);
        let text = Rope::from(format!("{line}\n").repeat(WRAP_MAX_BYTES / (line.len() + 1)));
        let start = std::time::Instant::now();
        let map = WrapMap::new(&text, 80, 4, 1 << 20);
        eprintln!(
            "{} bytes, {} rows: {:?}",
            text.len(),
            map.total(),
            start.elapsed()
        );
    }

    #[test]
    fn plain_text_wraps_as_graphemes_do() {
        use crate::desktop::editor::core::display::{wrap_breaks, wrap_graphemes};
        let words = ["a", "bb", "ccc", "dddddddddddd", " ", "  ", "x.y", "{}"];
        let mut seed = 7u32;
        for _ in 0..2000 {
            let mut line = String::new();
            for _ in 0..(seed % 30) {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                line += words[(seed >> 16) as usize % words.len()];
            }
            for columns in [1, 3, 5, 8, 13, 80] {
                assert_eq!(
                    wrap_breaks(&line, columns),
                    wrap_graphemes(&line, columns),
                    "{line:?} at {columns}"
                );
            }
        }
    }

    #[test]
    fn rows_follow_edits_without_a_recount() {
        let mut buffer = Buffer::new("aaaa bbbb\nshort\ncccc dddd eeee\n");
        let mut map = WrapMap::new(buffer.text(), 5, 4, 1 << 20);
        assert_eq!(map.total(), 2 + 1 + 3 + 1);
        assert_eq!(map.locate(3), (2, 0));
        assert_eq!(map.locate(5), (2, 2));
        assert_eq!(map.top(3), 6);
        let check = |map: &WrapMap, text: &Rope| {
            let fresh = WrapMap::new(text, 5, 4, 1 << 20);
            assert_eq!(map.counts, fresh.counts);
            assert_eq!(map.starts, fresh.starts);
        };
        for (range, with) in [
            (10..15, "a much longer line now"),
            (0..0, "new\nlines\n"),
            (3..20, ""),
            (0..0, "x"),
        ] {
            let change = buffer.apply(vec![(range, with.to_owned())]).unwrap();
            map.edit(&change);
            check(&map, buffer.text());
        }
        // Several carets edit at once.
        let change = buffer
            .apply(vec![
                (0..1, "a b c d e f g\n".to_owned()),
                (6..7, String::new()),
                (9..9, "zz zz zz".to_owned()),
            ])
            .unwrap();
        map.edit(&change);
        check(&map, buffer.text());
        let change = buffer.undo().unwrap();
        map.edit(&change);
        check(&map, buffer.text());
    }
}
