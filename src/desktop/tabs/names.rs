//! Tab labels: a custom name, else the program's title, else the program.
//! Custom names live in `<root>/tab-names.json`; the coordinator ignores files.
use anyhow::Result;
use std::{collections::HashMap, fs, path::Path};

const FILE: &str = "tab-names.json";

pub(crate) fn load(root: &Path) -> HashMap<String, String> {
    fs::read(root.join(FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

pub(crate) fn save(root: &Path, names: &HashMap<String, String>) -> Result<()> {
    crate::desktop::replace_file(
        &root.join(FILE),
        &serde_json::to_vec_pretty(names)?,
        "tab names",
    )
}

/// The session `replaced` leads to from `old`, through any in between.
pub(crate) fn successor<'a>(replaced: &'a HashMap<String, String>, old: &'a str) -> &'a str {
    let mut now = old;
    // Bounded, so a damaged chain cannot loop.
    for _ in 0..replaced.len() {
        now = replaced.get(now).map_or(now, String::as_str);
    }
    now
}

/// Move the names of replaced sessions to the ones that continue them, if
/// `listed`. True when one moved.
pub(crate) fn follow(
    names: &mut HashMap<String, String>,
    replaced: &HashMap<String, String>,
    listed: impl Fn(&str) -> bool,
) -> bool {
    let moves: Vec<(String, String)> = names
        .keys()
        .map(|old| (old.clone(), successor(replaced, old).to_owned()))
        .filter(|(old, new)| old != new && listed(new))
        .collect();
    for (old, new) in &moves {
        if let Some(name) = names.remove(old) {
            // One given since stays.
            names.entry(new.clone()).or_insert(name);
        }
    }
    !moves.is_empty()
}

/// The label to show. Titles that are only a path are skipped.
pub(crate) fn label<'a>(
    custom: Option<&'a str>,
    title: Option<&'a str>,
    program: &'a str,
) -> &'a str {
    let usable = |text: &&str| !text.trim().is_empty();
    custom
        .filter(usable)
        .or_else(|| title.filter(usable).filter(|title| !path_like(title)))
        .unwrap_or(program)
        .trim()
}

/// `~/src`, `/tmp`, `user@host:~/src`.
fn path_like(title: &str) -> bool {
    let title = title.trim();
    let tail = title
        .split_once(':')
        .filter(|(head, _)| head.contains('@') && !head.contains(' '))
        .map_or(title, |(_, tail)| tail.trim());
    (tail.starts_with('/') || tail.starts_with('~')) && !tail.contains(' ')
}

/// A title without the ` | folder` Codex appends for the session's folder.
pub(crate) fn without_folder<'a>(title: &'a str, cwd: &Path) -> &'a str {
    cwd.file_name()
        .and_then(|folder| folder.to_str())
        .and_then(|folder| title.strip_suffix(folder)?.strip_suffix(" | "))
        .unwrap_or(title)
}

/// A title without the braille spinner frame Codex turns at its start: the
/// row has its own spinner, and a title that changes ten times a second
/// redraws the chrome as often.
pub(crate) fn without_spinner(title: &str) -> &str {
    title.trim_start_matches(|ch: char| {
        ('\u{2800}'..='\u{28ff}').contains(&ch) || ch.is_whitespace()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turning_braille_frame_is_cut_from_titles() {
        assert_eq!(without_spinner("⠹ Fix tests"), "Fix tests");
        assert_eq!(without_spinner("⠼"), "");
        assert_eq!(without_spinner("Fix ⠹ tests"), "Fix ⠹ tests");
    }

    #[test]
    fn the_folder_is_cut_from_agent_titles() {
        let cwd = Path::new("/src/limora");
        assert_eq!(without_folder("Fix tests | limora", cwd), "Fix tests");
        assert_eq!(
            without_folder("Fix tests | other", cwd),
            "Fix tests | other"
        );
        assert_eq!(without_folder("limora", cwd), "limora");
    }

    #[test]
    fn custom_name_wins_then_title_then_program() {
        assert_eq!(label(Some("api"), Some("Claude Code"), "zsh"), "api");
        assert_eq!(label(None, Some("Claude Code"), "zsh"), "Claude Code");
        assert_eq!(label(Some("  "), None, "zsh"), "zsh");
    }

    #[test]
    fn path_titles_fall_back_to_the_program() {
        for title in [
            "~/Documents/limora",
            "/tmp",
            "vii@host:~/src",
            "vii@host: /etc",
        ] {
            assert_eq!(label(None, Some(title), "zsh"), "zsh", "{title}");
        }
        assert_eq!(label(None, Some("vim ~/notes.md"), "zsh"), "vim ~/notes.md");
        assert_eq!(
            label(None, Some("Fix: /tmp issue"), "zsh"),
            "Fix: /tmp issue"
        );
    }

    #[test]
    fn a_name_follows_its_session_to_the_one_that_continues_it() {
        let map = |pairs: &[(&str, &str)]| -> HashMap<String, String> {
            pairs
                .iter()
                .map(|(from, to)| ((*from).to_owned(), (*to).to_owned()))
                .collect()
        };
        let replaced = map(&[("a", "b"), ("b", "c"), ("d", "gone"), ("e", "f")]);
        let mut names = map(&[
            ("a", "api"),
            ("d", "db"),
            ("e", "old"),
            ("f", "new"),
            ("g", "git"),
        ]);
        let listed = |name: &str| name != "gone";
        assert!(follow(&mut names, &replaced, listed));
        let moved = map(&[("c", "api"), ("d", "db"), ("f", "new"), ("g", "git")]);
        assert_eq!(names, moved);
        assert!(!follow(&mut names, &replaced, listed));
    }

    #[test]
    fn names_round_trip_and_missing_file_is_empty() {
        let root = tempfile::tempdir().unwrap();
        assert!(load(root.path()).is_empty());
        let names = HashMap::from([("a".to_owned(), "api".to_owned())]);
        save(root.path(), &names).unwrap();
        assert_eq!(load(root.path()), names);
    }
}
