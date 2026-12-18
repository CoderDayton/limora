//! Double-click words and triple-click lines on the visible screen. A row
//! that wraps continues into the next one.
use crate::terminal::surface::{Frame, Position};

/// The word under `at`, bounded by any of `separators`. A separator alone
/// is its own word.
pub(super) fn word(frame: &Frame, at: Position, separators: &str) -> (Position, Position) {
    let lens: Vec<usize> = frame.cells.iter().map(|line| line.len()).collect();
    word_span(&lens, &frame.wraps, at, |position| {
        let Some(cell) = frame
            .cells
            .get(position.row)
            .and_then(|line| line.get(position.col))
        else {
            return true;
        };
        // A wide character's spacer belongs to it; a blank cell is a space.
        if cell.width == 0 {
            return false;
        }
        let text = if cell.text.is_empty() {
            " "
        } else {
            &cell.text
        };
        let mut chars = text.chars();
        matches!((chars.next(), chars.next()), (Some(ch), None) if separators.contains(ch))
    })
}

/// The whole line under `at`, wrapped rows included.
pub(super) fn line(frame: &Frame, at: Position) -> (Position, Position) {
    let lens: Vec<usize> = frame.cells.iter().map(|line| line.len()).collect();
    line_span(&lens, &frame.wraps, at)
}

fn word_span(
    lens: &[usize],
    wraps: &[bool],
    at: Position,
    separator: impl Fn(Position) -> bool,
) -> (Position, Position) {
    if separator(at) {
        return (at, at);
    }
    let before = |p: Position| match p.col {
        0 if p.row > 0 && wraps.get(p.row - 1) == Some(&true) => Some(Position {
            row: p.row - 1,
            col: lens[p.row - 1].checked_sub(1)?,
        }),
        0 => None,
        col => Some(Position { col: col - 1, ..p }),
    };
    let after = |p: Position| {
        if p.col + 1 < lens[p.row] {
            Some(Position {
                col: p.col + 1,
                ..p
            })
        } else if wraps.get(p.row) == Some(&true) && p.row + 1 < lens.len() && lens[p.row + 1] > 0 {
            Some(Position {
                row: p.row + 1,
                col: 0,
            })
        } else {
            None
        }
    };
    let (mut start, mut end) = (at, at);
    while let Some(p) = before(start).filter(|&p| !separator(p)) {
        start = p;
    }
    while let Some(p) = after(end).filter(|&p| !separator(p)) {
        end = p;
    }
    (start, end)
}

fn line_span(lens: &[usize], wraps: &[bool], at: Position) -> (Position, Position) {
    let (mut top, mut bottom) = (at.row, at.row);
    while top > 0 && wraps.get(top - 1) == Some(&true) {
        top -= 1;
    }
    while wraps.get(bottom) == Some(&true) && bottom + 1 < lens.len() {
        bottom += 1;
    }
    (
        Position { row: top, col: 0 },
        Position {
            row: bottom,
            col: lens.get(bottom).map_or(0, |len| len.saturating_sub(1)),
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(row: usize, col: usize) -> Position {
        Position { row, col }
    }

    /// Spans over `rows` of text, the separators being `seps`.
    fn word_in(rows: &[&str], wraps: &[bool], p: Position, seps: &str) -> (Position, Position) {
        let lens: Vec<usize> = rows.iter().map(|row| row.chars().count()).collect();
        word_span(&lens, wraps, p, |p| {
            rows[p.row]
                .chars()
                .nth(p.col)
                .is_none_or(|ch| seps.contains(ch))
        })
    }

    #[test]
    fn a_word_ends_at_separators() {
        let rows = ["ls (src/main.rs) x"];
        let seps = " ()";
        assert_eq!(
            word_in(&rows, &[false], at(0, 7), seps),
            (at(0, 4), at(0, 14))
        );
        assert_eq!(
            word_in(&rows, &[false], at(0, 0), seps),
            (at(0, 0), at(0, 1))
        );
        assert_eq!(
            word_in(&rows, &[false], at(0, 17), seps),
            (at(0, 17), at(0, 17))
        );
        // A separator selects only itself.
        assert_eq!(
            word_in(&rows, &[false], at(0, 3), seps),
            (at(0, 3), at(0, 3))
        );
        // Without `/` a separator, a path stays whole; with it, it splits.
        assert_eq!(
            word_in(&rows, &[false], at(0, 9), " ()/"),
            (at(0, 8), at(0, 14))
        );
    }

    #[test]
    fn a_word_runs_across_a_wrapped_row() {
        let rows = ["echo abc", "def ok"];
        assert_eq!(
            word_in(&rows, &[true, false], at(1, 1), " "),
            (at(0, 5), at(1, 2))
        );
        assert_eq!(
            word_in(&rows, &[true, false], at(0, 6), " "),
            (at(0, 5), at(1, 2))
        );
        assert_eq!(
            word_in(&rows, &[false, false], at(1, 1), " "),
            (at(1, 0), at(1, 2))
        );
    }

    #[test]
    fn a_line_takes_its_wrapped_rows() {
        let lens = [4, 4, 2, 5];
        let wraps = [false, true, false, false];
        assert_eq!(line_span(&lens, &wraps, at(2, 1)), (at(1, 0), at(2, 1)));
        assert_eq!(line_span(&lens, &wraps, at(1, 3)), (at(1, 0), at(2, 1)));
        assert_eq!(line_span(&lens, &wraps, at(0, 2)), (at(0, 0), at(0, 3)));
        assert_eq!(line_span(&lens, &wraps, at(3, 0)), (at(3, 0), at(3, 4)));
    }
}
