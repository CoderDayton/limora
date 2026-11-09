//! The diff's rows on screen: file headers, lines, and folds over unchanged
//! stretches, inline or side by side.
use crate::desktop::git_diff::{Body, FileDiff, Kind, Line};
use std::{collections::HashSet, ops::Range};

/// Unchanged lines kept beside each change.
const CONTEXT: usize = 3;
/// A fold hides at least this many lines; fewer just show.
const MIN_FOLD: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Row {
    File(usize),
    /// Why a file has no lines to show.
    Note(usize),
    /// Unchanged lines `start..end` of a file, hidden.
    Fold {
        file: usize,
        start: usize,
        end: usize,
    },
    /// A line, inline.
    Line {
        file: usize,
        line: usize,
    },
    /// Old beside new; a side with no line shows filler.
    Pair {
        file: usize,
        left: Option<usize>,
        right: Option<usize>,
    },
}

/// Where a row sits: its file and, for a line or fold, the first line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Anchor {
    file: usize,
    line: Option<usize>,
}

impl Row {
    pub(super) fn anchor(self) -> Anchor {
        let (file, line) = match self {
            Row::File(file) | Row::Note(file) => (file, None),
            Row::Fold { file, start, .. } => (file, Some(start)),
            Row::Line { file, line } => (file, Some(line)),
            Row::Pair { file, left, right } => (file, left.or(right)),
        };
        Anchor { file, line }
    }

    /// Whether this row shows what `anchor` points at, in either layout.
    pub(super) fn shows(self, anchor: Anchor) -> bool {
        match (self, anchor.line) {
            (Row::Pair { file, left, right }, Some(line)) => {
                file == anchor.file && (left == Some(line) || right == Some(line))
            }
            (Row::Fold { file, start, end }, Some(line)) => {
                file == anchor.file && (start..end).contains(&line)
            }
            _ => self.anchor() == anchor,
        }
    }
}

pub(super) struct Shape<'a> {
    pub split: bool,
    /// Files folded to their header.
    pub folded: &'a HashSet<usize>,
    /// Folds opened, by file and first line.
    pub opened: &'a HashSet<(usize, usize)>,
}

pub(super) fn rows(files: &[FileDiff], shape: &Shape) -> Vec<Row> {
    let mut rows = Vec::new();
    for (file, diff) in files.iter().enumerate() {
        rows.push(Row::File(file));
        if shape.folded.contains(&file) {
            continue;
        }
        let Body::Lines(lines) = &diff.body else {
            rows.push(Row::Note(file));
            continue;
        };
        if lines.iter().all(|line| line.kind == Kind::Same) {
            rows.push(Row::Note(file));
            continue;
        }
        for piece in pieces(lines, |start| shape.opened.contains(&(file, start))) {
            match piece {
                Piece::Fold(range) => rows.push(Row::Fold {
                    file,
                    start: range.start,
                    end: range.end,
                }),
                Piece::Lines(range) if shape.split => pair(lines, range, file, &mut rows),
                Piece::Lines(range) => rows.extend(range.map(|line| Row::Line { file, line })),
            }
        }
    }
    rows
}

enum Piece {
    Lines(Range<usize>),
    Fold(Range<usize>),
}

/// Lines near a change show; longer unchanged stretches fold unless opened.
fn pieces(lines: &[Line], opened: impl Fn(usize) -> bool) -> Vec<Piece> {
    let changed = |at: usize| lines[at].kind != Kind::Same;
    let mut near = vec![false; lines.len()];
    let mut last = None;
    for (at, near) in near.iter_mut().enumerate() {
        if changed(at) {
            last = Some(at);
        }
        *near = last.is_some_and(|last| at - last <= CONTEXT);
    }
    let mut next = None;
    for (at, near) in near.iter_mut().enumerate().rev() {
        if changed(at) {
            next = Some(at);
        }
        *near |= next.is_some_and(|next| next - at <= CONTEXT);
    }
    let mut pieces = Vec::new();
    let mut at = 0;
    while at < lines.len() {
        let end = (at..lines.len())
            .find(|&end| near[end] != near[at])
            .unwrap_or(lines.len());
        let hidden = !near[at] && end - at >= MIN_FOLD && !opened(at);
        match pieces.last_mut() {
            _ if hidden => pieces.push(Piece::Fold(at..end)),
            Some(Piece::Lines(lines)) => lines.end = end,
            _ => pieces.push(Piece::Lines(at..end)),
        }
        at = end;
    }
    pieces
}

