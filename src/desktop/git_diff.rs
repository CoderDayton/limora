//! What changed, line by line: the uncommitted work or one commit, per file.
//! Every line of a changed file is kept, so the view can fold unchanged
//! stretches and open them again. Read off the UI thread.
use super::{
    editor::core::{
        LineType, Rope,
        syntax::{Limits, Run, SyntaxCache},
    },
    workspace::Badge,
};
use git2::{Delta, Diff, DiffFindOptions, DiffOptions, Oid, Patch, Repository};
use std::{
    ops::Range,
    path::{Path, PathBuf},
};

/// Files with more lines than this show their counts but no lines.
const MAX_LINES: usize = 20_000;
/// Most files read from one diff; the rest are counted.
const MAX_FILES: usize = 400;
/// Lines longer than this are marked changed whole, not word by word.
const MAX_WORD_LINE: usize = 1_000;

/// What a diff compares.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Source {
    /// The working tree, staged or not, against HEAD.
    Uncommitted,
    /// A commit against its first parent, by full id.
    Commit(String),
}

/// One diff: its files and, for a commit, what it says about itself.
#[derive(Clone, Debug, Default)]
pub struct Changes {
    pub commit: Option<CommitInfo>,
    pub files: Vec<FileDiff>,
    /// Files past [`MAX_FILES`], left out.
    pub more: usize,
}

