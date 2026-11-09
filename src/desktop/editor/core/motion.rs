//! Caret targets that depend only on the text: words, line ends, smart Home.
//! Every offset is a UTF-8 byte on a character boundary.
use super::{LineType, Rope};
use std::ops::Range;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Class {
    Space,
    Word,
    Punct,
    Newline,
}

fn class(ch: char) -> Class {
    match ch {
        '\n' | '\r' => Class::Newline,
        ch if ch.is_whitespace() => Class::Space,
        ch if ch.is_alphanumeric() || ch == '_' => Class::Word,
        _ => Class::Punct,
    }
}

/// The start of the next word after `byte`: past spaces, then past one run
/// of word or punctuation characters. A line break is a stop of its own.
pub fn word_right(text: &Rope, byte: usize) -> usize {
    let mut at = byte.min(text.len());
    let mut chars = text.chars_at(at).peekable();
    while let Some(&ch) = chars.peek().filter(|ch| class(**ch) == Class::Space) {
        at += ch.len_utf8();
        chars.next();
    }
    let Some(&first) = chars.peek() else {
        return at;
    };
    if class(first) == Class::Newline {
        return if at == byte {
            at + first.len_utf8()
        } else {
            at
        };
    }
    for ch in chars.take_while(|ch| class(*ch) == class(first)) {
        at += ch.len_utf8();
    }
    at
}

/// The start of the word before `byte`, mirroring [`word_right`].
pub fn word_left(text: &Rope, byte: usize) -> usize {
    let mut at = byte.min(text.len());
    let mut chars = text.chars_at(at).reversed().peekable();
    while let Some(&ch) = chars.peek().filter(|ch| class(**ch) == Class::Space) {
        at -= ch.len_utf8();
        chars.next();
    }
    let Some(&first) = chars.peek() else {
        return at;
    };
    if class(first) == Class::Newline {
        return if at == byte {
            at - first.len_utf8()
        } else {
            at
        };
    }
    for ch in chars.take_while(|ch| class(*ch) == class(first)) {
        at -= ch.len_utf8();
    }
    at
}

/// The word, space run or punctuation run under `byte`, for a double click.
pub fn word_at(text: &Rope, byte: usize) -> Range<usize> {
    let byte = byte.min(text.len());
    let after = text.chars_at(byte).next();
    let before = text.chars_at(byte).reversed().next();
    // Between two runs, the word side wins.
    let kind = match (before.map(class), after.map(class)) {
        (_, Some(Class::Word)) => Class::Word,
        (Some(Class::Word), _) => Class::Word,
        (_, Some(kind)) if kind != Class::Newline => kind,
        (Some(kind), _) if kind != Class::Newline => kind,
        _ => return byte..byte,
    };
    let start = byte
        - text
            .chars_at(byte)
            .reversed()
            .take_while(|ch| class(*ch) == kind)
            .map(char::len_utf8)
            .sum::<usize>();
    let end = byte
        + text
            .chars_at(byte)
            .take_while(|ch| class(*ch) == kind)
            .map(char::len_utf8)
            .sum::<usize>();
    start..end
}

/// The line holding `byte`, its break included, for a triple click or a
/// line copy.
pub fn line_at(text: &Rope, byte: usize) -> Range<usize> {
    let row = text.byte_to_line_idx(byte.min(text.len()), LineType::LF);
    let start = text.line_to_byte_idx(row, LineType::LF);
    start..start + text.line(row, LineType::LF).len()
}

/// The end of the line holding `byte`, before its break.
pub fn line_end(text: &Rope, byte: usize) -> usize {
    let range = line_at(text, byte);
    let mut end = range.end;
    while end > range.start && matches!(text.get_byte(end - 1), Some(b'\n' | b'\r')) {
        end -= 1;
    }
    end
}

/// Smart Home: the line's first non-blank character, or its start when the
/// caret is already there (or the line is blank).
pub fn smart_home(text: &Rope, byte: usize) -> usize {
    let range = line_at(text, byte);
    let indent = range.start
        + text
            .slice(range.clone())
            .chars()
            .take_while(|ch| *ch == ' ' || *ch == '\t')
            .map(char::len_utf8)
            .sum::<usize>();
    if byte == indent || indent >= line_end(text, byte) {
        range.start
    } else {
        indent
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rope(text: &str) -> Rope {
        Rope::from(text)
    }

    #[test]
    fn words_move_over_runs_and_stop_at_line_breaks() {
        let text = rope("let x_1 = foo.bar();\n  next");
        assert_eq!(word_right(&text, 0), 3);
        assert_eq!(word_right(&text, 3), 7);
        assert_eq!(word_right(&text, 7), 9);
        assert_eq!(word_right(&text, 13), 14);
        assert_eq!(word_right(&text, 17), 20);
        // At the break: over it; from past it, the indent and the word.
        assert_eq!(word_right(&text, 20), 21);
        assert_eq!(word_right(&text, 21), 27);
        assert_eq!(word_left(&text, 27), 23);
        assert_eq!(word_left(&text, 23), 21);
        assert_eq!(word_left(&text, 21), 20);
        assert_eq!(word_left(&text, 7), 4);
        assert_eq!(word_left(&text, 0), 0);
        assert_eq!(word_right(&text, text.len()), text.len());
    }

    #[test]
    fn words_count_letters_from_any_script() {
        let text = rope("é界 ab");
        assert_eq!(word_right(&text, 0), "é界".len());
        assert_eq!(word_left(&text, text.len()), "é界 ".len());
    }

    #[test]
    fn a_double_click_takes_the_run_under_it() {
        let text = rope("foo.bar  baz\nx");
        assert_eq!(word_at(&text, 1), 0..3);
        // On the boundary after a word, the word.
        assert_eq!(word_at(&text, 3), 0..3);
        assert_eq!(word_at(&text, 8), 7..9);
        assert_eq!(word_at(&text, 12), 9..12);
        assert_eq!(word_at(&rope("\n\n"), 1), 1..1);
    }

    #[test]
    fn lines_and_smart_home() {
        let text = rope("fn a() {\n    body;\r\n\n");
        assert_eq!(line_at(&text, 12), 9..20);
        assert_eq!(line_end(&text, 12), 18);
        assert_eq!(line_end(&text, 0), 8);
        assert_eq!(smart_home(&text, 16), 13);
        assert_eq!(smart_home(&text, 13), 9);
        assert_eq!(smart_home(&text, 10), 13);
        // A blank line goes to its start.
        assert_eq!(smart_home(&text, 20), 20);
    }
}
