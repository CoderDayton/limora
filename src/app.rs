//! `limora FOLDER`: open a folder as a space in the desktop window. Every
//! other command belongs to the core's `lc` binary.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use clap::{CommandFactory, Parser};

pub(crate) use limora_core::cli::start_session;
use limora_core::terminal::Size;

#[derive(Parser)]
#[command(version, about = "Limora — a desktop workspace for coding agents")]
struct Cli {
    /// Open FOLDER as a space in the desktop window, e.g. `limora .`.
    /// Starts the core (`lc`) in the data folder if it is not running.
    folder: Option<PathBuf>,
}

/// Runs the CLI.
pub fn run() -> Result<()> {
    match Cli::parse().folder {
        Some(folder) => open_folder(&folder),
        #[cfg(target_os = "macos")]
        None if crate::desktop::finder::started() => crate::desktop::finder::restart(),
        None => {
            Cli::command().print_help()?;
            println!();
            Ok(())
        }
    }
}

/// The session's directory name, which stays unique even if recordings share a UUID.
fn session_selector(started: &serde_json::Value) -> Result<String> {
    limora_core::api::Started::parse(started.clone())?.selector()
}

/// `limora FOLDER`: save it as a space, start a shell there, and open the
/// window detached so the terminal gets its prompt back.
/// Set on the detached copy of `limora PATH` that runs the window: the
/// session it opens on.
const WINDOW_SESSION: &str = "LIMORA_WINDOW_SESSION";

fn open_folder(folder: &Path) -> Result<()> {
    use std::os::unix::process::CommandExt;
    use std::process::Stdio;

    let root = limora_core::default_root()?;
    limora_core::storage::create_root(&root)
        .with_context(|| format!("create {}", root.display()))?;
    // The same limits the core reads from `ROOT/core.json`.
    limora_core::limits::init(&root)?;
    if let Some(selector) = std::env::var_os(WINDOW_SESSION) {
        // In the window's process, which outlives the sync's thread.
        crate::desktop::sync_agent_hooks();
        return crate::desktop::run(&root, &selector.to_string_lossy(), folder);
    }
    ensure_core(&root)?;
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let folder = crate::desktop::launch_space(&root, folder, home.as_deref())?;
    if crate::desktop::show_folder(&root, &folder) {
        return Ok(());
    }
    // No window is open: the layout reopens as General says, and panes
    // whose shells died with the machine come back before one opens on them.
    crate::desktop::apply_startup(&root, &folder);
    crate::desktop::revive_saved(&root);
    // A live shell already there is reused; else one starts.
    let selector = match crate::desktop::folder_session(&root, &folder) {
        Some(selector) => selector,
        None => session_selector(&start_session(
            &root,
            Some(folder.clone()),
            Size::new(80, 24)?,
            None,
            crate::desktop::new_pane_command(),
        )?)?,
    };
    // No terminal waits for a start from Finder, and the Dock follows this process.
    #[cfg(target_os = "macos")]
    if crate::desktop::finder::started() {
        crate::desktop::sync_agent_hooks();
        return crate::desktop::run(&root, &selector, &folder);
    }
    // The window runs in a detached copy, so the terminal gets its prompt back.
    std::process::Command::new(executable()?)
        .arg(&folder)
        .env(WINDOW_SESSION, selector)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .context("open the window")?;
    Ok(())
}

/// This executable, past any link to it: macOS reports the link, and an app
/// only counts as one when started inside its bundle.
pub(crate) fn executable() -> std::io::Result<PathBuf> {
    let exe = std::env::current_exe()?;
    Ok(exe.canonicalize().unwrap_or(exe))
}

/// The core binary: `lc` beside this executable, else the first `lc` on PATH.
pub(crate) fn core_binary() -> PathBuf {
    executable()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join("lc")))
        .filter(|path| path.is_file())
        .unwrap_or_else(|| PathBuf::from("lc"))
}

/// Start `lc serve` in the background unless a core already answers, such
/// as the systemd service. A second core exits on the root's lock.
fn ensure_core(root: &Path) -> Result<()> {
    if std::os::unix::net::UnixStream::connect(root.join("core.sock")).is_ok() {
        return Ok(());
    }
    let core = core_binary();
    limora_core::cli::service::spawn(&core, root).with_context(|| {
        format!(
            "no core at {}; install limora-core so `lc` is next to `limora` or on PATH",
            core.display()
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bare_path_opens_the_window() {
        let cli = Cli::try_parse_from(["limora", "."]).unwrap();
        assert_eq!(cli.folder, Some(PathBuf::from(".")));
    }

    #[test]
    fn core_commands_are_not_part_of_the_window_binary() {
        // A name that looks like a core command is just a folder.
        let cli = Cli::try_parse_from(["limora", "sessions"]).unwrap();
        assert_eq!(cli.folder, Some(PathBuf::from("sessions")));
        assert!(Cli::try_parse_from(["limora", "sessions", "/tmp/x"]).is_err());
    }
}
