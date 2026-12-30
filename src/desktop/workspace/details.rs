//! What the sidebar says about linked worktrees beyond git's own list. Read
//! apart from the refresh, so a slow folder never holds the sidebar up.
use super::{Space, Worktree, makers};
use crate::desktop::spaces::{self as store, Maker};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime},
};

/// How long a worktree's changed files stay as read.
const FRESH: Duration = Duration::from_secs(10);
/// An agent may write its transcript a little after it runs a command, so a
/// worktree this young is looked up again.
const YOUNG: Duration = Duration::from_secs(120);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Detail {
    /// Files changed and not committed.
    pub changed: usize,
    /// Its last commit's message.
    pub subject: Option<String>,
    pub made: Option<SystemTime>,
}

struct Seen {
    at: Instant,
    head: Option<String>,
    detail: Detail,
}

/// Kept between reads.
#[derive(Default)]
pub struct Details {
    seen: HashMap<PathBuf, Seen>,
    /// Worktrees looked up in a transcript for good.
    searched: HashSet<(PathBuf, SystemTime, PathBuf)>,
    owned: HashSet<(PathBuf, SystemTime)>,
}

/// When a linked worktree was made: git writes its `.git` file once.
fn made(worktree: &Path) -> Option<SystemTime> {
    let meta = std::fs::metadata(worktree.join(".git")).ok()?;
    meta.created().or_else(|_| meta.modified()).ok()
}

impl Details {
    /// Each linked worktree's details, and whether a maker was newly saved.
    pub fn read(&mut self, root: &Path, spaces: &[Space]) -> (HashMap<PathBuf, Detail>, bool) {
        let mut details = HashMap::new();
        let mut found = false;
        for space in spaces {
            let linked = space.worktrees.iter().skip(1);
            for worktree in linked.filter(|worktree| !worktree.hidden) {
                let detail = self.detail(worktree);
                found |= self.claim(root, space, worktree, detail.made);
                details.insert(worktree.path.clone(), detail);
            }
        }
        self.seen.retain(|path, _| path.exists());
        (details, found)
    }

    fn detail(&mut self, worktree: &Worktree) -> Detail {
        let known = self.seen.get(&worktree.path);
        let same = known.filter(|seen| seen.head == worktree.head);
        if let Some(seen) = same.filter(|seen| seen.at.elapsed() < FRESH) {
            return seen.detail.clone();
        }
        let detail = Detail {
            changed: limora_git::status(&worktree.path, false).changed,
            subject: match same {
                Some(seen) => seen.detail.subject.clone(),
                None => limora_git::log::subject(&worktree.path),
            },
            made: made(&worktree.path),
        };
        self.seen.insert(
            worktree.path.clone(),
            Seen {
                at: Instant::now(),
                head: worktree.head.clone(),
                detail: detail.clone(),
            },
        );
        detail
    }

    /// Save the agent that made a temporary worktree, once one is found.
    fn claim(
        &mut self,
        root: &Path,
        space: &Space,
        worktree: &Worktree,
        made: Option<SystemTime>,
    ) -> bool {
        let Some(made) = made.filter(|_| worktree.temporary && worktree.maker.is_none()) else {
            return false;
        };
        if self.owned.contains(&(worktree.path.clone(), made)) {
            return false;
        }
        let young = made.elapsed().is_ok_and(|age| age < YOUNG);
        let mut best: Option<(u64, Maker)> = None;
        for session in &space.sessions {
            let Some(conversation) = &session.conversation else {
                continue;
            };
            let Some(transcript) = &conversation.transcript else {
                continue;
            };
            let key = (worktree.path.clone(), made, transcript.clone());
            if self.searched.contains(&key) {
                continue;
            }
            if let Some(at) = makers::added(transcript, &worktree.path, made)
                && best.as_ref().is_none_or(|(before, _)| at > *before)
            {
                let maker = Maker {
                    session: session.selector.clone(),
                    conversation: Some(conversation.id.clone()),
                };
                best = Some((at, maker));
            }
            if !young {
                self.searched.insert(key);
            }
        }
        let Some((_, maker)) = best else {
            return false;
        };
        self.owned.insert((worktree.path.clone(), made));
        store::change_space(root, &space.path, |saved| {
            saved.made_by(&worktree.path, maker);
        })
        .is_ok()
    }
}
