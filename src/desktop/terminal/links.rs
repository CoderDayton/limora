//! Links in terminal text: web addresses and file paths, found in one
//! logical line (wrapped rows joined). Paths count only once the caller
//! confirms the file exists.
use crate::terminal::surface::Frame;
use std::path::{Path, PathBuf};

/// Longest web address taken, as Orca does.
const MAX_URL: usize = 2048;

/// Where a link goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Target {
    Url(String),
    File {
        path: PathBuf,
        line: Option<u32>,
        column: Option<u32>,
    },
}

impl Target {
    /// The address, or the path with its position.
    pub fn label(&self) -> String {
        match self {
            Self::Url(url) => url.clone(),
            Self::File { path, line, column } => {
                let mut label = path.display().to_string();
                if let Some(line) = line {
                    label += &format!(":{line}");
                }
                if let Some(column) = column {
                    label += &format!(":{column}");
                }
                label
            }
        }
    }

    /// An OSC 8 hyperlink's target; `file://` URIs on this machine are files.
    fn of_uri(uri: &str) -> Option<Self> {
        let Some(rest) = uri.strip_prefix("file://") else {
            return (uri.starts_with("http://") || uri.starts_with("https://"))
                .then(|| Self::Url(uri.to_owned()));
        };
        // `file://host/path`: only an empty host or localhost is ours.
        let slash = rest.find('/')?;
        let host = &rest[..slash];
        if !(host.is_empty() || host == "localhost") {
            return None;
        }
        Some(Self::File {
            path: PathBuf::from(percent_decode(&rest[slash..])),
            line: None,
            column: None,
        })
    }
}

/// `%20`-style escapes decoded; malformed ones stay as written.
fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        let hex = bytes
            .get(index + 1..index + 3)
            .and_then(|pair| std::str::from_utf8(pair).ok())
            .and_then(|pair| u8::from_str_radix(pair, 16).ok());
        match (bytes[index], hex) {
            (b'%', Some(byte)) => {
                out.push(byte);
                index += 3;
            }
            (byte, _) => {
                out.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A link under the pointer: the visible cells it covers and where it goes.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Hovered {
    pub cells: Vec<(usize, usize)>,
    pub target: Target,
}

/// The text links of one logical line (rows joined where they wrap), found
/// once so moving the pointer along it costs a lookup.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Line {
    pub first: usize,
    pub last: usize,
    pub links: Vec<Hovered>,
}

impl Line {
    pub fn covers(&self, row: usize) -> bool {
        (self.first..=self.last).contains(&row)
    }

    pub fn at(&self, row: usize, col: usize) -> Option<Hovered> {
        self.links
            .iter()
            .find(|link| link.cells.contains(&(row, col)))
            .cloned()
    }
}

/// The web addresses and existing files in the logical line through `row`,
/// and Claude Code's `[Image #N]` in the folder `images` finds, asked only
/// when the line mentions one.
pub(crate) fn line(
    frame: &Frame,
    row: usize,
    cwd: Option<&Path>,
    images: impl FnOnce() -> Option<PathBuf>,
) -> Line {
    let (first, last) = span(
        frame.cells.len(),
        &frame.wraps,
        row,
        |index| {
            visible(frame, index)
                .into_iter()
                .map(|(_, shown)| shown)
                .collect()
        },
        |before, after| carried(before, after, cwd),
    );
    let mut text = String::new();
    let mut cells = Vec::new();
    for index in first..=last {
        let hard = index > first && frame.wraps.get(index - 1) != Some(&true);
        if hard {
            while text.ends_with(char::is_whitespace) {
                text.pop();
                cells.pop();
            }
        }
        let mut leading = hard;
        for (column, shown) in visible(frame, index) {
            if leading && shown.trim().is_empty() {
                continue;
            }
            leading = false;
            for ch in shown.chars() {
                text.push(ch);
                cells.push((index, column));
            }
        }
    }
    let covering = |range: std::ops::Range<usize>, target| {
        let mut covered = cells.get(range)?.to_vec();
        covered.dedup();
        Some(Hovered {
            cells: covered,
            target,
        })
    };
    let mut links: Vec<Hovered> = find(&text)
        .into_iter()
        .filter_map(|found| {
            let target = found.kind.target(|text| resolve(text, cwd))?;
            covering(found.start..found.end, target)
        })
        .collect();
    let mentions = image_mentions(&text);
    if let Some(folder) = (!mentions.is_empty()).then(images).flatten() {
        links.extend(mentions.into_iter().filter_map(|(range, number)| {
            let path = pasted_image(&folder, number)?;
            let target = Target::File {
                path,
                line: None,
                column: None,
            };
            covering(range, target)
        }));
    }
    Line { first, last, links }
}

const IMAGE_MENTION: &str = "[Image #";
const IMAGE_FORMATS: [&str; 5] = ["png", "jpg", "jpeg", "webp", "gif"];

/// Each `[Image #N]` in `line`, as char indices and its number.
fn image_mentions(line: &str) -> Vec<(std::ops::Range<usize>, u32)> {
    line.match_indices(IMAGE_MENTION)
        .filter_map(|(at, _)| {
            let rest = &line[at + IMAGE_MENTION.len()..];
            let digits = rest.chars().take_while(char::is_ascii_digit).count();
            let number = rest[..digits].parse().ok()?;
            rest[digits..].starts_with(']').then(|| {
                let start = line[..at].chars().count();
                (start..start + IMAGE_MENTION.len() + digits + 1, number)
            })
        })
        .collect()
}

fn pasted_image(folder: &Path, number: u32) -> Option<PathBuf> {
    IMAGE_FORMATS
        .iter()
        .map(|format| folder.join(format!("{number}.{format}")))
        .find(|path| path.is_file())
}

/// The images pasted into the conversation a Claude Code process record
/// (`sessions/<pid>.json`) names: `<scratch>/<project>/<conversation>/images`.
pub(crate) fn claude_images(record: &[u8], scratch: &Path) -> Option<PathBuf> {
    let value: serde_json::Value = serde_json::from_slice(record).ok()?;
    let id = value["sessionId"].as_str()?;
    let valid = !id.is_empty() && id.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '-');
    if !valid {
        return None;
    }
    std::fs::read_dir(scratch)
        .ok()?
        .flatten()
        .map(|project| project.path().join(id).join("images"))
        .find(|folder| folder.is_dir())
}

