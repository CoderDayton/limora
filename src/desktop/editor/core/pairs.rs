//! Bracket and quote pairing while typing: an opener types its closer too,
//! a closer types over the one already there, a selection is wrapped, and
//! backspace between an empty pair removes both.
use super::{LineType, Rope, buffer::Selection};
use std::ops::Range;

const PAIRS: [(char, char); 6] = [
    ('(', ')'),
    ('[', ']'),
    ('{', '}'),
    ('"', '"'),
    ('\'', '\''),
    ('`', '`'),
];

fn closer(open: char) -> Option<char> {
    PAIRS.iter().find(|(o, _)| *o == open).map(|(_, c)| *c)
}

fn is_quote(ch: char) -> bool {
    matches!(ch, '"' | '\'' | '`')
}

fn after(text: &Rope, byte: usize) -> Option<char> {
    (byte < text.len())
        .then(|| text.chars_at(byte).next())
        .flatten()
}

fn before(text: &Rope, byte: usize) -> Option<char> {
    (byte > 0)
        .then(|| text.chars_at(byte).reversed().next())
        .flatten()
}

/// What typing one character does at one selection.
enum Act {
    /// Type it over the same character after the caret.
    Over,
    /// Around the selection, which stays selected inside the pair.
    Wrap(char, char),
    /// Type the pair and leave the caret between.
    Pair(char, char),
    Plain,
}

/// Lines longer than this are not counted; a closer there types over.
const COUNT_MAX: usize = 4096;

/// Whether the caret's line opens more `open` than it closes, so a typed
/// closer is one the line still needs.
fn missing_closer(text: &Rope, byte: usize, open: char, close: char) -> bool {
    let line = text.line(text.byte_to_line_idx(byte, LineType::LF), LineType::LF);
    if line.len() > COUNT_MAX {
        return false;
    }
    let (opens, closes) = line.chars().fold((0usize, 0usize), |(o, c), ch| {
        (o + usize::from(ch == open), c + usize::from(ch == close))
    });
    opens > closes
}

fn ends_string(text: &Rope, byte: usize, quote: char) -> bool {
    let row = text.byte_to_line_idx(byte, LineType::LF);
    let start = text.line_to_byte_idx(row, LineType::LF);
    if byte - start > COUNT_MAX {
        return false;
    }
    let mut open = false;
    let mut escaped = false;
    for ch in text.slice(start..byte).chars() {
        match ch {
            '\\' if !escaped => escaped = true,
            ch => {
                open ^= ch == quote && !escaped;
                escaped = false;
            }
        }
    }
    open
}

fn act(text: &Rope, selection: Selection, typed: char) -> Act {
    let range = selection.range();
    let next = after(text, range.end);
    if range.is_empty() && next == Some(typed) && (is_quote(typed) || closer(typed).is_none()) {
        // A closer, or a quote that closes the string it is in.
        let open = PAIRS.iter().find(|(o, c)| *c == typed && *o != *c);
        let needed = open.is_some_and(|(o, c)| missing_closer(text, range.end, *o, *c));
        if PAIRS.iter().any(|(_, c)| *c == typed) && !needed {
            return Act::Over;
        }
    }
    let Some(close) = closer(typed) else {
        return Act::Plain;
    };
    if !range.is_empty() {
        return Act::Wrap(typed, close);
    }
    // Only before nothing, space or a closer, so typing in front of a word
    // stays plain; a quote also not after a word character (it's, x').
    let free = next.is_none_or(|c| {
        c.is_whitespace()
            || ")]},;".contains(c)
            || (is_quote(c) && !is_quote(typed) && ends_string(text, range.start, c))
    });
    let word = before(text, range.start).is_some_and(|c| c.is_alphanumeric() || c == '_');
    if free && !(is_quote(typed) && word) {
        Act::Pair(typed, close)
    } else {
        Act::Plain
    }
}

/// Edits to make, and the selections after them.
pub type Typed = (Vec<(Range<usize>, String)>, Vec<Selection>);

/// The edits and the selections after typing `typed` at every selection,
/// or `None` when plain typing does the same.
pub fn typed(text: &Rope, selections: &[Selection], typed: char) -> Option<Typed> {
    let acts: Vec<_> = selections.iter().map(|s| act(text, *s, typed)).collect();
    if acts.iter().all(|act| matches!(act, Act::Plain)) {
        return None;
    }
    let mut order: Vec<usize> = (0..selections.len()).collect();
    order.sort_by_key(|&i| selections[i].range().start);
    let mut edits = Vec::new();
    let mut after = vec![Selection::caret(0); selections.len()];
    // Bytes added before the selection being placed.
    let mut shift = 0isize;
    let at = |byte: usize, shift: isize| (byte as isize + shift) as usize;
    let len = typed.len_utf8();
    for i in order {
        let selection = selections[i];
        let range = selection.range();
        match acts[i] {
            Act::Over => after[i] = Selection::caret(at(range.end + len, shift)),
            Act::Wrap(open, close) => {
                edits.push((range.start..range.start, open.to_string()));
                edits.push((range.end..range.end, close.to_string()));
                let (o, c) = (open.len_utf8() as isize, close.len_utf8() as isize);
                after[i] = Selection {
                    anchor: at(selection.anchor, shift + o),
                    head: at(selection.head, shift + o),
                };
                shift += o + c;
            }
            Act::Pair(open, close) => {
                edits.push((range.clone(), format!("{open}{close}")));
                after[i] = Selection::caret(at(range.start + open.len_utf8(), shift));
                shift += (open.len_utf8() + close.len_utf8()) as isize;
            }
            Act::Plain => {
                edits.push((range.clone(), typed.to_string()));
                after[i] = Selection::caret(at(range.start + len, shift));
                shift += len as isize - range.len() as isize;
            }
        }
    }
    Some((edits, after))
}

