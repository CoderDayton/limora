use super::{Badge, Git};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug)]
pub struct Entry {
    pub path: PathBuf,
    pub name: String,
    pub depth: usize,
    pub directory: bool,
    pub expanded: bool,
    pub ignored: bool,
    pub badge: Option<Badge>,
}

/// Directories first, then files, each alphabetically; expanded folders inline.
pub(super) fn files(cwd: &Path, git: &Git, expanded: &HashSet<PathBuf>) -> Vec<Entry> {
    const LIMIT: usize = 2000;
    let mut entries = Vec::new();
    let mut stack = vec![(cwd.to_path_buf(), 0usize)];
    while let Some((directory, depth)) = stack.pop() {
        let mut children: Vec<(String, PathBuf, bool)> = std::fs::read_dir(&directory)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| entry.file_name() != ".git")
            .map(|entry| {
                let dir = entry.file_type().is_ok_and(|kind| kind.is_dir());
                (
                    entry.file_name().to_string_lossy().into_owned(),
                    entry.path(),
                    dir,
                )
            })
            .collect();
        children.sort_by(|a, b| {
            b.2.cmp(&a.2)
                .then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase()))
        });
        // Insert after the parent so the stack walk keeps tree order.
        let at = entries
            .iter()
            .position(|entry: &Entry| entry.path == directory)
            .map_or(0, |index| index + 1);
        let block: Vec<Entry> = children
            .into_iter()
            .map(|(name, path, directory)| Entry {
                expanded: directory && expanded.contains(&path),
                // Outside a repository, dotfiles stand in for ignored entries.
                ignored: git.ignored(&path) || !git.repository && name.starts_with('.'),
                badge: git.badge(&path, directory),
                name,
                path,
                depth,
                directory,
            })
            .collect();
        for entry in block.iter().filter(|entry| entry.expanded) {
            stack.push((entry.path.clone(), depth + 1));
        }
        entries.splice(at..at, block);
        if entries.len() > LIMIT {
            entries.truncate(LIMIT);
            break;
        }
    }
    entries
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_tree_lists_folders_first_and_nests_expanded_ones() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        std::fs::create_dir(root.path().join("src"))?;
        std::fs::write(root.path().join("src/lib.rs"), "")?;
        std::fs::write(root.path().join("README.md"), "")?;
        std::fs::write(root.path().join(".env"), "")?;
        let expanded = HashSet::from([root.path().join("src")]);
        let names: Vec<_> = files(root.path(), &Git::default(), &expanded)
            .into_iter()
            .map(|entry| (entry.name, entry.depth, entry.ignored))
            .collect();
        assert_eq!(
            names,
            [
                ("src".into(), 0, false),
                ("lib.rs".into(), 1, false),
                (".env".into(), 0, true),
                ("README.md".into(), 0, false),
            ]
        );
        Ok(())
    }
}