#[derive(Clone, Debug)]
pub struct CommitInfo {
    pub short: String,
    pub summary: String,
    pub author: String,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Same,
    Added,
    Removed,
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

/// Read a diff in the repository holding `cwd`, optionally blind to
/// whitespace changes.
/// Whether a branch, tag or HEAD still reaches commit `id`; a rebase or
/// amend leaves the old commit outside. True when `cwd` is not a
/// repository, so nothing is judged gone that cannot be read.
pub fn in_history(cwd: &Path, id: &str) -> bool {
    let Ok(repo) = Repository::discover(cwd) else {
        return true;
    };
    let Ok(oid) = Oid::from_str(id) else {
        return false;
    };
    if repo.find_commit(oid).is_err() {
        return false;
    }
    let head = repo.head().ok().and_then(|head| head.target());
    let tips = repo.references().into_iter().flatten().flatten();
    let tips = tips.filter_map(|reference| reference.peel_to_commit().ok().map(|c| c.id()));
    head.into_iter()
        .chain(tips)
        .any(|tip| tip == oid || repo.graph_descendant_of(tip, oid).unwrap_or(false))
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
    let repo = Repository::discover(cwd).map_err(|_| "Not in a git repository".to_owned())?;
    let top = repo
        .workdir()
        .ok_or("The repository has no working tree")?
        .to_path_buf();
    let mut options = DiffOptions::new();
    // Every line of each file, so folds can open to the whole file.
    options
        .context_lines(u32::MAX / 2)
        .interhunk_lines(0)
        .ignore_whitespace(ignore_whitespace);
    let fail = |error: git2::Error| error.message().to_owned();
    let (mut diff, commit) = match source {
        Source::Uncommitted => {
            options
                .include_untracked(true)
                .recurse_untracked_dirs(true)
                .show_untracked_content(true);
            let head = repo.head().ok().and_then(|head| head.peel_to_tree().ok());
            let diff = repo
                .diff_tree_to_workdir_with_index(head.as_ref(), Some(&mut options))
                .map_err(fail)?;
            (diff, None)
        }
        Source::Commit(id) => {
            let oid = Oid::from_str(id).map_err(fail)?;
            let commit = repo.find_commit(oid).map_err(fail)?;
            let parent = commit.parent(0).ok().and_then(|parent| parent.tree().ok());
            let tree = commit.tree().map_err(fail)?;
            let diff = repo
                .diff_tree_to_tree(parent.as_ref(), Some(&tree), Some(&mut options))
                .map_err(fail)?;
            let (summary, author) = describe(&commit);
            let info = CommitInfo {
                short: id[..id.len().min(7)].to_owned(),
                summary,
                author,
            };
            (diff, Some(info))
        }
    };
    let _ = diff.find_similar(Some(
        DiffFindOptions::new().renames(true).for_untracked(true),
    ));
    let count = diff.deltas().len();
    let files = (0..count.min(MAX_FILES))
        .filter_map(|index| file(&diff, index, &top))
        .collect();
    Ok(Changes {
        commit,
        files,
        more: count.saturating_sub(MAX_FILES),
    })
}

fn file(diff: &Diff, index: usize, top: &Path) -> Option<FileDiff> {
    let delta = diff.get_delta(index)?;
    let badge = match delta.status() {
        Delta::Added | Delta::Copied | Delta::Untracked => Badge::Added,
        Delta::Deleted => Badge::Deleted,
        Delta::Modified | Delta::Renamed | Delta::Typechange => Badge::Modified,
        Delta::Conflicted => Badge::Conflicted,
        _ => return None,
    };
    let new = delta.new_file().path();
    let old = delta.old_file().path();
    let shown = new.or(old)?;
    let name = shown.to_string_lossy().into_owned();
    let renamed_from = (delta.status() == Delta::Renamed)
        .then(|| old.map(|old| old.to_string_lossy().into_owned()))
        .flatten();
    let patch = Patch::from_diff(diff, index).ok().flatten();
    let (added, removed) = patch
        .as_ref()
        .and_then(|patch| patch.line_stats().ok())
        .map_or((0, 0), |(_, added, removed)| (added, removed));
    let body = match patch {
        Some(patch) if !delta.flags().is_binary() => {
            lines(&patch).map_or(Body::TooLarge, |mut lines| {
                pair_words(&mut lines);
                Body::Lines(lines)
            })
        }
        _ => Body::Binary,
    };
    Some(FileDiff {
        path: top.join(shown),
        name,
        renamed_from,
        badge,
        added,
        removed,
        body,
    })
}

/// The patch's lines, or `None` past [`MAX_LINES`].
fn lines(patch: &Patch) -> Option<Vec<Line>> {
    let mut lines = Vec::new();
    for hunk in 0..patch.num_hunks() {
        let count = patch.num_lines_in_hunk(hunk).ok()?;
        if lines.len() + count > MAX_LINES {
            return None;
        }
        for at in 0..count {
            let line = patch.line_in_hunk(hunk, at).ok()?;
            let kind = match line.origin() {
                ' ' => Kind::Same,
                '+' => Kind::Added,
                '-' => Kind::Removed,
                // The "no newline at end of file" markers.
                _ => continue,
            };
            let text = String::from_utf8_lossy(line.content());
            lines.push(Line {
                kind,
                old: line.old_lineno(),
                new: line.new_lineno(),
                text: text.trim_end_matches(['\n', '\r']).to_owned(),
                words: Vec::new(),
                colours: Vec::new(),
            });
        }
    }
    Some(lines)
}

fn colour_lines(lines: &mut [Line], path: &Path) {
    let language = super::file_view::language(path);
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

pub(crate) fn describe(commit: &git2::Commit) -> (String, String) {
    let summary = commit
        .summary()
        .ok()
        .flatten()
        .unwrap_or_default()
        .to_owned();
    (
        summary,
        commit.author().name().unwrap_or_default().to_owned(),
    )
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
    use git2::Signature;

    fn commit(repo: &Repository, files: &[(&str, &str)]) -> anyhow::Result<String> {
        let top = repo.workdir().unwrap().to_path_buf();
        let mut index = repo.index()?;
        for (file, text) in files {
            std::fs::write(top.join(file), text)?;
            index.add_path(Path::new(file))?;
        }
        index.write()?;
        let tree = repo.find_tree(index.write_tree()?)?;
        let me = Signature::now("Ada", "ada@example.com")?;
        let parent = repo.head().ok().and_then(|head| head.peel_to_commit().ok());
        let parents: Vec<_> = parent.iter().collect();
        Ok(repo
            .commit(Some("HEAD"), &me, &me, "edit a", &tree, &parents)?
            .to_string())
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
        let repo = Repository::init(dir.path())?;
        commit(&repo, &[("a.rs", "a\nb\nc\n")])?;
        let id = commit(&repo, &[("a.rs", "a\nB\nc\nd\n")])?;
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
        let repo = Repository::init(dir.path())?;
        commit(&repo, &[("a.rs", "let a = 1;\n")])?;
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
    fn a_rewritten_commit_leaves_the_history() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let repo = Repository::init(dir.path())?;
        let first = commit(&repo, &[("a.rs", "1\n")])?;
        let second = commit(&repo, &[("a.rs", "2\n")])?;
        assert!(in_history(dir.path(), &first) && in_history(dir.path(), &second));
        // Amend the second, as a rebase rewrites it.
        let head = repo.head()?.peel_to_commit()?;
        head.amend(Some("HEAD"), None, None, None, Some("edit a again"), None)?;
        assert!(in_history(dir.path(), &first));
        assert!(!in_history(dir.path(), &second));
        let unknown = "0123456789abcdef0123456789abcdef01234567";
        assert!(!in_history(dir.path(), unknown));
        // Outside a repository nothing is judged gone.
        assert!(in_history(tempfile::tempdir()?.path(), &first));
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