pub(crate) fn environ_path(
    environ: &[u8],
    name: &str,
    fallback: Option<std::ffi::OsString>,
) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let prefix = format!("{name}=");
    environ
        .split(|&byte| byte == 0)
        .find_map(|entry| entry.strip_prefix(prefix.as_bytes()))
        .map(|value| std::ffi::OsStr::from_bytes(value).to_os_string())
        .or(fallback)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

fn visible(frame: &Frame, row: usize) -> Vec<(usize, String)> {
    frame.cells.get(row).map_or_else(Vec::new, |line| {
        line.iter()
            .enumerate()
            .filter(|(_, cell)| cell.width != 0)
            .map(|(column, cell)| {
                let shown = if cell.text.is_empty() {
                    " ".to_owned()
                } else {
                    cell.text.clone()
                };
                (column, shown)
            })
            .collect()
    })
}

const CALL_ROWS: usize = 4;

fn span(
    len: usize,
    wraps: &[bool],
    row: usize,
    text: impl Fn(usize) -> String,
    carried: impl Fn(&str, &[String]) -> usize,
) -> (usize, usize) {
    let soft = |index: usize| wraps.get(index) == Some(&true);
    let end = |start: usize| {
        let (mut last, mut joined) = (start, text(start));
        loop {
            if soft(last) && last + 1 < len {
                last += 1;
                joined.push_str(&text(last));
                continue;
            }
            if last + 1 >= len || last - start >= CALL_ROWS {
                return last;
            }
            let rows = if opens_call(&joined) {
                1
            } else {
                let after: Vec<String> = (last + 1..len.min(last + 1 + CALL_ROWS))
                    .map(&text)
                    .collect();
                carried(&joined, &after)
            };
            if rows == 0 {
                return last;
            }
            for _ in 0..rows {
                last += 1;
                let kept = joined.trim_end().len();
                joined.truncate(kept);
                joined.push_str(text(last).trim_start());
            }
        }
    };
    let start = (row.saturating_sub(CALL_ROWS)..row)
        .filter(|&start| start == 0 || !soft(start - 1))
        .find(|&start| end(start) >= row)
        .unwrap_or(row);
    let mut first = start;
    while first > 0 && soft(first - 1) {
        first -= 1;
    }
    (first, end(first).max(row))
}

