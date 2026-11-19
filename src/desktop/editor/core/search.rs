//! Finding text, with the usual switches: match case, whole word and
//! regular expression. Offsets are UTF-8 bytes.
use super::Rope;
use regex::{Regex, RegexBuilder};
use std::ops::Range;

/// Past this many matches the rest are not listed.
pub const MAX_MATCHES: usize = 10_000;
/// Compiled patterns past this size are refused, so a pasted monster
/// cannot stall the app.
const PATTERN_LIMIT: usize = 1 << 20;

/// How a query matches. All off: a literal, ignoring case.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SearchOptions {
    pub case: bool,
    pub word: bool,
    pub regex: bool,
}

/// A query compiled with its options.
#[derive(Clone, Debug)]
pub struct Matcher {
    regex: Regex,
    expands: bool,
}

impl Matcher {
    /// `None` for an empty query; the reason for a bad pattern.
    pub fn new(query: &str, options: SearchOptions) -> Result<Option<Self>, String> {
        if query.is_empty() {
            return Ok(None);
        }
        let pattern = if options.regex {
            query.to_owned()
        } else {
            regex::escape(query)
        };
        let pattern = match (options.word, options.regex) {
            (false, _) => pattern,
            // A regex can start or end with anything; bound the whole.
            (true, true) => format!(r"\b(?:{pattern})\b"),
            // A literal is bounded only where it starts or ends a word, so
            // `foo(` still finds `foo(` after a space.
            (true, false) => {
                let word =
                    |ch: Option<char>| ch.is_some_and(|ch| ch.is_alphanumeric() || ch == '_');
                format!(
                    "{}{pattern}{}",
                    if word(query.chars().next()) {
                        r"\b"
                    } else {
                        ""
                    },
                    if word(query.chars().last()) {
                        r"\b"
                    } else {
                        ""
                    },
                )
            }
        };
        RegexBuilder::new(&pattern)
            .case_insensitive(!options.case)
            .multi_line(true)
            .size_limit(PATTERN_LIMIT)
            .build()
            .map(|regex| {
                Some(Self {
                    regex,
                    expands: options.regex,
                })
            })
            .map_err(|error| reason(&error))
    }

    /// The non-empty matches in `text`, in order, at most `limit`.
    pub fn find_in(&self, text: &str, limit: usize) -> Vec<Range<usize>> {
        self.regex
            .find_iter(text)
            .map(|found| found.range())
            .filter(|range| !range.is_empty())
            .take(limit)
            .collect()
    }

    pub fn find_last(&self, text: &str, limit: usize) -> Vec<Range<usize>> {
        let mut last = std::collections::VecDeque::with_capacity(limit.min(1024));
        for range in self.regex.find_iter(text).map(|found| found.range()) {
            if range.is_empty() || limit == 0 {
                continue;
            }
            if last.len() == limit {
                last.pop_front();
            }
            last.push_back(range);
        }
        last.into()
    }

    /// The first match in `text`.
    pub fn first(&self, text: &str) -> Option<Range<usize>> {
        self.find_in(text, 1).pop()
    }

    /// What replaces the match at `range` of `text`: `with` itself, or for a
    /// regex, `with` with `$1`, `${name}` and `$0` filled in.
    pub fn replacement(&self, text: &str, range: &Range<usize>, with: &str) -> String {
        if !self.expands {
            return with.to_owned();
        }
        match self.regex.captures_at(text, range.start) {
            Some(captures) if captures.get(0).is_some_and(|m| m.range() == *range) => {
                let mut out = String::new();
                captures.expand(with, &mut out);
                out
            }
            _ => with.to_owned(),
        }
    }
}

/// The last line of a regex error, which says what is wrong.
fn reason(error: &regex::Error) -> String {
    let text = error.to_string();
    let line = text
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("invalid pattern");
    line.trim().trim_start_matches("error: ").to_owned()
}

/// Every match of `matcher` in `text`, in order and not overlapping.
pub fn find_all(text: &Rope, matcher: &Matcher) -> Vec<Range<usize>> {
    matcher.find_in(&text.to_string(), MAX_MATCHES)
}

