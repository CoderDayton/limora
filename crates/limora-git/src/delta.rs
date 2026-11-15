use crate::filter::Filters;
use gix::{
    bstr::{BStr, BString, ByteSlice},
    hash::ObjectId,
    index::{
        State,
        entry::{Mode as IndexMode, Stage},
    },
    status::{
        index_worktree::Item,
        plumbing::index_as_worktree::{Change, EntryStatus},
    },
};
use std::{
    borrow::Cow,
    cell::RefCell,
    cmp::Ordering,
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Status {
    Added,
    Deleted,
    Modified,
    Renamed,
    Ignored,
    Untracked,
    Typechange,
    Conflicted,
}

pub(crate) type Pair = (BString, BString);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    File,
    Executable,
    Link,
    Commit,
    Tree,
}

impl Mode {
    fn from_index(mode: IndexMode) -> Mode {
        if mode == IndexMode::FILE_EXECUTABLE {
            Mode::Executable
        } else if mode == IndexMode::SYMLINK {
            Mode::Link
        } else if mode == IndexMode::COMMIT {
            Mode::Commit
        } else if mode == IndexMode::DIR {
            Mode::Tree
        } else {
            Mode::File
        }
    }

    fn kind(self) -> u8 {
        match self {
            Mode::File | Mode::Executable => 0,
            Mode::Link => 1,
            Mode::Commit => 2,
            Mode::Tree => 3,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Side {
    pub path: BString,
    pub mode: Option<Mode>,
    pub id: Option<ObjectId>,
    pub workdir: bool,
    pub dirty: bool,
}

impl Side {
    fn absent(path: &BStr) -> Side {
        Side {
            path: path.to_owned(),
            mode: None,
            id: None,
            workdir: false,
            dirty: false,
        }
    }

    fn entry(path: &BStr, mode: IndexMode, id: ObjectId) -> Side {
        Side {
            path: path.to_owned(),
            mode: Some(Mode::from_index(mode)),
            id: Some(id),
            workdir: false,
            dirty: false,
        }
    }

    fn disk(path: &BStr, mode: Mode) -> Side {
        Side {
            path: path.to_owned(),
            mode: Some(mode),
            id: None,
            workdir: true,
            dirty: false,
        }
    }

    pub(crate) fn blob(&self) -> bool {
        matches!(self.mode, Some(Mode::File | Mode::Executable))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Delta {
    pub status: Status,
    pub old: Side,
    pub new: Side,
}

impl Delta {
    pub(crate) fn path(&self) -> &BStr {
        match self.status {
            Status::Added | Status::Renamed => self.new.path.as_ref(),
            _ => self.old.path.as_ref(),
        }
    }

    fn added(path: &BStr, new: Side) -> Delta {
        Delta {
            status: Status::Added,
            old: Side::absent(path),
            new,
        }
    }

    fn deleted(path: &BStr, old: Side) -> Delta {
        Delta {
            status: Status::Deleted,
            old,
            new: Side::absent(path),
        }
    }
}

pub(crate) fn text(error: impl std::fmt::Display) -> String {
    error.to_string()
}

pub(crate) fn tree(
    repo: &gix::Repository,
    tree: Option<ObjectId>,
) -> Result<gix::index::File, String> {
    match tree.filter(|id| !id.is_empty_tree()) {
        Some(id) => repo.index_from_tree(&id).map_err(text),
        None => Ok(gix::index::File::from_state(
            State::new(repo.object_hash()),
            PathBuf::new(),
        )),
    }
}

pub(crate) fn head_tree(repo: &gix::Repository) -> Option<ObjectId> {
    repo.head_tree_id().ok().map(|id| id.detach())
}

pub(crate) fn head(repo: &gix::Repository) -> Result<gix::index::File, String> {
    tree(repo, head_tree(repo))
}

fn conflict(old: Option<&gix::index::Entry>, path: &BStr, stage: &gix::index::Entry) -> Delta {
    Delta {
        status: Status::Conflicted,
        old: old.map_or_else(
            || Side::absent(path),
            |entry| Side::entry(path, entry.mode, entry.id),
        ),
        new: Side::entry(path, stage.mode, stage.id),
    }
}

fn past(entries: &[gix::index::Entry], state: &State, mut at: usize, path: &BStr) -> usize {
    while at < entries.len() && entries[at].path(state) == path {
        at += 1;
    }
    at
}

pub(crate) fn join(old: &State, new: &State, typechange: bool) -> Vec<Delta> {
    let (olds, news) = (old.entries(), new.entries());
    let (mut i, mut j) = (0, 0);
    let mut out = Vec::new();
    while i < olds.len() || j < news.len() {
        let a = olds.get(i).map(|entry| (entry.path(old), entry));
        let b = news.get(j).map(|entry| (entry.path(new), entry));
        match (a, b) {
            (Some((path, a)), b) if b.is_none_or(|(other, _)| path < other) => {
                out.push(Delta::deleted(path, Side::entry(path, a.mode, a.id)));
                i += 1;
            }
            (a, Some((path, b))) if a.is_none_or(|(other, _)| path < other) => {
                if b.stage() == Stage::Unconflicted {
                    out.push(Delta::added(path, Side::entry(path, b.mode, b.id)));
                    j += 1;
                } else {
                    out.push(conflict(None, path, b));
                    j = past(news, new, j, path);
                }
            }
            (Some((path, a)), Some((_, b))) => {
                i += 1;
                if b.stage() != Stage::Unconflicted {
                    out.push(conflict(Some(a), path, b));
                    j = past(news, new, j, path);
                    continue;
                }
                j += 1;
                compare(&mut out, path, a, b, typechange);
            }
            _ => break,
        }
    }
    out
}

fn compare(
    out: &mut Vec<Delta>,
    path: &BStr,
    a: &gix::index::Entry,
    b: &gix::index::Entry,
    typechange: bool,
) {
    let (old, new) = (
        Side::entry(path, a.mode, a.id),
        Side::entry(path, b.mode, b.id),
    );
    let kinds = (
        Mode::from_index(a.mode).kind(),
        Mode::from_index(b.mode).kind(),
    );
    if kinds.0 != kinds.1 && !typechange {
        out.push(Delta::deleted(path, old));
        out.push(Delta::added(path, new));
    } else if kinds.0 != kinds.1 {
        out.push(Delta {
            status: Status::Typechange,
            old,
            new,
        });
    } else if a.id != b.id || a.mode != b.mode {
        out.push(Delta {
            status: Status::Modified,
            old,
            new,
        });
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Untracked {
    No,
    Collapsed,
    Files,
}

pub(crate) fn worktree(
    repo: &gix::Repository,
    index: &gix::worktree::Index,
    untracked: Untracked,
    ignored: bool,
    typechange: bool,
    mut pairs: Option<&mut Vec<Pair>>,
) -> Result<Vec<Delta>, String> {
    use gix::dir::walk::EmissionMode;
    let platform = repo
        .status(gix::progress::Discard)
        .map_err(text)?
        .index(gix::worktree::IndexPersistedOrInMemory::Persisted(
            index.clone(),
        ))
        .index_worktree_rewrites(pairs.as_ref().and_then(|_| rewrites(repo, false)))
        .index_worktree_submodules(gix::status::Submodule::AsConfigured { check_dirty: false })
        .dirwalk_options(|options| {
            options
                .emit_ignored(ignored.then_some(EmissionMode::CollapseDirectory))
                .emit_empty_directories(ignored)
        })
        .untracked_files(match untracked {
            Untracked::No => gix::status::UntrackedFiles::None,
            Untracked::Collapsed => gix::status::UntrackedFiles::Collapsed,
            Untracked::Files => gix::status::UntrackedFiles::Files,
        });
    let mut out = Vec::new();
    let mut conflicted = HashSet::new();
    for item in platform
        .into_index_worktree_iter(Vec::<BString>::new())
        .map_err(text)?
    {
        match item.map_err(text)? {
            Item::Modification {
                entry,
                rela_path,
                status,
                ..
            } => modification(
                &mut out,
                &mut conflicted,
                &entry,
                rela_path.as_ref(),
                status,
                typechange,
            ),
            Item::DirectoryContents { entry, .. } => out.extend(directory(entry)),
            Item::Rewrite {
                source:
                    gix::status::index_worktree::RewriteSource::RewriteFromIndex {
                        source_entry,
                        source_rela_path,
                        ..
                    },
                dirwalk_entry,
                copy: false,
                ..
            } => moved(
                &mut out,
                pairs.as_deref_mut(),
                &source_entry,
                source_rela_path,
                dirwalk_entry,
            ),
            Item::Rewrite { .. } => {}
        }
    }
    if ignored {
        out = inside_ignored(repo, index, out)?;
    }
    out.sort_by(|a, b| {
        let added = |delta: &Delta| delta.status == Status::Added;
        a.old.path.cmp(&b.old.path).then(added(a).cmp(&added(b)))
    });
    Ok(out)
}

fn directory(entry: gix::dir::Entry) -> Option<Delta> {
    use gix::dir::entry::{Kind, Property, Status as Walk};
    let status = match entry.status {
        Walk::Untracked if entry.property == Some(Property::EmptyDirectory) => Status::Ignored,
        Walk::Untracked => Status::Untracked,
        Walk::Ignored(_) => Status::Ignored,
        _ => return None,
    };
    let mut path = entry.rela_path;
    let mode = match entry.disk_kind {
        Some(Kind::Directory | Kind::Repository) => {
            path.push(b'/');
            Mode::Tree
        }
        Some(Kind::Symlink) => Mode::Link,
        _ => Mode::File,
    };
    Some(Delta {
        status,
        old: Side::absent(path.as_ref()),
        new: Side::disk(path.as_ref(), mode),
    })
}

pub(crate) fn tracks_under(index: &State, dir: &BStr) -> bool {
    let mut prefix = dir.to_owned();
    prefix.push(b'/');
    let entries = index.entries();
    let at = entries.partition_point(|entry| entry.path(index) < prefix.as_bstr());
    entries
        .get(at)
        .is_some_and(|entry| entry.path(index).starts_with(&prefix))
}

fn inside_ignored(
    repo: &gix::Repository,
    index: &State,
    deltas: Vec<Delta>,
) -> Result<Vec<Delta>, String> {
    let top = repo.workdir().map(Path::to_owned).unwrap_or_default();
    let mut excludes = repo
        .excludes(
            index,
            None,
            gix::worktree::stack::state::ignore::Source::WorktreeThenIdMappingIfNotSkipped,
        )
        .map_err(text)?;
    let mut known: HashMap<BString, bool> = HashMap::new();
    let mut excluded = |dir: &BStr| -> bool {
        if let Some(&answer) = known.get(dir) {
            return answer;
        }
        let answer = excludes
            .at_entry(dir, Some(IndexMode::DIR))
            .is_ok_and(|platform| platform.is_excluded());
        known.insert(dir.to_owned(), answer);
        answer
    };
    let mut out = Vec::with_capacity(deltas.len());
    for delta in deltas {
        if delta.status != Status::Ignored {
            out.push(delta);
            continue;
        }
        let path = delta.new.path.as_bstr();
        if let Some(dir) = path.strip_suffix(b"/").map(ByteSlice::as_bstr) {
            if tracks_under(index, dir) {
                expand(&top, index, dir, &mut out);
            } else {
                out.push(delta);
            }
            continue;
        }
        let hidden = path
            .iter()
            .enumerate()
            .filter(|&(_, &byte)| byte == b'/')
            .any(|(at, _)| excluded(path[..at].as_bstr()));
        if !hidden {
            out.push(delta);
        }
    }
    Ok(out)
}

fn expand(top: &Path, index: &State, dir: &BStr, out: &mut Vec<Delta>) {
    let Ok(read) = std::fs::read_dir(top.join(native(dir))) else {
        return;
    };
    let mut children: Vec<_> = read
        .flatten()
        .filter(|child| child.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|child| {
            let mut path = dir.to_owned();
            path.push(b'/');
            path.extend_from_slice(&bytes(Path::new(&child.file_name())));
            path
        })
        .collect();
    children.sort();
    for child in children {
        if tracks_under(index, child.as_bstr()) {
            expand(top, index, child.as_bstr(), out);
            continue;
        }
        let mut path = child;
        path.push(b'/');
        out.push(Delta {
            status: Status::Ignored,
            old: Side::absent(path.as_ref()),
            new: Side::disk(path.as_ref(), Mode::Tree),
        });
    }
}

fn modification(
    out: &mut Vec<Delta>,
    conflicted: &mut HashSet<BString>,
    entry: &gix::index::Entry,
    path: &BStr,
    status: EntryStatus<(), gix::submodule::Status>,
    typechange: bool,
) {
    let old = Side::entry(path, entry.mode, entry.id);
    match status {
        EntryStatus::Conflict { entries, .. } => {
            if !conflicted.insert(path.to_owned()) {
                return;
            }
            let stage = entries[1]
                .as_ref()
                .or(entries[0].as_ref())
                .or(entries[2].as_ref());
            out.push(Delta {
                status: Status::Conflicted,
                old: stage.map_or_else(
                    || Side::absent(path),
                    |stage| Side::entry(path, stage.mode, stage.id),
                ),
                new: Side::disk(path, old.mode.unwrap_or(Mode::File)),
            });
        }
        EntryStatus::Change(Change::Removed) => out.push(Delta::deleted(path, old)),
        EntryStatus::Change(Change::Type { worktree_mode }) => {
            let new = Side::disk(path, Mode::from_index(worktree_mode));
            if typechange {
                out.push(Delta {
                    status: Status::Typechange,
                    old,
                    new,
                });
            } else {
                out.push(Delta::deleted(path, old));
                out.push(Delta::added(path, new));
            }
        }
        EntryStatus::Change(Change::Modification {
            executable_bit_changed,
            ..
        }) => {
            let mode = match (old.mode, executable_bit_changed) {
                (Some(Mode::File), true) => Mode::Executable,
                (Some(Mode::Executable), true) => Mode::File,
                (mode, _) => mode.unwrap_or(Mode::File),
            };
            out.push(Delta {
                status: Status::Modified,
                new: Side::disk(path, mode),
                old,
            });
        }
        EntryStatus::Change(Change::SubmoduleModification(submodule)) => out.push(Delta {
            status: Status::Modified,
            new: Side {
                id: submodule.checked_out_head_id.or(old.id),
                dirty: dirty(&submodule),
                ..Side::disk(path, Mode::Commit)
            },
            old,
        }),
        EntryStatus::NeedsUpdate(_) | EntryStatus::IntentToAdd => {}
    }
}

fn dirty(submodule: &gix::submodule::Status) -> bool {
    let tracked = |change: &gix::status::Item| {
        !matches!(
            change,
            gix::status::Item::IndexWorktree(Item::DirectoryContents { .. })
        )
    };
    submodule
        .changes
        .as_ref()
        .is_some_and(|changes| changes.iter().any(tracked))
}

fn moved(
    out: &mut Vec<Delta>,
    pairs: Option<&mut Vec<Pair>>,
    entry: &gix::index::Entry,
    from: BString,
    to: gix::dir::Entry,
) {
    out.push(Delta::deleted(
        from.as_ref(),
        Side::entry(from.as_ref(), entry.mode, entry.id),
    ));
    if let Some(pairs) = pairs {
        pairs.push((from, to.rela_path.clone()));
    }
    out.extend(directory(to));
}

pub(crate) fn rewrites(repo: &gix::Repository, status: bool) -> Option<gix::diff::Rewrites> {
    let config = repo.config_snapshot();
    let keys = |name: &str| {
        let own = status.then(|| format!("status.{name}"));
        own.into_iter().chain([format!("diff.{name}")])
    };
    let enabled = keys("renames")
        .find_map(|key| config.boolean(key.as_str()))
        .unwrap_or(true);
    let limit = keys("renameLimit")
        .find_map(|key| config.integer(key.as_str()))
        .and_then(|limit| usize::try_from(limit).ok());
    enabled.then(|| {
        let default = gix::diff::Rewrites::default();
        gix::diff::Rewrites {
            limit: limit.unwrap_or(default.limit),
            ..default
        }
    })
}

pub(crate) fn track(
    rewrites: Option<gix::diff::Rewrites>,
) -> gix::status::tree_index::TrackRenames {
    use gix::status::tree_index::TrackRenames;
    rewrites.map_or(TrackRenames::Disabled, TrackRenames::Given)
}

pub(crate) fn index_renames(
    repo: &gix::Repository,
    index: &State,
    renames: gix::status::tree_index::TrackRenames,
) -> Vec<Pair> {
    use gix::diff::index::ChangeRef;
    let mut pairs = Vec::new();
    let Some(tree) = head_tree(repo) else {
        return pairs;
    };
    let _ = repo.tree_index_status(&tree, index, None, renames, |change, _, _| {
        if let ChangeRef::Rewrite {
            source_location,
            location,
            copy: false,
            ..
        } = change
        {
            pairs.push((source_location.into_owned(), location.into_owned()));
        }
        Ok(std::ops::ControlFlow::Continue(()))
    });
    pairs
}

pub(crate) fn tree_renames(
    repo: &gix::Repository,
    parent: Option<&gix::Tree<'_>>,
    tree: ObjectId,
) -> Vec<Pair> {
    use gix::object::tree::diff::{Action, Change};
    let mut pairs = Vec::new();
    let Ok(new) = repo.find_tree(tree) else {
        return pairs;
    };
    let empty = repo.empty_tree();
    let Some(rewrites) = rewrites(repo, false) else {
        return pairs;
    };
    let Ok(mut changes) = parent.unwrap_or(&empty).changes() else {
        return pairs;
    };
    changes.options(|options| {
        options.track_rewrites(Some(rewrites));
    });
    let _ = changes.for_each_to_obtain_tree(&new, |change| {
        if let Change::Rewrite {
            source_location,
            location,
            copy: false,
            ..
        } = change
        {
            pairs.push((source_location.to_owned(), location.to_owned()));
        }
        Ok(Action::Continue(()))
    });
    pairs
}

pub(crate) fn pair(deltas: &mut Vec<Delta>, pairs: &[Pair]) {
    if pairs.is_empty() {
        return;
    }
    let mut gone: HashMap<&BStr, usize> = HashMap::new();
    let mut arrived: HashMap<&BStr, usize> = HashMap::new();
    for (at, delta) in deltas.iter().enumerate() {
        match delta.status {
            Status::Deleted => gone.insert(delta.old.path.as_ref(), at),
            Status::Added | Status::Untracked => arrived.insert(delta.new.path.as_ref(), at),
            _ => None,
        };
    }
    let mut moves = Vec::new();
    for (from, to) in pairs {
        if let (Some(&source), Some(&target)) =
            (gone.get(from.as_bstr()), arrived.get(to.as_bstr()))
        {
            moves.push((source, target));
        }
    }
    let mut dropped = vec![false; deltas.len()];
    for (source, target) in moves {
        if dropped[source] {
            continue;
        }
        deltas[target].old = deltas[source].old.clone();
        deltas[target].status = Status::Renamed;
        dropped[source] = true;
    }
    let mut at = 0;
    deltas.retain(|_| {
        at += 1;
        !dropped[at - 1]
    });
    deltas.sort_by(|a, b| a.path().cmp(b.path()).then(a.status.cmp(&b.status)));
}

fn combine(staged: Delta, unstaged: Delta) -> Option<Delta> {
    match (staged.status, unstaged.status) {
        (_, Status::Conflicted) => Some(unstaged),
        (Status::Conflicted | Status::Deleted, _) => Some(staged),
        (Status::Untracked | Status::Ignored, _) => Some(unstaged),
        (Status::Added, Status::Deleted) => None,
        (kind, now) => Some(Delta {
            status: if now == Status::Deleted { now } else { kind },
            old: Side {
                mode: staged.old.mode,
                id: staged.old.id,
                workdir: staged.old.workdir,
                ..unstaged.old
            },
            new: unstaged.new,
        }),
    }
}

fn compose(staged: Vec<Pair>, unstaged: Vec<Pair>) -> Vec<Pair> {
    let mut onward: HashMap<BString, BString> = unstaged.into_iter().collect();
    let mut out: Vec<Pair> = staged
        .into_iter()
        .map(|(from, to)| {
            let to = onward.remove(&to).unwrap_or(to);
            (from, to)
        })
        .collect();
    out.extend(onward);
    out
}

pub(crate) fn merge(a: Vec<Delta>, b: Vec<Delta>) -> Vec<Delta> {
    let mut out = Vec::with_capacity(a.len().max(b.len()));
    let (mut a, mut b) = (a.into_iter().peekable(), b.into_iter().peekable());
    loop {
        let order = match (a.peek(), b.peek()) {
            (None, None) => break,
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (Some(x), Some(y)) => x.old.path.cmp(&y.old.path),
        };
        let delta = match order {
            Ordering::Less => a.next(),
            Ordering::Greater => b.next(),
            Ordering::Equal => a.next().zip(b.next()).and_then(|(x, y)| combine(x, y)),
        };
        out.extend(delta);
    }
    out
}

pub(crate) fn uncommitted(
    repo: &gix::Repository,
    untracked: Untracked,
    renames: bool,
) -> Result<Vec<Delta>, String> {
    let head = head(repo)?;
    let index = repo.index_or_empty().map_err(text)?;
    let staged = join(&head, &index, false);
    let mut moved = Vec::new();
    let unstaged = worktree(
        repo,
        &index,
        untracked,
        false,
        false,
        renames.then_some(&mut moved),
    )?;
    let mut deltas = merge(staged, unstaged);
    if let Some(rewrites) = rewrites(repo, false).filter(|_| renames) {
        let staged = index_renames(repo, &index, track(Some(rewrites)));
        pair(&mut deltas, &compose(staged, moved));
    }
    Ok(deltas)
}

pub(crate) struct Reader<'r> {
    pub repo: &'r gix::Repository,
    pub top: PathBuf,
    filters: RefCell<Option<Option<Filters>>>,
}

impl<'r> Reader<'r> {
    pub(crate) fn new(repo: &'r gix::Repository, top: PathBuf) -> Reader<'r> {
        Reader {
            repo,
            top,
            filters: RefCell::new(None),
        }
    }

    fn filters<T>(&self, apply: impl FnOnce(&mut Filters) -> T) -> Option<T> {
        let mut slot = self.filters.borrow_mut();
        slot.get_or_insert_with(|| Filters::new(self.repo))
            .as_mut()
            .map(apply)
    }

    pub(crate) fn data(&self, side: &Side) -> Option<Vec<u8>> {
        let data = self.content(side)?;
        if !side.workdir || !side.blob() {
            return Some(data);
        }
        let mut data = Some(data);
        let converted = self.filters(|filters| {
            data.take()
                .map(|raw| filters.clean(self.repo, side.path.as_ref(), raw))
        });
        converted.flatten().or(data)
    }

    pub(crate) fn binary(&self, side: &Side, data: &[u8]) -> bool {
        self.filters(|filters| filters.attributes.binary(self.repo, side.path.as_ref()))
            .flatten()
            .unwrap_or_else(|| crate::diff::binary(data))
    }

    pub(crate) fn path(&self, path: &BStr) -> PathBuf {
        self.top.join(native(path))
    }

    pub(crate) fn content(&self, side: &Side) -> Option<Vec<u8>> {
        let mode = side.mode?;
        let dirty = if side.dirty { "-dirty" } else { "" };
        let submodule = |id: Option<ObjectId>| {
            id.map(|id| format!("Subproject commit {id}{dirty}\n").into_bytes())
                .unwrap_or_default()
        };
        if side.workdir {
            let path = self.path(side.path.as_ref());
            return match mode {
                Mode::Tree => Some(Vec::new()),
                Mode::Commit => Some(submodule(side.id)),
                Mode::Link => std::fs::read_link(&path)
                    .ok()
                    .map(|target| bytes(&target).into()),
                Mode::File | Mode::Executable => std::fs::read(&path).ok(),
            };
        }
        if mode == Mode::Commit {
            return Some(submodule(side.id));
        }
        let object = self.repo.find_object(side.id?).ok()?;
        Some(object.detach().data)
    }

    pub(crate) fn counts(&self, delta: &Delta) -> (usize, usize) {
        if delta.status == Status::Conflicted {
            return (0, 0);
        }
        let old = self.data(&delta.old).unwrap_or_default();
        let new = self.data(&delta.new).unwrap_or_default();
        if self.binary(&delta.old, &old) || self.binary(&delta.new, &new) {
            return (0, 0);
        }
        crate::diff::counts(&old, &new)
    }
}

pub(crate) fn native(path: &BStr) -> PathBuf {
    gix::path::from_bstr(path)
        .map(Cow::into_owned)
        .unwrap_or_else(|_| PathBuf::from(path.to_str_lossy().as_ref()))
}

pub(crate) fn bytes(path: &Path) -> BString {
    gix::path::into_bstr(path)
        .map(Cow::into_owned)
        .unwrap_or_else(|_| path.to_string_lossy().as_bytes().into())
}

pub(crate) fn within(path: &BStr, inside: &Path) -> bool {
    let inside = bytes(inside);
    path.strip_prefix(inside.as_slice())
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(b"/"))
}
