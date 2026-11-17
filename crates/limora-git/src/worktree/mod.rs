mod create;
mod list;
mod remove;

pub use create::{Branches, branches, check_branch, create, folder, slug};
pub use list::{belongs, identity, list, main_checkout};
pub use remove::{Check, Removed, check, delete_branch, remove};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Worktree {
    pub path: PathBuf,
    pub main: bool,
    pub bare: bool,
    pub branch: Option<String>,
    pub head: Option<String>,
    pub locked: bool,
    pub prunable: bool,
}

impl Worktree {
    pub fn detached(&self) -> bool {
        self.branch.is_none() && self.head.is_some()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listing {
    pub common: PathBuf,
    pub worktrees: Vec<Worktree>,
    pub complete: bool,
}

impl Listing {
    pub fn main(&self) -> Option<&Worktree> {
        self.worktrees
            .iter()
            .find(|worktree| worktree.main && !worktree.bare)
    }

    pub fn checkouts(&self) -> impl Iterator<Item = &Worktree> {
        self.worktrees.iter().filter(|worktree| !worktree.bare)
    }

    pub fn holding(&self, path: &Path) -> Option<&Worktree> {
        self.checkouts()
            .filter(|worktree| path.starts_with(&worktree.path))
            .max_by_key(|worktree| worktree.path.components().count())
    }
}