fn carried(before: &str, after: &[String], cwd: Option<&Path>) -> usize {
    let opens = |word: &str, past: usize| {
        find(word).into_iter().any(|found| {
            found.end > past
                && matches!(found.kind, Kind::Path { .. })
                && found.kind.target(|text| resolve(text, cwd)).is_some()
        })
    };
    let head = before
        .trim_end()
        .rsplit(char::is_whitespace)
        .next()
        .unwrap_or_default();
    if head.is_empty() || (opens(head, 0) && !head.ends_with('/')) {
        return 0;
    }
    let mut word = head.to_owned();
    for (count, row) in after.iter().enumerate() {
        let Some(tail) = row.split_whitespace().next() else {
            return 0;
        };
        let cut = word.chars().count();
        word.push_str(tail);
        if opens(&word, cut) {
            return count + 1;
        }
        if tail.len() < row.trim().len() {
            return 0;
        }
    }
    0
}

fn opens_call(text: &str) -> bool {
    let word = text
        .trim_end()
        .rsplit(char::is_whitespace)
        .next()
        .unwrap_or_default();
    let Some(at) = word.find('(') else {
        return false;
    };
    let name = &word[..at];
    name.starts_with(|ch: char| ch.is_ascii_uppercase())
        && name.chars().all(|ch| ch.is_ascii_alphanumeric())
        && word.matches('(').count() > word.matches(')').count()
}

/// The OSC 8 hyperlink at a cell, spanning its neighbours on the row that
/// share it.
pub(crate) fn hyperlink(frame: &Frame, row: usize, col: usize) -> Option<Hovered> {
    let line = frame.cells.get(row)?;
    let uri = line.get(col)?.link.as_ref()?;
    let target = Target::of_uri(std::str::from_utf8(uri).ok()?)?;
    let same = |column: usize| line[column].link.as_ref() == Some(uri);
    let width = line.len();
    let mut start = col;
    while start > 0 && same(start - 1) {
        start -= 1;
    }
    let mut end = col + 1;
    while end < width && same(end) {
        end += 1;
    }
    Some(Hovered {
        cells: (start..end).map(|column| (row, column)).collect(),
        target,
    })
}

const SOURCE_DEPTH: usize = 8;
const SOURCE_ROOTS: [&str; 3] = ["", "include", "src"];

pub(crate) fn in_source(
    line: &str,
    at: usize,
    dir: &Path,
) -> Option<(std::ops::Range<usize>, Target)> {
    find(line)
        .into_iter()
        .filter(|found| (found.start..found.end).contains(&at))
        .find_map(|found| {
            let target = found.kind.target(|text| resolve_in_source(text, dir))?;
            Some((found.start..found.end, target))
        })
}

fn resolve_in_source(text: &str, dir: &Path) -> Option<PathBuf> {
    dir.ancestors().take(SOURCE_DEPTH).find_map(|folder| {
        SOURCE_ROOTS
            .iter()
            .find_map(|root| resolve(text, Some(&folder.join(root))))
    })
}

pub(crate) fn file_of_uri(uri: &str) -> Option<PathBuf> {
    match Target::of_uri(uri)? {
        Target::File { path, .. } => Some(path),
        Target::Url(_) => None,
    }
}

/// A candidate in a line, as char indices `start..end`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Found {
    pub start: usize,
    pub end: usize,
    pub kind: Kind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Url(String),
    /// A path as written, with the line and column after it.
    Path {
        text: String,
        line: Option<u32>,
        column: Option<u32>,
    },
}

impl Kind {
    fn target(self, resolve: impl FnOnce(&str) -> Option<PathBuf>) -> Option<Target> {
        Some(match self {
            Self::Url(url) => Target::Url(url),
            Self::Path { text, line, column } => Target::File {
                path: resolve(&text)?,
                line,
                column,
            },
        })
    }
}

/// Characters that end a link outright.
fn stops(ch: char) -> bool {
    ch.is_whitespace() || matches!(ch, '<' | '>' | '"' | '\'' | '`' | '|')
}