/// Side by side: unchanged lines face themselves; removed lines face the
/// added ones after them, one for one, with filler past the shorter side.
fn pair(lines: &[Line], range: Range<usize>, file: usize, rows: &mut Vec<Row>) {
    let run = |from: usize, kind: Kind| {
        (from..range.end)
            .find(|&at| lines[at].kind != kind)
            .unwrap_or(range.end)
    };
    let mut at = range.start;
    while at < range.end {
        if lines[at].kind == Kind::Same {
            rows.push(Row::Pair {
                file,
                left: Some(at),
                right: Some(at),
            });
            at += 1;
            continue;
        }
        let removed = at..run(at, Kind::Removed);
        let added = removed.end..run(removed.end, Kind::Added);
        for step in 0..removed.len().max(added.len()) {
            rows.push(Row::Pair {
                file,
                left: Some(removed.start + step).filter(|at| removed.contains(at)),
                right: Some(added.start + step).filter(|at| added.contains(at)),
            });
        }
        at = added.end;
    }
}

/// The rows that changed between two lists, as the old range and how many
/// new rows replace it: what stays before and after keeps its place.
pub(super) fn changed(old: &[Row], new: &[Row]) -> (Range<usize>, usize) {
    let head = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let tail = old[head..]
        .iter()
        .rev()
        .zip(new[head..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    (head..old.len() - tail, new.len() - head - tail)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::{git_diff::Kind::*, workspace::Badge};

    fn file(kinds: &[Kind]) -> FileDiff {
        let lines = kinds
            .iter()
            .map(|&kind| Line {
                kind,
                old: None,
                new: None,
                text: String::new(),
                words: Vec::new(),
                colours: Vec::new(),
            })
            .collect();
        FileDiff {
            path: "/a".into(),
            name: "a".into(),
            renamed_from: None,
            badge: Badge::Modified,
            added: 0,
            removed: 0,
            body: Body::Lines(lines),
        }
    }

    fn layout(files: &[FileDiff], split: bool, opened: &[(usize, usize)]) -> Vec<Row> {
        let opened = opened.iter().copied().collect();
        let shape = Shape {
            split,
            folded: &HashSet::new(),
            opened: &opened,
        };
        rows(files, &shape)
    }

    fn line(line: usize) -> Row {
        Row::Line { file: 0, line }
    }

    #[test]
    fn unchanged_stretches_fold_past_three_lines_of_context() {
        // Twenty lines, the eleventh changed.
        let mut kinds = vec![Same; 20];
        kinds[10] = Added;
        let files = [file(&kinds)];
        let fold = |start, end| Row::Fold {
            file: 0,
            start,
            end,
        };
        let mut expected = vec![Row::File(0), fold(0, 7)];
        expected.extend((7..14).map(line));
        expected.push(fold(14, 20));
        assert_eq!(layout(&files, false, &[]), expected);
        // Opening the first fold shows its lines.
        let opened = layout(&files, false, &[(0, 0)]);
        assert_eq!(opened[1..15], (0..14).map(line).collect::<Vec<_>>());
    }

    #[test]
    fn short_stretches_show_and_folded_files_keep_their_header() {
        let files = [file(&[Same, Same, Added, Same, Same, Same, Same, Same])];
        assert_eq!(layout(&files, false, &[]).len(), 9);
        let folded = [0].into_iter().collect();
        let shape = Shape {
            split: false,
            folded: &folded,
            opened: &HashSet::new(),
        };
        assert_eq!(rows(&files, &shape), [Row::File(0)]);
        assert_eq!(
            layout(&[file(&[Same])], false, &[]),
            [Row::File(0), Row::Note(0)]
        );
    }

    #[test]
    fn side_by_side_pairs_removed_with_added_and_fills_the_rest() {
        let files = [file(&[Same, Removed, Removed, Added, Same, Added])];
        let pair = |left, right| Row::Pair {
            file: 0,
            left,
            right,
        };
        assert_eq!(
            layout(&files, true, &[]),
            [
                Row::File(0),
                pair(Some(0), Some(0)),
                pair(Some(1), Some(3)),
                pair(Some(2), None),
                pair(Some(4), Some(4)),
                pair(None, Some(5)),
            ]
        );
    }

    #[test]
    fn a_line_is_found_again_after_switching_layout() {
        let files = [file(&[Same, Removed, Added])];
        let inline = layout(&files, false, &[]);
        let split = layout(&files, true, &[]);
        // The added line, third inline, shares the second pair.
        let anchor = inline[3].anchor();
        assert_eq!(split.iter().position(|row| row.shows(anchor)), Some(2));
        let back = split[2].anchor();
        assert_eq!(inline.iter().position(|row| row.shows(back)), Some(2));
    }

    #[test]
    fn only_the_rows_that_moved_are_replaced() {
        let (a, b, c, d) = (Row::File(0), Row::File(1), Row::File(2), Row::Note(1));
        assert_eq!(changed(&[a, b, c], &[a, b, d, c]), (2..2, 1));
        assert_eq!(changed(&[a, b, d, c], &[a, b, c]), (2..3, 0));
        assert_eq!(changed(&[a], &[a]), (1..1, 0));
    }
}