/// What backspace removes at a caret between an empty pair: both halves.
pub fn backspace(text: &Rope, caret: usize) -> Option<Range<usize>> {
    let open = before(text, caret)?;
    let close = closer(open)?;
    (after(text, caret) == Some(close)).then(|| caret - open.len_utf8()..caret + close.len_utf8())
}

/// Whether the caret sits between an opening bracket and its closer, where
/// Enter puts the closer on a line of its own.
pub fn between_brackets(text: &Rope, caret: usize) -> bool {
    before(text, caret)
        .filter(|c| "([{".contains(*c))
        .and_then(closer)
        .is_some_and(|close| after(text, caret) == Some(close))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(
        text: &str,
        carets: &[(usize, usize)],
        ch: char,
    ) -> Option<(String, Vec<(usize, usize)>)> {
        let rope = Rope::from(text);
        let selections: Vec<_> = carets
            .iter()
            .map(|&(anchor, head)| Selection { anchor, head })
            .collect();
        let (mut edits, after) = typed(&rope, &selections, ch)?;
        edits.sort_by_key(|(range, _)| std::cmp::Reverse(range.start));
        let mut out = text.to_owned();
        for (range, with) in edits {
            out.replace_range(range, &with);
        }
        Some((out, after.iter().map(|s| (s.anchor, s.head)).collect()))
    }

    #[test]
    fn openers_type_their_closer_and_closers_type_over() {
        assert_eq!(run("", &[(0, 0)], '('), Some(("()".into(), vec![(1, 1)])));
        assert_eq!(
            run("f()", &[(2, 2)], ')'),
            Some(("f()".into(), vec![(3, 3)]))
        );
        assert_eq!(
            run("a ", &[(2, 2)], '{'),
            Some(("a {}".into(), vec![(3, 3)]))
        );
        // In front of a word it stays plain.
        assert!(run("word", &[(0, 0)], '(').is_none());
        // A closer with nothing to type over is plain.
        assert!(run("x", &[(1, 1)], ')').is_none());
    }

    #[test]
    fn a_missing_closer_is_typed_not_stepped_over() {
        // `f(g(|)` lacks one `)`: typing it adds it.
        assert!(run("f(g()", &[(4, 4)], ')').is_none());
        // Balanced, it steps over.
        assert_eq!(
            run("f(g())", &[(4, 4)], ')'),
            Some(("f(g())".into(), vec![(5, 5)]))
        );
        // Only the caret's line counts.
        assert_eq!(
            run("(\nf()", &[(4, 4)], ')'),
            Some(("(\nf()".into(), vec![(5, 5)]))
        );
    }

    #[test]
    fn brackets_pair_before_the_quote_that_ends_their_string() {
        assert_eq!(
            run("k = \"\"", &[(5, 5)], '('),
            Some(("k = \"()\"".into(), vec![(6, 6)]))
        );
        assert_eq!(
            run("k = 'ab '", &[(8, 8)], '['),
            Some(("k = 'ab []'".into(), vec![(9, 9)]))
        );
        assert!(run("k = \"a\"", &[(4, 4)], '(').is_none());
    }

    #[test]
    fn quotes_pair_but_not_after_a_word() {
        assert_eq!(
            run("x = ", &[(4, 4)], '"'),
            Some(("x = \"\"".into(), vec![(5, 5)]))
        );
        assert_eq!(
            run("\"\"", &[(1, 1)], '"'),
            Some(("\"\"".into(), vec![(2, 2)]))
        );
        assert!(run("it", &[(2, 2)], '\'').is_none());
    }

    #[test]
    fn a_selection_is_wrapped_and_stays_selected() {
        assert_eq!(
            run("abc", &[(0, 3)], '['),
            Some(("[abc]".into(), vec![(1, 4)]))
        );
        assert_eq!(
            run("abc", &[(3, 0)], '"'),
            Some(("\"abc\"".into(), vec![(4, 1)]))
        );
    }

    #[test]
    fn every_caret_pairs_on_its_own() {
        assert_eq!(
            run("a\nb\n", &[(1, 1), (3, 3)], '('),
            Some(("a()\nb()\n".into(), vec![(2, 2), (6, 6)]))
        );
    }

    #[test]
    fn backspace_and_enter_between_a_pair() {
        let text = Rope::from("f()");
        assert_eq!(backspace(&text, 2), Some(1..3));
        assert_eq!(backspace(&text, 3), None);
        assert!(between_brackets(&Rope::from("{}"), 1));
        assert!(!between_brackets(&Rope::from("\"\""), 1));
    }
}