/// Every web address and path-like word in `line`.
pub(crate) fn find(line: &str) -> Vec<Found> {
    let chars: Vec<char> = line.chars().collect();
    let mut found = Vec::new();
    let mut index = 0;
    while index < chars.len() {
        if stops(chars[index]) || matches!(chars[index], '(' | '[' | '{') {
            index += 1;
            continue;
        }
        let start = index;
        while index < chars.len() && !stops(chars[index]) {
            index += 1;
        }
        let word: String = chars[start..index].iter().collect();
        found.extend(classify(&word, start));
        found.extend(inner(&word, start));
    }
    found
}

/// The link in one whitespace-separated word starting at char `start`.
fn classify(word: &str, start: usize) -> Option<Found> {
    // A web address may sit inside a word, as in `see:https://…`.
    if let Some(at) = word.find("https://").or_else(|| word.find("http://")) {
        let before = word[..at].chars().count();
        let url = trim_end(&word[at..]);
        let valid =
            url.len() <= MAX_URL && url.split("://").nth(1).is_some_and(|rest| rest.len() > 1);
        return valid.then(|| Found {
            start: start + before,
            end: start + before + url.chars().count(),
            kind: Kind::Url(url.to_owned()),
        });
    }
    let trimmed = trim_end(word.trim_start_matches(['(', '[', '{']));
    let lead = word.chars().count() - word.trim_start_matches(['(', '[', '{']).chars().count();
    let (text, line, column) = split_position(trimmed);
    let pathy = text.starts_with('/')
        || text.starts_with("~/")
        || text.starts_with("./")
        || text.starts_with("../")
        || text.contains('/')
        || has_extension(text);
    (pathy && !text.contains("://") && text.len() > 1).then(|| Found {
        start: start + lead,
        end: start + lead + trimmed.chars().count(),
        kind: Kind::Path {
            text: text.to_owned(),
            line,
            column,
        },
    })
}

fn inner(word: &str, start: usize) -> Option<Found> {
    let (at, _) = word
        .char_indices()
        .find(|(_, ch)| matches!(ch, '(' | '[' | '{'))?;
    let name = &word[..at];
    if name.is_empty() || name.contains('/') || name.contains("://") {
        return None;
    }
    classify(&word[at + 1..], start + name.chars().count() + 1)
}

/// `name.ext` with a short alphanumeric extension, such as `main.rs`.
fn has_extension(text: &str) -> bool {
    let Some((name, extension)) = text.rsplit_once('.') else {
        return false;
    };
    !name.is_empty()
        && (1..=8).contains(&extension.len())
        && extension.chars().all(|ch| ch.is_ascii_alphanumeric())
        && extension.chars().any(|ch| ch.is_ascii_alphabetic())
}

/// Drop trailing punctuation, and closing brackets the word never opened.
fn trim_end(word: &str) -> &str {
    let mut word = word;
    loop {
        let Some(last) = word.chars().last() else {
            return word;
        };
        let unbalanced = |open: char| word.matches(open).count() < word.matches(last).count();
        let drop = match last {
            '.' | ',' | ';' | ':' | '!' | '?' => true,
            ')' => unbalanced('('),
            ']' => unbalanced('['),
            '}' => unbalanced('{'),
            _ => false,
        };
        if !drop {
            return word;
        }
        word = &word[..word.len() - last.len_utf8()];
    }
}

/// `src/a.rs:12:4` as the path, line 12 and column 4.
fn split_position(text: &str) -> (&str, Option<u32>, Option<u32>) {
    let mut parts = text.rsplitn(3, ':');
    let last = parts.next().unwrap_or(text);
    let middle = parts.next();
    let first = parts.next();
    match (first, middle.map(str::parse::<u32>), last.parse::<u32>()) {
        (Some(path), Some(Ok(line)), Ok(column)) => (path, Some(line), Some(column)),
        _ => match text.rsplit_once(':') {
            Some((path, line)) => match line.parse::<u32>() {
                Ok(line) => (path, Some(line), None),
                Err(_) => (text, None, None),
            },
            None => (text, None, None),
        },
    }
}

