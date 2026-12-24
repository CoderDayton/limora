use gix::{Repository, hash::ObjectId, refs::FullNameRef, remote::Direction};
use std::path::{Path, PathBuf};

pub(crate) fn repository(cwd: &Path) -> Option<Repository> {
    let repo = gix::discover(cwd).ok()?;
    repo.workdir()?;
    Some(repo)
}

pub(crate) fn workdir(repo: &Repository) -> Option<PathBuf> {
    let top = repo.workdir()?;
    Some(std::fs::canonicalize(top).unwrap_or_else(|_| top.components().collect()))
}

pub fn toplevel(cwd: &Path) -> Option<PathBuf> {
    workdir(&repository(cwd)?)
}

pub fn init(dir: &Path) -> Result<(), crate::Error> {
    crate::cli::run(dir, &["init", "--quiet"]).map(drop)
}

pub(crate) fn upstream(repo: &Repository, branch: &FullNameRef) -> Option<ObjectId> {
    let local = repo
        .branch_remote_name(branch.shorten(), Direction::Fetch)
        .is_some_and(|remote| remote.as_bstr() == ".");
    let tracking = if local {
        repo.branch_remote_ref_name(branch, Direction::Fetch)?
            .ok()?
    } else {
        repo.branch_remote_tracking_ref_name(branch, Direction::Fetch)?
            .ok()?
    };
    let reference = repo.find_reference(tracking.as_ref()).ok()?;
    reference.target().try_id().map(ToOwned::to_owned)
}

pub(crate) fn parents(commit: &gix::Commit<'_>) -> Vec<ObjectId> {
    let repo = commit.repo();
    let shallow = repo
        .shallow_commits()
        .ok()
        .flatten()
        .is_some_and(|shallow| shallow.contains(&commit.id));
    if shallow {
        return Vec::new();
    }
    commit.parent_ids().map(|id| id.detach()).collect()
}

pub(crate) fn parent_tree<'repo>(commit: &gix::Commit<'repo>) -> Option<gix::Tree<'repo>> {
    let parent = *parents(commit).first()?;
    commit.repo().find_commit(parent).ok()?.tree().ok()
}

pub(crate) fn branch(repo: &Repository) -> Option<gix::refs::FullName> {
    let head = repo.head().ok()?;
    let name = head.referent_name()?;
    (name.category() == Some(gix::refs::Category::LocalBranch) && !head.is_unborn())
        .then(|| name.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn init_makes_the_folder_a_repository() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(toplevel(dir.path()), None);
        init(dir.path()).unwrap();
        assert_eq!(
            toplevel(dir.path()),
            Some(dir.path().canonicalize().unwrap())
        );
    }
}
