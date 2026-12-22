use crate::{
    delta::{self, Delta, Reader, Status, Untracked, text},
    status::Badge,
};
use gix::{
    bstr::ByteSlice,
    diff::blob::{Algorithm, Diff, InternedInput, Interner, Token},
    hash::ObjectId,
};
use std::{borrow::Cow, path::Path};

/// Files with more lines than this show their counts but no lines.
pub const MAX_LINES: usize = 20_000;
/// Most files read from one diff; the rest are counted.
pub const MAX_FILES: usize = 400;
const BINARY_CHECK: usize = 8000;

/// What a diff compares.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Source {
    /// The working tree, staged or not, against HEAD.
    Uncommitted,
    /// A commit against its first parent, by full id.
    Commit(String),
    /// One commit against another, by full ids.
    Range { base: String, head: String },
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Changes {
    pub commit: Option<CommitInfo>,
    pub files: Vec<File>,
    pub more: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitInfo {
    pub short: String,
    pub summary: String,
    pub author: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct File {
    pub path: std::path::PathBuf,
    pub name: String,
    pub renamed_from: Option<String>,
    pub badge: Badge,
    pub added: usize,
    pub removed: usize,
    pub body: Body,
}

#[derive(Clone, Debug, PartialEq, Eq)]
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
    pub old: Option<u32>,
    pub new: Option<u32>,
    pub text: String,
}

/// Whether a branch, tag or HEAD still reaches commit `id`; a rebase or
/// amend leaves the old commit outside. True when `cwd` is not a
/// repository, so nothing is judged gone that cannot be read.
pub fn in_history(cwd: &Path, id: &str) -> bool {
    let Ok(repo) = gix::discover(cwd) else {
        return true;
    };
    let Ok(oid) = ObjectId::from_hex(id.as_bytes()) else {
        return false;
    };
    if repo.find_commit(oid).is_err() {
        return false;
    }
    let mut tips: Vec<ObjectId> = repo
        .head_id()
        .ok()
        .map(|id| id.detach())
        .into_iter()
        .collect();
    if let Ok(references) = repo.references()
        && let Ok(all) = references.all()
    {
        tips.extend(
            all.flatten()
                .filter_map(|reference| commit_of(&repo, reference)),
        );
    }
    if tips.contains(&oid) {
        return true;
    }
    repo.rev_walk(tips)
        .all()
        .is_ok_and(|mut walk| walk.any(|info| info.is_ok_and(|info| info.id == oid)))
}

pub(crate) fn commit_of(repo: &gix::Repository, reference: gix::Reference<'_>) -> Option<ObjectId> {
    let id = reference.into_fully_peeled_id().ok()?.detach();
    (repo.find_header(id).ok()?.kind() == gix::object::Kind::Commit).then_some(id)
}

pub fn read(cwd: &Path, source: &Source, ignore_whitespace: bool) -> Result<Changes, String> {
    let repo = gix::discover(cwd).map_err(|_| "Not in a git repository".to_owned())?;
    let top = crate::repo::workdir(&repo).ok_or("The repository has no working tree")?;
    let reader = Reader::new(&repo, top);
    let (deltas, commit) = match source {
        Source::Uncommitted => (delta::uncommitted(&repo, Untracked::Files, true)?, None),
        Source::Commit(id) => {
            let oid = ObjectId::from_hex(id.as_bytes()).map_err(text)?;
            let commit = repo.find_commit(oid).map_err(text)?;
            let tree = commit.tree_id().map_err(text)?.detach();
            let parent = crate::repo::parent_tree(&commit);
            let pairs = delta::tree_renames(&repo, parent.as_ref(), tree);
            let old = delta::tree(&repo, parent.map(|tree| tree.id))?;
            let new = delta::tree(&repo, Some(tree))?;
            let (summary, author) = describe(&commit);
            let info = CommitInfo {
                short: id[..id.len().min(7)].to_owned(),
                summary,
                author,
            };
            let mut deltas = delta::join(&old, &new, false);
            delta::pair(&mut deltas, &pairs);
            (deltas, Some(info))
        }
        Source::Range { base, head } => {
            let tree = |id: &str| {
                let oid = ObjectId::from_hex(id.as_bytes()).map_err(text)?;
                repo.find_commit(oid).map_err(text)?.tree().map_err(text)
            };
            let (base, head) = (tree(base)?, tree(head)?);
            let pairs = delta::tree_renames(&repo, Some(&base), head.id);
            let old = delta::tree(&repo, Some(base.id))?;
            let new = delta::tree(&repo, Some(head.id))?;
            let mut deltas = delta::join(&old, &new, false);
            delta::pair(&mut deltas, &pairs);
            (deltas, None)
        }
    };
    let count = deltas.len();
    let files = deltas
        .iter()
        .take(MAX_FILES)
        .filter_map(|delta| file(&reader, delta, ignore_whitespace))
        .collect();
    Ok(Changes {
        commit,
        files,
        more: count.saturating_sub(MAX_FILES),
    })
}

fn file(reader: &Reader, delta: &Delta, blind: bool) -> Option<File> {
    let badge = match delta.status {
        Status::Added | Status::Untracked => Badge::Added,
        Status::Deleted => Badge::Deleted,
        Status::Modified | Status::Renamed | Status::Typechange => Badge::Modified,
        Status::Conflicted => Badge::Conflicted,
        Status::Ignored => return None,
    };
    let shown = delta.new.path.as_bstr();
    let renamed_from = (delta.status == Status::Renamed)
        .then(|| String::from_utf8_lossy(&delta.old.path).into_owned());
    let old = reader.data(&delta.old).unwrap_or_default();
    let new = reader.data(&delta.new).unwrap_or_default();
    let kept = matches!(delta.status, Status::Modified | Status::Typechange);
    if kept && delta.old.mode == delta.new.mode && old == new {
        return None;
    }
    let (added, removed, body) = if delta.status == Status::Conflicted {
        (0, 0, Body::Lines(Vec::new()))
    } else if reader.binary(&delta.old, &old) || reader.binary(&delta.new, &new) {
        (0, 0, Body::Binary)
    } else {
        let patch = patch(&old, &new, blind, true);
        let body = patch.lines.map_or(Body::TooLarge, Body::Lines);
        (patch.added, patch.removed, body)
    };
    Some(File {
        path: reader.path(shown),
        name: String::from_utf8_lossy(shown).into_owned(),
        renamed_from,
        badge,
        added,
        removed,
        body,
    })
}

pub(crate) fn describe(commit: &gix::Commit<'_>) -> (String, String) {
    let summary = commit
        .message_raw()
        .ok()
        .and_then(|message| String::from_utf8(subject(message)).ok())
        .unwrap_or_default();
    let author = commit
        .author()
        .ok()
        .and_then(|author| author.name.to_str().ok().map(str::to_owned))
        .unwrap_or_default();
    (summary, author)
}

fn subject(raw: &[u8]) -> Vec<u8> {
    let start = raw.iter().take_while(|&&byte| byte == b'\n').count();
    let mut paragraph: Vec<&[u8]> = Vec::new();
    for line in raw[start..].split(|&byte| byte == b'\n') {
        if !paragraph.is_empty() && line.iter().all(|&byte| blank(byte)) {
            break;
        }
        paragraph.push(line);
    }
    let joined = paragraph.join(&b'\n');
    let mut out = Vec::with_capacity(joined.len());
    let mut rest = joined.as_slice();
    while let Some(at) = rest.iter().position(|&byte| blank(byte)) {
        out.extend_from_slice(&rest[..at]);
        let run = rest[at..].iter().take_while(|&&byte| blank(byte)).count();
        let gap = &rest[at..at + run];
        rest = &rest[at + run..];
        if rest.is_empty() {
            break;
        }
        if gap.contains(&b'\n') {
            out.push(b' ');
        } else {
            out.extend_from_slice(gap);
        }
    }
    out.extend_from_slice(rest);
    out
}

pub(crate) fn binary(data: &[u8]) -> bool {
    data[..data.len().min(BINARY_CHECK)].contains(&0)
}

fn blank(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')
}

struct Patch {
    added: usize,
    removed: usize,
    lines: Option<Vec<Line>>,
}

fn intern<'a>(
    interner: &mut Interner<Cow<'a, [u8]>>,
    lines: &[&'a [u8]],
    blind: bool,
) -> Vec<Token> {
    lines
        .iter()
        .map(|line| {
            let key = if blind {
                Cow::Owned(line.iter().copied().filter(|&byte| !blank(byte)).collect())
            } else {
                Cow::Borrowed(*line)
            };
            interner.intern(key)
        })
        .collect()
}

fn line(kind: Kind, old: Option<u32>, new: Option<u32>, text: &[u8]) -> Line {
    Line {
        kind,
        old,
        new,
        text: String::from_utf8_lossy(text)
            .trim_end_matches(['\n', '\r'])
            .to_owned(),
    }
}

fn patch(old: &[u8], new: &[u8], blind: bool, keep: bool) -> Patch {
    let before: Vec<&[u8]> = old.split_inclusive(|&byte| byte == b'\n').collect();
    let after: Vec<&[u8]> = new.split_inclusive(|&byte| byte == b'\n').collect();
    let mut interner = Interner::new(before.len() + after.len());
    let input = InternedInput {
        before: intern(&mut interner, &before, blind),
        after: intern(&mut interner, &after, blind),
        interner,
    };
    let mut diff = Diff::compute(Algorithm::Myers, &input);
    let (added, removed) = (
        diff.count_additions() as usize,
        diff.count_removals() as usize,
    );
    if !keep || added + removed == 0 {
        return Patch {
            added,
            removed,
            lines: keep.then(Vec::new),
        };
    }
    diff.postprocess_no_heuristic(&input);
    let (mut i, mut j, mut markers) = (0, 0, 0);
    let (mut old_no, mut new_no) = (1u32, 1u32);
    let mut lines = Vec::with_capacity(before.len().max(after.len()) + added.min(removed));
    while i < before.len() || j < after.len() {
        let (kind, old, new, text) = if i < before.len() && diff.is_removed(i as u32) {
            i += 1;
            (Kind::Removed, true, false, before[i - 1])
        } else if j < after.len() && diff.is_added(j as u32) {
            j += 1;
            (Kind::Added, false, true, after[j - 1])
        } else if i < before.len() && j < after.len() {
            i += 1;
            j += 1;
            (Kind::Same, true, true, after[j - 1])
        } else {
            break;
        };
        let open = !text.ends_with(b"\n");
        markers += usize::from(open);
        let step = if open { 2 } else { 1 };
        lines.push(line(
            kind,
            old.then_some(old_no),
            new.then_some(new_no),
            text,
        ));
        old_no = old_no.saturating_add(if old { step } else { 0 });
        new_no = new_no.saturating_add(if new { step } else { 0 });
        if lines.len() + markers > MAX_LINES {
            return Patch {
                added,
                removed,
                lines: None,
            };
        }
    }
    Patch {
        added,
        removed,
        lines: Some(lines),
    }
}

pub(crate) fn counts(old: &[u8], new: &[u8]) -> (usize, usize) {
    let patch = patch(old, new, false, false);
    (patch.added, patch.removed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture::Repo;

    fn shape(lines: &[Line]) -> Vec<(Kind, Option<u32>, Option<u32>, &str)> {
        lines
            .iter()
            .map(|line| (line.kind, line.old, line.new, line.text.as_str()))
            .collect()
    }

    #[test]
    fn a_commit_lists_every_line_with_both_numbers() {
        let repo = Repo::init("main");
        repo.commit("edit a", &[("a.rs", Some("a\nb\nc\n"))]);
        let id = repo.commit("edit a", &[("a.rs", Some("a\nB\nc\nd\n"))]);
        let changes = read(&repo.top, &Source::Commit(id), false).expect("a diff");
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
    }

    #[test]
    fn a_rewritten_commit_leaves_the_history() {
        let repo = Repo::init("main");
        let first = repo.commit("edit a", &[("a.rs", Some("1\n"))]);
        let second = repo.commit("edit a", &[("a.rs", Some("2\n"))]);
        assert!(in_history(&repo.top, &first) && in_history(&repo.top, &second));
        repo.git(&["commit", "-q", "--amend", "-m", "edit a again"]);
        assert!(in_history(&repo.top, &first));
        assert!(!in_history(&repo.top, &second));
        let unknown = "0123456789abcdef0123456789abcdef01234567";
        assert!(!in_history(&repo.top, unknown));
        let outside = tempfile::tempdir().expect("a temp dir");
        assert!(in_history(outside.path(), &first));
    }
}
