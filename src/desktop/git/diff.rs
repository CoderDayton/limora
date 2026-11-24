//! What changed, line by line: the uncommitted work or one commit, per file.
//! Every line of a changed file is kept, so the view can fold unchanged
//! stretches and open them again. Read off the UI thread.
use crate::desktop::{
    editor::core::{
        LineType, Rope,
        syntax::{Limits, Run, SyntaxCache},
    },
    workspace::Badge,
};
use limora_git::diff;
pub use limora_git::diff::{CommitInfo, Kind, Source, in_history};
use std::{
    ops::Range,
    path::{Path, PathBuf},
};

/// Lines longer than this are marked changed whole, not word by word.
const MAX_WORD_LINE: usize = 1_000;

/// One diff: its files and, for a commit, what it says about itself.
#[derive(Clone, Debug, Default)]
pub struct Changes {
    pub commit: Option<CommitInfo>,
    pub files: Vec<FileDiff>,
    /// Files past [`diff::MAX_FILES`], left out.
    pub more: usize,
}

#[derive(Clone, Debug)]
pub struct FileDiff {
    pub path: PathBuf,
    /// The path from the repository's top, and the old one for a rename.
    pub name: String,
    pub renamed_from: Option<String>,
    pub badge: Badge,
    pub added: usize,
    pub removed: usize,
    pub body: Body,
}

#[derive(Clone, Debug)]
pub enum Body {
    Lines(Vec<Line>),
    Binary,
    TooLarge,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub kind: Kind,
    /// 1-based numbers on each side; the side a line is missing from has none.
    pub old: Option<u32>,
    pub new: Option<u32>,
    pub text: String,
    /// Byte ranges that differ from the paired line on the other side.
    pub words: Vec<Range<usize>>,
    pub colours: Vec<Run>,
}

#[cfg(test)]
pub fn read(cwd: &Path, source: &Source, ignore_whitespace: bool) -> Result<Changes, String> {
    let mut changes = read_plain(cwd, source, ignore_whitespace)?;
    colour(&mut changes);
    Ok(changes)
}

pub fn colour(changes: &mut Changes) {
    let threads = std::thread::available_parallelism()
        .map_or(1, |n| n.get().min(8))
        .min(changes.files.len());
    let queue = std::sync::Mutex::new(changes.files.iter_mut());
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| colour_files(&queue));
        }
    });
}

fn colour_files<'a>(queue: &std::sync::Mutex<std::slice::IterMut<'a, FileDiff>>) {
    loop {
        let Some(file) = queue.lock().unwrap_or_else(|e| e.into_inner()).next() else {
            return;
        };
        if let Body::Lines(lines) = &mut file.body {
            colour_lines(lines, &file.path);
        }
    }
}

pub fn read_plain(cwd: &Path, source: &Source, ignore_whitespace: bool) -> Result<Changes, String> {
    let changes = diff::read(cwd, source, ignore_whitespace)?;
    Ok(Changes {
        commit: changes.commit,
        files: changes.files.into_iter().map(file).collect(),
        more: changes.more,
    })
}

fn file(file: diff::File) -> FileDiff {
    let body = match file.body {
        diff::Body::Lines(lines) => {
            let mut lines: Vec<Line> = lines
                .into_iter()
                .map(|line| Line {
                    kind: line.kind,
                    old: line.old,
                    new: line.new,
                    text: line.text,
                    words: Vec::new(),
                    colours: Vec::new(),
                })
                .collect();
            pair_words(&mut lines);
            Body::Lines(lines)
        }
        diff::Body::Binary => Body::Binary,
        diff::Body::TooLarge => Body::TooLarge,
    };
    FileDiff {
        path: file.path,
        name: file.name,
        renamed_from: file.renamed_from,
        badge: file.badge,
        added: file.added,
        removed: file.removed,
        body,
    }
}