/// A path as written, made absolute against `cwd` and `~`, if the file or
/// folder is there.
pub(crate) fn resolve(text: &str, cwd: Option<&Path>) -> Option<PathBuf> {
    let path = if let Some(rest) = text.strip_prefix("~/") {
        PathBuf::from(std::env::var_os("HOME")?).join(rest)
    } else if Path::new(text).is_absolute() {
        PathBuf::from(text)
    } else {
        cwd?.join(text)
    };
    path.exists().then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_paths_resolve_beside_the_file_or_from_a_folder_above() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let dir = root.path().join("src/webview");
        std::fs::create_dir_all(&dir)?;
        std::fs::create_dir_all(root.path().join("include/nightcap"))?;
        std::fs::write(dir.join("near.h"), "")?;
        std::fs::write(root.path().join("include/nightcap/far.h"), "")?;
        let file = |chars, path: PathBuf| {
            Some((
                chars,
                Target::File {
                    path,
                    line: None,
                    column: None,
                },
            ))
        };
        let far = root.path().join("include/nightcap/far.h");
        assert_eq!(
            in_source("#include \"near.h\"", 12, &dir),
            file(10..16, dir.join("near.h"))
        );
        assert_eq!(
            in_source("#include \"nightcap/far.h\"", 20, &dir),
            file(10..24, far.clone())
        );
        assert_eq!(
            in_source("#include \"nightcap/far.h\"", 20, root.path()),
            file(10..24, far)
        );
        assert_eq!(in_source("#include \"near.h\"", 3, &dir), None);
        assert_eq!(in_source("#include \"gone.h\"", 12, &dir), None);
        assert_eq!(
            in_source("// see https://a.io/x", 12, &dir),
            Some((7..21, Target::Url("https://a.io/x".into())))
        );
        Ok(())
    }

    #[test]
    fn a_line_is_scanned_once_for_every_link_on_it() -> anyhow::Result<()> {
        use crate::terminal::{Event, Size};
        let mut engine = crate::terminal::Engine::new(Size::new(12, 3)?)?;
        // The address must cross the wrap, so the cells asserted below sit on both rows.
        engine.apply(&Event::Output(b"see https://a.io/x ok".to_vec()))?;
        let frame = Frame::capture(&engine)?;
        let line = line(&frame, 1, None, || None);
        assert_eq!((line.first, line.last), (0, 1));
        assert!(line.covers(0) && !line.covers(2));
        let link = line.at(1, 2).expect("the address spans the wrap");
        assert_eq!(link.target, Target::Url("https://a.io/x".into()));
        assert_eq!(line.at(0, 4), Some(link));
        assert_eq!(line.at(0, 0), None);
        assert_eq!(line.at(1, 8), None);
        Ok(())
    }

    #[test]
    fn a_path_a_program_cut_at_the_edge_opens_from_both_rows() -> anyhow::Result<()> {
        use crate::terminal::{Event, Size};
        let disk = tempfile::tempdir()?;
        let file = disk.path().join("light-dialog-alert.png");
        std::fs::write(&file, "")?;
        let full = file.display().to_string();
        let (head, tail) = full.split_at(full.len() - 7);
        let cols = u16::try_from(head.chars().count() + 2)?;
        let mut engine = crate::terminal::Engine::new(Size::new(cols, 4)?)?;
        let output = format!("- {head}\r\n  {tail}\r\nnext");
        engine.apply(&Event::Output(output.into_bytes()))?;
        let frame = Frame::capture(&engine)?;
        let first = line(&frame, 0, None, || None);
        let link = first.at(0, 2).expect("the cut path opens");
        assert_eq!(
            link.target,
            Target::File {
                path: file,
                line: None,
                column: None
            }
        );
        assert_eq!(first.at(1, 2), Some(link.clone()));
        assert_eq!(line(&frame, 1, None, || None).at(1, 8), Some(link));
        assert!(!first.covers(2));
        Ok(())
    }

    #[test]
    fn a_pasted_image_opens_from_its_mention() -> anyhow::Result<()> {
        use crate::terminal::{Event, Size};
        let scratch = tempfile::tempdir()?;
        let images = scratch.path().join("-home-a-web/c-9/images");
        std::fs::create_dir_all(&images)?;
        std::fs::create_dir_all(scratch.path().join("-home-a-api"))?;
        std::fs::write(images.join("11.png"), "")?;
        let record = |id: &str| serde_json::json!({"pid": 7, "sessionId": id}).to_string();
        let folder = claude_images(record("c-9").as_bytes(), scratch.path());
        assert_eq!(folder.as_deref(), Some(images.as_path()));
        let lookup = |id: &str| claude_images(record(id).as_bytes(), scratch.path());
        assert_eq!(lookup("c-8"), None);
        assert_eq!(lookup("../c-9"), None);

        let mut engine = crate::terminal::Engine::new(Size::new(40, 2)?)?;
        engine.apply(&Event::Output(
            b"  [Image #11] [Image #12] [Image #x]".to_vec(),
        ))?;
        let frame = Frame::capture(&engine)?;
        let line = line(&frame, 0, None, || folder.clone());
        let link = line.at(0, 6).expect("image 11 is on disk");
        assert_eq!(link.cells.first(), Some(&(0, 2)));
        assert_eq!(link.cells.last(), Some(&(0, 12)));
        assert_eq!(
            link.target,
            Target::File {
                path: images.join("11.png"),
                line: None,
                column: None
            }
        );
        assert_eq!(line.at(0, 16), None);
        assert_eq!(line.at(0, 30), None);
        Ok(())
    }

    #[test]
    fn the_process_environment_wins_over_the_fallback() {
        let environ = b"HOME=/home/a\0TMPDIR=\0CLAUDE_CONFIG_DIR_X=/no\0";
        let fallback = || Some(std::ffi::OsString::from("/fallback"));
        let path = |name| environ_path(environ, name, fallback());
        assert_eq!(path("HOME"), Some(PathBuf::from("/home/a")));
        assert_eq!(path("CLAUDE_CONFIG_DIR"), Some(PathBuf::from("/fallback")));
        assert_eq!(path("TMPDIR"), None);
        assert_eq!(environ_path(b"", "HOME", None), None);
    }

    fn kinds(line: &str) -> Vec<(usize, usize, Kind)> {
        find(line)
            .into_iter()
            .map(|found| (found.start, found.end, found.kind))
            .collect()
    }

    fn path(text: &str, line: Option<u32>, column: Option<u32>) -> Kind {
        Kind::Path {
            text: text.into(),
            line,
            column,
        }
    }

    #[test]
    fn web_addresses_lose_trailing_punctuation() {
        assert_eq!(
            kinds("see https://example.com/a_(b). ok"),
            [(4, 29, Kind::Url("https://example.com/a_(b)".into()))]
        );
        assert_eq!(
            kinds("(https://x.io/docs)"),
            [(1, 18, Kind::Url("https://x.io/docs".into()))]
        );
        assert!(kinds("https:// nothing").is_empty());
    }

    #[test]
    fn paths_carry_their_line_and_column() {
        assert_eq!(
            kinds("error at src/main.rs:12:4: boom"),
            [(9, 25, path("src/main.rs", Some(12), Some(4)))]
        );
        assert_eq!(
            kinds("  ./run.sh:7"),
            [(2, 12, path("./run.sh", Some(7), None))]
        );
        assert_eq!(
            kinds("open Cargo.toml"),
            [(5, 15, path("Cargo.toml", None, None))]
        );
        // Plain words and version numbers are not paths.
        assert!(kinds("hello world 1.2.3").is_empty());
    }

    #[test]
    fn a_call_its_program_wrapped_joins_its_rows() {
        let rows = [
            "● Read(/tmp/a/compare/   ",
            "       original-vs-now.png)",
            "  ⎿  Read image",
            "x",
        ];
        let text = |index: usize| rows[index].to_owned();
        let none = |before: &str, after: &[String]| carried(before, after, None);
        let hard = [false; 4];
        assert_eq!(span(4, &hard, 0, text, none), (0, 1));
        assert_eq!(span(4, &hard, 1, text, none), (0, 1));
        assert_eq!(span(4, &hard, 2, text, none), (2, 2));

        let plain = ["see /tmp/a/compare/", "pic.png"];
        assert_eq!(
            span(2, &[false; 2], 0, |index| plain[index].to_owned(), none),
            (0, 0)
        );
        let closed = ["Read(/tmp/a.rs)", "next"];
        assert_eq!(
            span(2, &[false; 2], 1, |index| closed[index].to_owned(), none),
            (1, 1)
        );
        let soft = ["Read(/tmp/a/very", "/long/", "name.png)"];
        assert_eq!(
            span(
                3,
                &[true, false, false],
                1,
                |index| soft[index].to_owned(),
                none
            ),
            (0, 2)
        );
    }

    #[test]
    fn a_cut_path_joins_the_rows_only_when_the_joined_one_is_there() -> anyhow::Result<()> {
        let disk = tempfile::tempdir()?;
        let base = disk.path().display().to_string();
        std::fs::write(disk.path().join("a.txt"), "")?;
        std::fs::write(disk.path().join("a.txtb"), "")?;
        std::fs::create_dir(disk.path().join("shots"))?;
        std::fs::write(disk.path().join("shots/long-name.png"), "")?;
        let rows = |before: &str, after: &[&str]| {
            let after: Vec<String> = after.iter().map(|row| (*row).to_owned()).collect();
            carried(before, &after, None)
        };
        let cut = format!("- {base}/sho");
        assert_eq!(rows(&cut, &["  ts/long-", "  name.png", "x"]), 2);
        assert_eq!(rows(&cut, &["  ts and more"]), 1);
        assert_eq!(rows(&format!("- {base}/"), &["  shots"]), 1);
        assert_eq!(rows(&cut, &["  xx"]), 0);
        assert_eq!(rows(&cut, &["  ts/long- and", "  name.png"]), 0);
        assert_eq!(rows(&format!("- {base}/a.txt"), &["  b"]), 0);
        assert_eq!(rows("see https://a.io/x", &["  y"]), 0);
        assert_eq!(rows("a plain", &["  sentence"]), 0);
        assert_eq!(rows(&cut, &["", "ts"]), 0);
        Ok(())
    }

    #[test]
    fn a_path_inside_a_call_starts_after_its_bracket() -> anyhow::Result<()> {
        let has = |line: &str, found: (usize, usize, Kind)| kinds(line).contains(&found);
        assert!(has(
            "Read(/tmp/a/SKILL.md)",
            (5, 20, path("/tmp/a/SKILL.md", None, None))
        ));
        assert!(has(
            "● Edit(src/main.rs:12)",
            (7, 21, path("src/main.rs", Some(12), None))
        ));
        assert!(has(
            "Bash(ls ~/notes)",
            (8, 15, path("~/notes", None, None))
        ));
        assert_eq!(
            kinds("docs/a_(b).md"),
            [(0, 13, path("docs/a_(b).md", None, None))],
            "a bracket inside a path stays"
        );

        let disk = tempfile::tempdir()?;
        std::fs::write(disk.path().join("SKILL.md"), "")?;
        std::fs::write(disk.path().join("notes_(draft).md"), "")?;
        let resolved = |line: &str| -> Vec<PathBuf> {
            find(line)
                .into_iter()
                .filter_map(|found| found.kind.target(|text| resolve(text, Some(disk.path()))))
                .filter_map(|target| match target {
                    Target::File { path, .. } => Some(path),
                    Target::Url(_) => None,
                })
                .collect()
        };
        let skill = disk.path().join("SKILL.md");
        assert_eq!(resolved(&format!("Read({})", skill.display())), [skill]);
        assert_eq!(
            resolved("notes_(draft).md"),
            [disk.path().join("notes_(draft).md")]
        );
        Ok(())
    }

    #[test]
    fn hyperlinks_open_web_addresses_and_local_files() {
        assert_eq!(
            Target::of_uri("https://x.io"),
            Some(Target::Url("https://x.io".into()))
        );
        assert_eq!(
            Target::of_uri("file://localhost/tmp/a%20b.txt"),
            Some(Target::File {
                path: "/tmp/a b.txt".into(),
                line: None,
                column: None
            })
        );
        assert_eq!(Target::of_uri("file://other/tmp/x"), None);
        assert_eq!(Target::of_uri("mailto:a@b"), None);
    }

    #[test]
    fn relative_paths_resolve_against_the_folder() {
        let here = Path::new(env!("CARGO_MANIFEST_DIR"));
        assert_eq!(
            resolve("Cargo.toml", Some(here)),
            Some(here.join("Cargo.toml"))
        );
        assert_eq!(resolve("no-such-file.rs", Some(here)), None);
        assert_eq!(resolve("Cargo.toml", None), None);
    }
}
