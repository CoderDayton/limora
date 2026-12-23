//! Program Status Protocol (OSC 7501): programs report idle, working,
//! blocked, done or error for themselves and for ids beneath them.
//! Spec: <https://www.superlogical.com/rex/docs/build/program-status>.
//!
//! [`Scanner`] finds the sequences in PTY output; [`Records`] keeps what they
//! report. Neither knows any particular program.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The only bytes written back: the feature detection reply.
pub const REPLY: &[u8] =
    b"\x1b]7501;?:states=idle,working,done,blocked,error:kinds=permission,question,auth\x1b\\";

/// Whole sequence, OSC through ST.
const MAX_SEQUENCE: usize = 4096;
/// `ESC ] 7501 ;` and `ESC \` take 9 bytes of the sequence.
const MAX_BODY: usize = MAX_SEQUENCE - 9;
const MAX_KEY: usize = 16;
const MAX_APP: usize = 32;
const MAX_MSG: (usize, usize) = (2732, 2048);
const MAX_TITLE: (usize, usize) = (256, 192);
const MAX_ID: usize = 128;
const MAX_DEPTH: usize = 8;
/// Records per terminal; the spec asks for at least 64.
const MAX_RECORDS: usize = 64;

/// What the output said that matters here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Signal {
    /// `OSC 7501 ; ?`: answer with [`REPLY`].
    Query,
    Report(Report),
    /// A shell prompt began (`OSC 133 ; A`).
    Prompt,
    /// Full reset (RIS).
    Reset,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Idle,
    Working,
    Blocked,
    Done,
    Error,
}

impl State {
    fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "idle" => Self::Idle,
            "working" => Self::Working,
            "blocked" => Self::Blocked,
            "done" => Self::Done,
            "error" => Self::Error,
            _ => return None,
        })
    }

    /// Done and error outlive the program, so the user still finds the result.
    pub fn outlives_program(self) -> bool {
        matches!(self, Self::Done | Self::Error)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Permission,
    Question,
    Auth,
}

/// One report. `state: None` is `clear`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    /// `None` addresses the root record.
    pub id: Option<String>,
    pub state: Option<State>,
    pub kind: Option<Kind>,
    pub progress: Option<u8>,
    pub app: Option<String>,
    pub title: Option<String>,
    pub msg: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    pub state: State,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<Kind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub msg: Option<String>,
    /// An idle report that ended work in progress. Some programs, such as
    /// OpenCode 2, report idle rather than done when a turn finishes.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ended_turn: bool,
    /// When the record last changed, in Unix milliseconds.
    pub at: u64,
}

impl Record {
    /// A piece of work finished here: done, error, or idle after work.
    pub fn finished(&self) -> bool {
        self.state.outlives_program() || self.ended_turn
    }
}

/// A terminal's records by id; the root record's id is empty.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Records(BTreeMap<String, Record>);

impl Records {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn get(&self, id: &str) -> Option<&Record> {
        self.0.get(id)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &Record)> {
        self.0.iter().map(|(id, record)| (id.as_str(), record))
    }

    /// Apply one report at `at`. True when the records changed.
    pub fn apply(&mut self, report: Report, at: u64) -> bool {
        let id = report.id.unwrap_or_default();
        let Some(state) = report.state else {
            let before = self.0.len();
            if id.is_empty() {
                self.0.clear();
            } else {
                let below = format!("{id}/");
                self.0
                    .retain(|key, _| *key != id && !key.starts_with(&below));
            }
            return self.0.len() != before;
        };
        let old = self.0.get(&id);
        let ended_turn = state == State::Idle
            && old.is_some_and(|old| {
                matches!(old.state, State::Working | State::Blocked) || old.ended_turn
            });
        let mut record = Record {
            state,
            kind: report.kind,
            progress: report.progress,
            app: report.app,
            title: report.title,
            msg: report.msg,
            ended_turn,
            at,
        };
        // A repeat report changes nothing, its time included, so a result
        // already seen does not turn unread again.
        let changed = match self.0.get(&id) {
            Some(old) if (Record { at, ..old.clone() }) == record => {
                record.at = old.at;
                false
            }
            _ => true,
        };
        if !self.0.contains_key(&id) && self.0.len() >= MAX_RECORDS {
            let oldest = self
                .0
                .iter()
                .min_by_key(|(_, record)| record.at)
                .map(|(key, _)| key.clone());
            if let Some(oldest) = oldest {
                self.0.remove(&oldest);
            }
        }
        self.0.insert(id, record);
        changed
    }