/// The match to go to from `byte`: the first starting at or after it going
/// forward, the last ending at or before it going back; wrapping around.
pub fn next_match(matches: &[Range<usize>], byte: usize, forward: bool) -> Option<usize> {
    if matches.is_empty() {
        return None;
    }
    Some(if forward {
        matches.iter().position(|m| m.start >= byte).unwrap_or(0)
    } else {
        matches
            .iter()
            .rposition(|m| m.end <= byte)
            .unwrap_or(matches.len() - 1)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find(text: &str, query: &str, options: SearchOptions) -> Vec<Range<usize>> {
        let matcher = Matcher::new(query, options).unwrap().unwrap();
        find_all(&Rope::from(text), &matcher)
    }

    const CASE: SearchOptions = SearchOptions {
        case: true,
        word: false,
        regex: false,
    };
    const WORD: SearchOptions = SearchOptions {
        case: false,
        word: true,
        regex: false,
    };
    const REGEX: SearchOptions = SearchOptions {
        case: false,
        word: false,
        regex: true,
    };

    #[test]
    fn case_is_ignored_unless_asked() {
        let text = "Foo foo FOO föö FÖÖ";
        assert_eq!(
            find(text, "foo", SearchOptions::default()),
            vec![0..3, 4..7, 8..11]
        );
        assert_eq!(find(text, "Foo", SearchOptions::default()).len(), 3);
        assert_eq!(find(text, "Foo", CASE), vec![0..3]);
        assert_eq!(
            find(text, "föö", SearchOptions::default()),
            vec![12..17, 18..23]
        );
        assert!(Matcher::new("", CASE).unwrap().is_none());
    }

    #[test]
    fn literals_escape_regex_syntax() {
        assert_eq!(find("a.x abx", "a.", SearchOptions::default()), vec![0..2]);
        assert_eq!(find("a.x abx", "a.", REGEX), vec![0..2, 4..6]);
    }

    #[test]
    fn whole_words_only_when_asked() {
        let text = "cat concat cat_x cat(";
        assert_eq!(find(text, "cat", WORD), vec![0..3, 17..20]);
        // A literal ending in punctuation is bounded only at its word end.
        assert_eq!(find(text, "cat(", WORD), vec![17..21]);
        let both = SearchOptions {
            regex: true,
            ..WORD
        };
        assert_eq!(find(text, "c.t", both), vec![0..3, 17..20]);
    }

    #[test]
    fn regexes_match_per_line_and_skip_empty_matches() {
        assert_eq!(find("ab\nab", "^a", REGEX), vec![0..1, 3..4]);
        assert!(find("abc", "x*", REGEX).is_empty());
        assert_eq!(find("aaaa", "aa", REGEX), vec![0..2, 2..4]);
    }

    #[test]
    fn bad_patterns_say_why() {
        let error = Matcher::new("(", REGEX).unwrap_err();
        assert!(error.contains("unclosed"), "{error}");
        assert!(Matcher::new("(", SearchOptions::default()).is_ok());
    }

    #[test]
    fn regex_replacements_fill_in_groups() {
        let matcher = Matcher::new(r"(\w+)=(\w+)", REGEX).unwrap().unwrap();
        let text = "a=b";
        assert_eq!(matcher.replacement(text, &(0..3), "$2=$1"), "b=a");
        let literal = Matcher::new("a", SearchOptions::default())
            .unwrap()
            .unwrap();
        assert_eq!(literal.replacement(text, &(0..1), "$1"), "$1");
    }

    #[test]
    fn find_last_keeps_the_newest_matches() {
        let matcher = Matcher::new("a", SearchOptions::default())
            .unwrap()
            .unwrap();
        assert_eq!(matcher.find_last("a a a a", 2), vec![4..5, 6..7]);
        assert_eq!(matcher.find_last("a a", 5), vec![0..1, 2..3]);
    }

    #[test]
    fn next_and_previous_wrap() {
        let matches = vec![2..4, 10..12, 20..22];
        assert_eq!(next_match(&matches, 0, true), Some(0));
        assert_eq!(next_match(&matches, 4, true), Some(1));
        assert_eq!(next_match(&matches, 21, true), Some(0));
        assert_eq!(next_match(&matches, 10, false), Some(0));
        assert_eq!(next_match(&matches, 1, false), Some(2));
        assert_eq!(next_match(&[], 1, false), None);
    }
}