fn colour_lines(lines: &mut [Line], path: &Path) {
    let language = crate::desktop::views::file::language(path);
    for side in [Kind::Removed, Kind::Added] {
        // Each side read as its own file; unchanged lines take the new side's.
        let rows: Vec<usize> = (0..lines.len())
            .filter(|&at| matches!(lines[at].kind, Kind::Same) || lines[at].kind == side)
            .collect();
        let mut text = String::new();
        for &at in &rows {
            text.push_str(&lines[at].text);
            text.push('\n');
        }
        let rope = Rope::from(text.as_str());
        let mut cache = SyntaxCache::new(language.clone(), Limits::default());
        let count = rope.len_lines(LineType::LF);
        let Ok(coloured) = cache.render(&rope, 0..count, || false) else {
            continue;
        };
        for (row, runs) in coloured {
            if let Some(&at) = rows.get(row)
                && (lines[at].kind == side || side == Kind::Added)
            {
                lines[at].colours = runs.as_ref().clone();
            }
        }
    }
}

/// Pair each run of removed lines with the added run right after it, line
/// by line, and mark the words that differ.
fn pair_words(lines: &mut [Line]) {
    let mut at = 0;
    while at < lines.len() {
        if lines[at].kind != Kind::Removed {
            at += 1;
            continue;
        }
        let removed = at..run_end(lines, at, Kind::Removed);
        let added = removed.end..run_end(lines, removed.end, Kind::Added);
        for (old, new) in removed.clone().zip(added.clone()) {
            let (a, b) = changed_words(&lines[old].text, &lines[new].text);
            lines[old].words = a;
            lines[new].words = b;
        }
        at = added.end.max(removed.end);
    }
}

pub(crate) fn common_ends<T: PartialEq>(a: &[T], b: &[T]) -> (usize, usize) {
    let start = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let end = a[start..]
        .iter()
        .rev()
        .zip(b[start..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    (start, end)
}

pub(crate) fn run_end(lines: &[Line], from: usize, kind: Kind) -> usize {
    (from..lines.len())
        .find(|&at| lines[at].kind != kind)
        .unwrap_or(lines.len())
}

/// The byte ranges of `old` and of `new` outside their longest common run
/// of words, spaces and symbols.
pub fn changed_words(old: &str, new: &str) -> (Vec<Range<usize>>, Vec<Range<usize>>) {
    if old.len() > MAX_WORD_LINE || new.len() > MAX_WORD_LINE {
        return (whole(old), whole(new));
    }
    let (a, b) = (tokens(old), tokens(new));
    // Longest common subsequence, filled from the ends.
    let width = b.len() + 1;
    let mut table = vec![0u16; (a.len() + 1) * width];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            table[i * width + j] = if old[a[i].clone()] == new[b[j].clone()] {
                table[(i + 1) * width + j + 1] + 1
            } else {
                table[(i + 1) * width + j].max(table[i * width + j + 1])
            };
        }
    }
    let (mut left, mut right) = (Vec::new(), Vec::new());
    let (mut i, mut j) = (0, 0);
    while i < a.len() || j < b.len() {
        if i < a.len() && j < b.len() && old[a[i].clone()] == new[b[j].clone()] {
            i += 1;
            j += 1;
        } else if j < b.len()
            && (i == a.len() || table[i * width + j + 1] >= table[(i + 1) * width + j])
        {
            push_range(&mut right, b[j].clone());
            j += 1;
        } else {
            push_range(&mut left, a[i].clone());
            i += 1;
        }
    }
    (left, right)
}

/// All of `text` as one range; none when empty.
fn whole(text: &str) -> Vec<Range<usize>> {
    (!text.is_empty())
        .then_some(0..text.len())
        .into_iter()
        .collect()
}

/// Add a range, joining it to the last when they touch.
fn push_range(ranges: &mut Vec<Range<usize>>, range: Range<usize>) {
    match ranges.last_mut() {
        Some(last) if last.end == range.start => last.end = range.end,
        _ => ranges.push(range),
    }
}

/// Runs of word characters, runs of whitespace, and each other character.
fn tokens(text: &str) -> Vec<Range<usize>> {
    let class = |ch: char| {
        if ch.is_alphanumeric() || ch == '_' {
            0
        } else if ch.is_whitespace() {
            1
        } else {
            2
        }
    };
    let mut tokens: Vec<Range<usize>> = Vec::new();
    let mut last = None;
    for (at, ch) in text.char_indices() {
        let kind = class(ch);
        match tokens.last_mut() {
            Some(token) if last == Some(kind) && kind != 2 => token.end = at + ch.len_utf8(),
            _ => tokens.push(at..at + ch.len_utf8()),
        }
        last = Some(kind);
    }
    tokens
}