    /// The program ended or a prompt began: keep only done and error.
    pub fn program_ended(&mut self) -> bool {
        let before = self.0.len();
        self.0.retain(|_, record| record.state.outlives_program());
        self.0.len() != before
    }

    /// The record to show first: blocked, then finished, then working, then
    /// idle; the latest report breaks ties.
    pub fn urgent(&self) -> Option<(&str, &Record)> {
        let rank = |record: &Record| match record.state {
            State::Blocked => 3,
            _ if record.finished() => 2,
            State::Working => 1,
            _ => 0,
        };
        self.iter()
            .max_by_key(|(_, record)| (rank(record), record.at))
    }

    /// When a piece of work last finished.
    pub fn finished_at(&self) -> Option<u64> {
        self.0
            .values()
            .filter(|record| record.finished())
            .map(|record| record.at)
            .max()
    }

    /// The program that reported `id` ended: drop the record unless it is a
    /// result (done or error).
    pub fn ended(&mut self, id: &str) -> bool {
        let ends = self
            .0
            .get(id)
            .is_some_and(|record| !record.state.outlives_program());
        ends && self.0.remove(id).is_some()
    }

    pub fn reset(&mut self) -> bool {
        let changed = !self.0.is_empty();
        self.0.clear();
        changed
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Mode {
    #[default]
    Ground,
    Escape,
    /// Inside an OSC; collecting while the body fits.
    Osc,
    /// Inside an OSC that saw ESC; `\` ends it.
    OscEscape,
    /// Inside DCS, SOS, PM or APC, whose payload is never scanned.
    Text,
    TextEscape,
}

/// Finds status sequences across output chunks without a full VT parser.
#[derive(Debug, Default)]
pub struct Scanner {
    mode: Mode,
    body: Vec<u8>,
    /// The body outgrew every sequence of interest.
    overflow: bool,
}

impl Scanner {
    /// Signals in `bytes`, each with the offset just past its last byte.
    pub fn scan(&mut self, bytes: &[u8]) -> Vec<(usize, Signal)> {
        let mut found = Vec::new();
        let mut index = 0;
        while index < bytes.len() {
            if self.mode == Mode::Ground {
                // Only ESC leaves plain output.
                let Some(skip) = bytes[index..].iter().position(|&byte| byte == 0x1b) else {
                    break;
                };
                index += skip;
            }
            let byte = bytes[index];
            index += 1;
            let signal = match self.mode {
                Mode::Ground => {
                    self.mode = Mode::Escape;
                    None
                }
                Mode::Escape => self.escape(byte),
                Mode::Osc => self.osc(byte),
                Mode::OscEscape => {
                    if byte == b'\\' {
                        self.finish()
                    } else {
                        // Any other byte after ESC aborts the OSC and starts a new escape.
                        self.escape(byte)
                    }
                }
                Mode::Text => {
                    match byte {
                        0x1b => self.mode = Mode::TextEscape,
                        0x18 | 0x1a => self.mode = Mode::Ground,
                        _ => {}
                    }
                    None
                }
                Mode::TextEscape => {
                    self.mode = if byte == b'\\' {
                        Mode::Ground
                    } else {
                        Mode::Text
                    };
                    None
                }
            };
            if let Some(signal) = signal {
                found.push((index, signal));
            }
        }
        found
    }

    fn osc(&mut self, byte: u8) -> Option<Signal> {
        match byte {
            0x07 => return self.finish(),
            0x1b => self.mode = Mode::OscEscape,
            // CAN and SUB cancel a sequence.
            0x18 | 0x1a => self.mode = Mode::Ground,
            _ if self.body.len() < MAX_BODY => self.body.push(byte),
            _ => self.overflow = true,
        }
        None
    }

    fn escape(&mut self, byte: u8) -> Option<Signal> {
        self.mode = match byte {
            b']' => {
                self.body.clear();
                self.overflow = false;
                Mode::Osc
            }
            b'P' | b'X' | b'^' | b'_' => Mode::Text,
            0x1b => Mode::Escape,
            b'c' => {
                self.mode = Mode::Ground;
                return Some(Signal::Reset);
            }
            _ => Mode::Ground,
        };
        None
    }

    fn finish(&mut self) -> Option<Signal> {
        self.mode = Mode::Ground;
        if self.overflow {
            return None;
        }
        let body = std::str::from_utf8(&self.body).ok()?;
        if let Some(rest) = body.strip_prefix("133;") {
            return (rest == "A" || rest.starts_with("A;")).then_some(Signal::Prompt);
        }
        let body = body.strip_prefix("7501;")?;
        if body.trim() == "?" {
            return Some(Signal::Query);
        }
        parse(body).map(Signal::Report)
    }
}

/// Parse a report body. `None` discards it whole.
fn parse(body: &str) -> Option<Report> {
    let mut pairs: BTreeMap<&str, &str> = BTreeMap::new();
    let mut msg = None;
    let mut title = None;
    for pair in body.split(':') {
        let Some((key, value)) = pair.split_once('=') else {
            continue;
        };
        let (key, value) = (key.trim(), value.trim());
        // Every occurrence is checked against the limits, so a later duplicate
        // cannot hide an over-limit one.
        let limit = match key {
            "app" => MAX_APP,
            "msg" => MAX_MSG.0,
            "title" => MAX_TITLE.0,
            _ => usize::MAX,
        };
        if key.len() > MAX_KEY || value.len() > limit || (key == "id" && !valid_id(value)) {
            return None;
        }
        let key_ok = !key.is_empty() && key.bytes().all(|byte| byte.is_ascii_lowercase());
        let value_ok = value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_.,+/=-".contains(&byte));
        if !key_ok || !value_ok {
            continue;
        }
        match key {
            "msg" => msg = Some(text(value, MAX_MSG.1)?),
            "title" => title = Some(text(value, MAX_TITLE.1)?),
            _ => {
                pairs.insert(key, value);
            }
        }
    }
    let state = match *pairs.get("state")? {
        "clear" => None,
        value => Some(State::parse(value)?),
    };
    let kind = match (state, pairs.get("kind")) {
        (Some(State::Blocked), Some(&"permission")) => Some(Kind::Permission),
        (Some(State::Blocked), Some(&"question")) => Some(Kind::Question),
        (Some(State::Blocked), Some(&"auth")) => Some(Kind::Auth),
        _ => None,
    };
    let progress = pairs
        .get("progress")
        .filter(|_| matches!(state, Some(State::Working | State::Blocked)))
        .filter(|value| !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()))
        .and_then(|value| match value.trim_start_matches('0') {
            "" => Some(0),
            digits => digits.parse::<u8>().ok(),
        })
        .filter(|progress| *progress <= 100);
    let app = pairs
        .get("app")
        .filter(|value| {
            (1..=MAX_APP).contains(&value.len())
                && value
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"_.+-".contains(&byte))
        })
        .map(|value| value.to_string());
    Some(Report {
        id: pairs.get("id").map(|id| id.to_string()),
        state,
        kind,
        progress,
        app,
        title,
        msg,
    })
}

