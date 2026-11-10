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

/// `$XDG_DATA_HOME/limora`, else `~/.local/share/limora`.
fn data_root(xdg: Option<PathBuf>, home: Option<PathBuf>) -> Result<PathBuf> {
    let base = match xdg.filter(|path| path.is_absolute()) {
        Some(path) => path,
        None => home
            .filter(|path| path.is_absolute())
            .context("HOME is not set")?
            .join(".local/share"),
    };
    Ok(base.join("limora"))
}

/// `limora FOLDER`: save it as a space, start a shell there, and open the
/// window detached so the terminal gets its prompt back.
/// Set on the detached copy of `limora PATH` that runs the window: the
/// session it opens on.
const WINDOW_SESSION: &str = "LIMORA_WINDOW_SESSION";

fn open_folder(folder: &Path) -> Result<()> {
    use std::os::unix::{fs::DirBuilderExt, process::CommandExt};
    use std::process::Stdio;

    let root = data_root(
        std::env::var_os("XDG_DATA_HOME").map(PathBuf::from),
        std::env::var_os("HOME").map(PathBuf::from),
    )?;
    if !root.is_dir() {
        if let Some(parent) = root.parent() {
            std::fs::create_dir_all(parent)?;
        }
        // The core refuses a root others can read.
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&root)
            .with_context(|| format!("create {}", root.display()))?;
    }
    // The same limits the core reads from `ROOT/core.json`.
    limora_core::limits::init(&root)?;
    if let Some(selector) = std::env::var_os(WINDOW_SESSION) {
        return crate::desktop::run(&root, &selector.to_string_lossy(), folder);
    }
    ensure_core(&root)?;
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let folder = crate::desktop::launch_space(&root, folder, home.as_deref())?;
    if crate::desktop::show_folder(&root, &folder) {
        return Ok(());
    }
    // A live shell already there is reused; else one starts.
    let selector = match crate::desktop::folder_session(&root, &folder) {
        Some(selector) => selector,
        None => session_selector(&start_session(
            &root,
            Some(folder.clone()),
            Size::new(80, 24)?,
            None,
            Vec::new(),
        )?)?,
    };
    // The window runs in a detached copy, so the terminal gets its prompt back.
    std::process::Command::new(std::env::current_exe()?)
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

/// The core binary: `lc` beside this executable, else the first `lc` on PATH.
fn core_binary() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join("lc")))
        .filter(|path| path.is_file())
        .unwrap_or_else(|| PathBuf::from("lc"))
}

/// Start `lc core ROOT` in the background unless one already answers,
/// such as the systemd service. A second core exits on the root's lock.
fn ensure_core(root: &Path) -> Result<()> {
    use std::os::unix::{net::UnixStream, process::CommandExt};
    use std::process::Stdio;

    let socket = root.join("core.sock");
    if UnixStream::connect(&socket).is_ok() {
        return Ok(());
    }
    let core = core_binary();
    std::process::Command::new(&core)
        .arg("core")
        .arg(root)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .with_context(|| {
            format!(
                "start the core ({} not found; install limora-core so `lc` is next to `limora` or on PATH)",
                core.display()
            )
        })?;
    // Up to 5s.
    for _ in 0..100 {
        if UnixStream::connect(&socket).is_ok() {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    anyhow::bail!(
        "the core did not start; run `lc core {}` to see why",
        root.display()
    )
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

    #[test]
    fn data_root_follows_xdg_then_home() {
        let root = |xdg: Option<&str>, home: Option<&str>| {
            data_root(xdg.map(Into::into), home.map(Into::into)).ok()
        };
        assert_eq!(
            root(Some("/data"), Some("/home/u")),
            Some(PathBuf::from("/data/limora"))
        );
        // The XDG spec ignores relative values.
        assert_eq!(
            root(Some("rel"), Some("/home/u")),
            Some(PathBuf::from("/home/u/.local/share/limora"))
        );
        assert_eq!(root(None, None), None);
    }
}