#[cfg(test)]
// Expected ranges read clearest as literals like `[0..1]`.
#[allow(clippy::single_range_in_vec_init)]
mod tests {
    use super::*;

    fn git(dir: &Path, args: &[&str]) -> anyhow::Result<()> {
        let status = std::process::Command::new("git")
            .current_dir(dir)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .args(["-c", "user.name=Ada", "-c", "user.email=ada@example.com"])
            .args(args)
            .output()?;
        anyhow::ensure!(status.status.success(), "git {args:?} failed");
        Ok(())
    }

    fn commit(dir: &Path, files: &[(&str, &str)]) -> anyhow::Result<String> {
        for (file, text) in files {
            std::fs::write(dir.join(file), text)?;
            git(dir, &["add", "--", file])?;
        }
        git(dir, &["commit", "-q", "-m", "edit a"])?;
        let head = std::process::Command::new("git")
            .current_dir(dir)
            .args(["rev-parse", "HEAD"])
            .output()?;
        Ok(String::from_utf8(head.stdout)?.trim().to_owned())
    }

    fn shape(lines: &[Line]) -> Vec<(Kind, Option<u32>, Option<u32>, &str)> {
        lines
            .iter()
            .map(|line| (line.kind, line.old, line.new, line.text.as_str()))
            .collect()
    }

    #[test]
    fn a_commit_lists_every_line_with_both_numbers() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        git(dir.path(), &["init", "-q"])?;
        commit(dir.path(), &[("a.rs", "a\nb\nc\n")])?;
        let id = commit(dir.path(), &[("a.rs", "a\nB\nc\nd\n")])?;
        let changes = read(dir.path(), &Source::Commit(id), false).map_err(anyhow::Error::msg)?;
        assert_eq!(changes.commit.as_ref().unwrap().summary, "edit a");
        let file = &changes.files[0];
        assert_eq!(
            (file.name.as_str(), file.added, file.removed),
            ("a.rs", 2, 1)
        );
        let Body::Lines(lines) = &file.body else {
            panic!("no lines");
        };
        use Kind::*;
        assert_eq!(
            shape(lines),
            [
                (Same, Some(1), Some(1), "a"),
                (Removed, Some(2), None, "b"),
                (Added, None, Some(2), "B"),
                (Same, Some(3), Some(3), "c"),
                (Added, None, Some(4), "d"),
            ]
        );
        assert_eq!(lines[1].words, [0..1]);
        Ok(())
    }

    #[test]
    fn uncommitted_has_new_files_and_can_ignore_whitespace() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        git(dir.path(), &["init", "-q"])?;
        commit(dir.path(), &[("a.rs", "let a = 1;\n")])?;
        std::fs::write(dir.path().join("a.rs"), "let  a = 1;\n")?;
        std::fs::write(dir.path().join("new.rs"), "fn main() {}\n")?;
        let changes = read(dir.path(), &Source::Uncommitted, false).map_err(anyhow::Error::msg)?;
        let names: Vec<_> = changes
            .files
            .iter()
            .map(|f| (f.name.as_str(), f.badge))
            .collect();
        assert_eq!(names, [("a.rs", Badge::Modified), ("new.rs", Badge::Added)]);
        let Body::Lines(lines) = &changes.files[1].body else {
            panic!("no lines");
        };
        // The new file is coloured: `fn` is a keyword.
        assert!(lines[0].colours.iter().any(|run| run.bytes == (0..2)));
        let blind = read(dir.path(), &Source::Uncommitted, true).map_err(anyhow::Error::msg)?;
        assert_eq!((blind.files[0].added, blind.files[0].removed), (0, 0));
        Ok(())
    }

    #[test]
    fn changed_words_are_what_differs() {
        assert_eq!(
            changed_words("let x = 1;", "let y = 1;"),
            (vec![4..5], vec![4..5])
        );
        assert_eq!(
            changed_words("Host libSystem and a libc++", "Host libSystem"),
            (vec![14..27], vec![])
        );
        assert_eq!(changed_words("", "new"), (vec![], vec![0..3]));
    }
}