fn valid_id(id: &str) -> bool {
    id.len() <= MAX_ID
        && id.split('/').count() <= MAX_DEPTH
        && id.split('/').all(|segment| {
            (1..=32).contains(&segment.len())
                && segment
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"_.+-".contains(&byte))
        })
}

/// Decoded single-line text, or `None` when the report must be discarded.
fn text(encoded: &str, max: usize) -> Option<String> {
    let bytes = base64(encoded)?;
    if bytes.len() > max {
        return None;
    }
    let text = String::from_utf8(bytes).ok()?;
    (!text.chars().any(char::is_control)).then_some(text)
}

/// Standard base64 with optional padding.
fn base64(encoded: &str) -> Option<Vec<u8>> {
    let digits = encoded.trim_end_matches('=');
    if encoded.len() - digits.len() > 2 || digits.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity(digits.len() * 3 / 4);
    let mut buffer = 0u32;
    let mut bits = 0;
    for byte in digits.bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        buffer = buffer << 6 | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scan(bytes: &[u8]) -> Vec<Signal> {
        Scanner::default()
            .scan(bytes)
            .into_iter()
            .map(|(_, signal)| signal)
            .collect()
    }

    fn report(body: &str) -> Option<Report> {
        match scan(format!("\x1b]7501;{body}\x1b\\").as_bytes()).as_slice() {
            [Signal::Report(report)] => Some(report.clone()),
            [] => None,
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn reports_queries_prompts_and_resets_are_found() {
        let bytes = b"text\x1b]7501;?\x07more\x1b]133;A;cl=m\x1b\\\x1bc";
        let found = Scanner::default().scan(bytes);
        let offsets: Vec<usize> = found.iter().map(|(end, _)| *end).collect();
        assert_eq!(
            found.into_iter().map(|(_, s)| s).collect::<Vec<_>>(),
            [Signal::Query, Signal::Prompt, Signal::Reset]
        );
        // Each offset is just past the sequence's terminator.
        assert_eq!(bytes[offsets[0] - 1], 0x07);
        assert_eq!(&bytes[offsets[1] - 2..offsets[1]], b"\x1b\\");
        assert_eq!(offsets[2], bytes.len());
        // Other OSCs and prompt markers are ignored.
        assert!(scan(b"\x1b]0;title\x07\x1b]133;B\x07\x1b]1337;x\x07").is_empty());
    }

    #[test]
    fn a_sequence_split_across_chunks_is_found_once() {
        let bytes = b"\x1b]7501;state=working:app=claude-code\x1b\\";
        for split in 1..bytes.len() {
            let mut scanner = Scanner::default();
            let mut found = scanner.scan(&bytes[..split]);
            found.extend(scanner.scan(&bytes[split..]));
            assert_eq!(found.len(), 1, "split at {split}");
            assert_eq!(found[0].0, bytes.len() - split);
        }
    }

    #[test]
    fn payloads_and_cancelled_sequences_hide_nothing_else() {
        // APC payloads are skipped whole, so ESC c inside one is not a reset.
        assert!(scan(b"\x1b_Gq=2;\x1bc\x1b\\").is_empty());
        // ESC inside an OSC aborts it and starts the next sequence.
        assert_eq!(
            scan(b"\x1b]7501;state=working\x1b]7501;?\x07"),
            [Signal::Query]
        );
        assert!(scan(b"\x1b]7501;state=working\x18\x07").is_empty());
        // An over-long body is dropped, and the scanner recovers after it.
        let mut long = b"\x1b]7501;state=idle:msg=".to_vec();
        long.extend(std::iter::repeat_n(b'Q', 5000));
        long.extend(b"\x07\x1b]7501;?\x07");
        assert_eq!(scan(&long), [Signal::Query]);
    }

    #[test]
    fn reports_follow_the_grammar() {
        let full = report(
            "state=blocked:kind=permission:progress=040:app=terraform:id=build/test:msg=QXBwbHk/",
        )
        .unwrap();
        assert_eq!(
            full,
            Report {
                id: Some("build/test".into()),
                state: Some(State::Blocked),
                kind: Some(Kind::Permission),
                progress: Some(40),
                app: Some("terraform".into()),
                title: None,
                msg: Some("Apply?".into()),
            }
        );
        assert_eq!(report("state=clear").unwrap().state, None);
        // Whitespace is trimmed, malformed pairs are skipped, the last value wins.
        let loose = report(" state = idle :junk:Bad=x:state=done:x=a;b").unwrap();
        assert_eq!(loose.state, Some(State::Done));
        // Spec: kind counts only on blocked; progress only on working or blocked, 0–100.
        let working = report("state=working:kind=auth:progress=101").unwrap();
        assert_eq!((working.kind, working.progress), (None, None));
        assert_eq!(report("state=done:progress=5").unwrap().progress, None);
        assert_eq!(report("state=working:progress=300").unwrap().progress, None);
        assert_eq!(
            report("state=working:progress=0").unwrap().progress,
            Some(0)
        );
        assert_eq!(report("state=working:app=no spaces").unwrap().app, None);
    }

    #[test]
    fn bad_reports_are_discarded_whole() {
        assert_eq!(report("kind=permission"), None);
        assert_eq!(report("state=sleeping"), None);
        assert_eq!(report("state=idle:id=a//b"), None);
        assert_eq!(report("state=idle:id=a/b/c/d/e/f/g/h/i"), None);
        assert_eq!(report("state=idle:msg=abcde"), None);
        // A newline inside decoded text.
        assert_eq!(report("state=idle:msg=YQpi"), None);
        assert_eq!(report("state=idle:keyistoolongforthis=1"), None);
        let app = "a".repeat(33);
        assert_eq!(report(&format!("state=idle:app={app}")), None);
    }

    #[test]
    fn base64_accepts_optional_padding() {
        assert_eq!(base64("aGk").as_deref(), Some(&b"hi"[..]));
        assert_eq!(base64("aGk=").as_deref(), Some(&b"hi"[..]));
        assert_eq!(
            base64("aGVsbG8gd29ybGQ").as_deref(),
            Some(&b"hello world"[..])
        );
        assert_eq!(base64("a"), None);
        assert_eq!(base64("aG==="), None);
    }

    fn set(id: &str, state: State) -> Report {
        Report {
            id: (!id.is_empty()).then(|| id.into()),
            state: Some(state),
            kind: None,
            progress: None,
            app: None,
            title: None,
            msg: None,
        }
    }

    #[test]
    fn records_replace_clear_and_end_with_the_program() {
        let mut records = Records::default();
        assert!(records.apply(set("", State::Working), 1));
        assert!(records.apply(set("build", State::Blocked), 2));
        assert!(records.apply(set("build/test", State::Done), 3));
        // The same report again changes nothing, not even its time.
        assert!(!records.apply(set("", State::Working), 4));
        assert_eq!(records.get("").unwrap().at, 1);
        // Clearing an id removes it and everything beneath it.
        let mut cleared = records.clone();
        assert!(cleared.apply(
            Report {
                state: None,
                ..set("build", State::Idle)
            },
            5
        ));
        assert_eq!(cleared.iter().map(|(id, _)| id).collect::<Vec<_>>(), [""]);
        assert!(records.program_ended());
        assert_eq!(
            records.iter().map(|(id, _)| id).collect::<Vec<_>>(),
            ["build/test"]
        );
        assert!(records.reset());
        assert!(records.is_empty());
    }

    #[test]
    fn idle_after_work_is_a_finished_turn() {
        let mut records = Records::default();
        records.apply(set("", State::Idle), 1);
        assert!(!records.get("").unwrap().finished());
        records.apply(set("", State::Working), 2);
        records.apply(set("", State::Idle), 3);
        assert!(records.get("").unwrap().ended_turn);
        // Repeating idle keeps the turn finished, at its original time.
        assert!(!records.apply(set("", State::Idle), 4));
        assert_eq!(records.finished_at(), Some(3));
    }

    #[test]
    fn the_most_urgent_record_shows_first() {
        let mut records = Records::default();
        assert_eq!(records.urgent(), None);
        records.apply(set("", State::Working), 5);
        records.apply(set("old", State::Done), 1);
        assert_eq!(records.urgent().map(|(id, _)| id), Some("old"));
        records.apply(set("review", State::Blocked), 2);
        assert_eq!(records.urgent().map(|(id, _)| id), Some("review"));
        records.apply(set("lint", State::Error), 3);
        assert_eq!(records.finished_at(), Some(3));
    }

    #[test]
    fn the_least_recently_reported_record_makes_room() {
        let mut records = Records::default();
        for index in 0..MAX_RECORDS as u64 {
            records.apply(set(&format!("r{index}"), State::Working), index + 10);
        }
        records.apply(set("r0", State::Done), 100);
        records.apply(set("new", State::Working), 101);
        assert_eq!(records.iter().count(), MAX_RECORDS);
        assert!(records.get("r0").is_some());
        assert!(records.get("r1").is_none());
    }
}
