//! A start from Finder, the Dock or Spotlight: no folder, `/` as the current
//! directory, launchd's short `PATH` and no `LANG`.

use std::{
    os::unix::process::{CommandExt, parent_id},
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{Context, Result};

use crate::desktop::agents::launch;

/// Whether launchd started this process from an app bundle.
pub(crate) fn started() -> bool {
    parent_id() == 1 && crate::app::executable().is_ok_and(|exe| bundled(&exe))
}

fn bundled(exe: &Path) -> bool {
    exe.parent()
        .is_some_and(|dir| dir.ends_with("Contents/MacOS"))
}

/// Start over in this same process, so the Dock keeps its icon: `limora HOME`
/// with the login shell's `PATH`. Returns only when that fails.
pub(crate) fn restart() -> Result<()> {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .context("HOME is not set")?;
    let mut command = Command::new(crate::app::executable()?);
    command.arg(&home).current_dir(&home);
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into());
    if let Some(path) = launch::login_path(&shell) {
        command.env("PATH", path);
    }
    if ["LC_ALL", "LC_CTYPE", "LANG"]
        .iter()
        .all(|name| std::env::var_os(name).is_none())
    {
        command.env("LANG", language());
    }
    Err(command.exec()).context("start again on the home folder")
}

/// The system's language as a locale, as Terminal sets it.
fn language() -> String {
    let chosen = Command::new("/usr/bin/defaults")
        .args(["read", "-g", "AppleLocale"])
        .output()
        .ok()
        .and_then(|output| locale(&String::from_utf8_lossy(&output.stdout)));
    chosen
        .filter(|name| Path::new("/usr/share/locale").join(name).is_dir())
        .unwrap_or_else(|| "en_US.UTF-8".into())
}

/// `en_GB@currency=EUR` as `en_GB.UTF-8`.
fn locale(apple: &str) -> Option<String> {
    let name = apple.trim().split('@').next()?;
    let plain = !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    plain.then(|| format!("{name}.UTF-8"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_program_inside_an_app_is_bundled() {
        assert!(bundled(Path::new(
            "/Applications/Limora.app/Contents/MacOS/limora"
        )));
        assert!(!bundled(Path::new("/usr/local/bin/limora")));
    }

    #[test]
    fn the_system_language_becomes_a_locale() {
        assert_eq!(locale("en_GB\n").as_deref(), Some("en_GB.UTF-8"));
        assert_eq!(
            locale("de_DE@currency=CHF\n").as_deref(),
            Some("de_DE.UTF-8")
        );
        assert_eq!(locale("../x"), None);
        assert_eq!(locale(""), None);
    }
}
