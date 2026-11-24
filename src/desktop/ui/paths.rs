//! Path text for display: home as `~`, and shortening to a character budget.
use std::path::{Path, PathBuf};

/// `path` with the home directory written as `~`.
pub(crate) fn tilde(path: &Path) -> String {
    match std::env::var_os("HOME").map(PathBuf::from) {
        Some(home) => match path.strip_prefix(&home) {
            Ok(rest) if rest.as_os_str().is_empty() => "~".into(),
            Ok(rest) => format!("~/{}", rest.display()),
            Err(_) => path.display().to_string(),
        },
        None => path.display().to_string(),
    }
}

pub(crate) fn expand(text: &str) -> PathBuf {
    let home = || std::env::var_os("HOME").map(PathBuf::from);
    match text.strip_prefix('~') {
        Some("") => home().unwrap_or_else(|| PathBuf::from(text)),
        Some(rest) if rest.starts_with('/') => match home() {
            Some(home) => home.join(rest.trim_start_matches('/')),
            None => PathBuf::from(text),
        },
        _ => PathBuf::from(text),
    }
}

/// Fit a `/`-separated path into `max` characters, keeping its first part and
/// as many trailing folders as fit: `~/Documents/code/limora` → `~/…/limora`.
/// A last folder too long on its own keeps its end: `…ry-long-name`.
pub(crate) fn shorten(path: &str, max: usize) -> String {
    let width = |text: &str| text.chars().count();
    if width(path) <= max {
        return path.to_owned();
    }
    let parts: Vec<&str> = path.split('/').collect();
    let head = format!("{}/…", parts[0]);
    let mut tail = String::new();
    for part in parts[1..].iter().rev() {
        let next = format!("/{part}{tail}");
        if width(&head) + width(&next) > max {
            break;
        }
        tail = next;
    }
    if !tail.is_empty() {
        return head + &tail;
    }
    let last = parts[parts.len() - 1];
    let skip = width(last).saturating_sub(max.saturating_sub(1));
    format!("…{}", last.chars().skip(skip).collect::<String>())
}

#[cfg(test)]
mod tests {
    use super::{expand, shorten};
    use std::path::PathBuf;

    #[test]
    fn a_leading_tilde_is_home_and_nothing_else_changes() {
        let home = PathBuf::from(std::env::var_os("HOME").expect("HOME is set"));
        assert_eq!(expand("~"), home);
        assert_eq!(expand("~/a/b"), home.join("a/b"));
        assert_eq!(expand("~other/a"), PathBuf::from("~other/a"));
        assert_eq!(expand("/srv/w"), PathBuf::from("/srv/w"));
        assert_eq!(expand("rel/~"), PathBuf::from("rel/~"));
    }

    #[test]
    fn short_paths_are_kept_whole() {
        assert_eq!(shorten("~/code/limora", 20), "~/code/limora");
        assert_eq!(shorten("/", 20), "/");
    }

    #[test]
    fn long_paths_keep_the_root_and_the_folders_that_fit() {
        for (path, max, want) in [
            (
                "~/Documents/.projects_alt/limora",
                24,
                "~/…/.projects_alt/limora",
            ),
            ("~/Documents/.projects_alt/limora", 23, "~/…/limora"),
            ("/usr/share/zsh/site-functions", 22, "/…/zsh/site-functions"),
        ] {
            let short = shorten(path, max);
            assert_eq!(short, want, "{path} in {max}");
            assert!(short.chars().count() <= max);
        }
    }

    #[test]
    fn an_overlong_last_folder_keeps_its_end() {
        assert_eq!(shorten("~/a-very-long-folder-name", 10), "…lder-name");
        assert_eq!(shorten("single-long-name", 6), "…-name");
    }
}
