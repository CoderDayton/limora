//! Headless tools for exercising the durable terminal core.

use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use clap::{CommandFactory, Parser, Subcommand};
use serde::Serialize;

use crate::core::Session;
#[cfg(unix)]
use crate::core::worker::{
    self,
    protocol::{self, Request},
};
use crate::terminal::{Event, MAX_OUTPUT_BYTES, Size};

#[derive(Parser)]
#[command(
    version,
    about = "Limora — durable terminal workspaces (headless prototype)",
    args_conflicts_with_subcommands = true
)]
struct Cli {
    /// Open FOLDER as a space in the desktop window, e.g. `limora .`.
    /// Starts the core in the data folder if it is not running.
    #[cfg(all(unix, feature = "desktop"))]
    folder: Option<PathBuf>,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Serve a private root; restarting this process never restarts its workers.
    #[cfg(unix)]
    Core { root: PathBuf },
    /// Discover live and historical sessions under a coordinator root.
    #[cfg(unix)]
    Sessions { root: PathBuf },
    /// Create a coordinated session. Reuse --request-id after a lost response.
    #[cfg(unix)]
    New {
        root: PathBuf,
        #[arg(long)]
        cwd: Option<PathBuf>,
        #[arg(long, default_value_t = 80)]
        cols: u16,
        #[arg(long, default_value_t = 24)]
        rows: u16,
        #[arg(long)]
        request_id: Option<String>,
        #[arg(last = true)]
        command: Vec<String>,
    },
    /// Attach interactively (Ctrl-] detaches), or observe committed state as JSON.
    #[cfg(unix)]
    Attach {
        root: PathBuf,
        session: String,
        #[arg(long)]
        json: bool,
    },
    /// Start a detached PTY session in a new private directory.
    #[cfg(unix)]
    Start {
        directory: PathBuf,
        #[arg(long)]
        cwd: Option<PathBuf>,
        #[arg(long, default_value_t = 80)]
        cols: u16,
        #[arg(long, default_value_t = 24)]
        rows: u16,
        #[arg(last = true)]
        command: Vec<String>,
    },
    /// Inspect a live worker, or its last persisted process state if disconnected.
    #[cfg(unix)]
    Status { directory: PathBuf },
    /// Send up to 4096 input bytes from stdin. Never automatically retries input.
    #[cfg(unix)]
    Send {
        directory: PathBuf,
        #[arg(long)]
        request_id: Option<String>,
    },
    /// Inspect a durable input receipt without sending input again.
    #[cfg(unix)]
    InputReceipt {
        directory: PathBuf,
        request_id: String,
    },
    /// Resize a live PTY and durably record its terminal dimensions.
    #[cfg(unix)]
    SetSize {
        directory: PathBuf,
        #[arg(long)]
        cols: u16,
        #[arg(long)]
        rows: u16,
    },
    /// Explicitly terminate the live session's foreground process group.
    #[cfg(unix)]
    Terminate { directory: PathBuf },
    #[cfg(unix)]
    #[command(name = "_worker", hide = true)]
    Worker {
        directory: PathBuf,
        #[arg(long)]
        cwd: PathBuf,
        #[arg(long)]
        cols: u16,
        #[arg(long)]
        rows: u16,
        #[arg(last = true)]
        command: Vec<String>,
    },
    /// Create a terminal recording. Never overwrites an existing file.
    Init {
        database: PathBuf,
        #[arg(long, default_value_t = 80)]
        cols: u16,
        #[arg(long, default_value_t = 24)]
        rows: u16,
    },
    /// Journal raw terminal output from stdin; emit a JSON receipt after each commit.
    Record { database: PathBuf },
    /// Inspect recovered state as JSON, without executing terminal escape sequences.
    Show { database: PathBuf },
    /// Record an offline emulator resize. Use set-size for a live worker.
    Resize {
        database: PathBuf,
        #[arg(long)]
        cols: u16,
        #[arg(long)]
        rows: u16,
    },
    /// Save and verify a complete binary terminal snapshot. Retains the journal.
    Checkpoint { database: PathBuf },
    /// Losslessly compress older events, retaining two recent checkpoints.
    Compact { database: PathBuf },
    /// Verify all journal checksums and compare snapshots against full replay.
    Verify { database: PathBuf },
}

/// Runs the CLI. The desktop will use the same core library.
pub fn run() -> Result<()> {
    let cli = Cli::parse();
    #[cfg(all(unix, feature = "desktop"))]
    if let Some(folder) = cli.folder {
        return open_folder(&folder);
    }
    match cli.command {
        #[cfg(unix)]
        Some(Command::Core { root }) => crate::core::coordinator::serve(&root)?,
        #[cfg(unix)]
        Some(Command::Sessions { root }) => print_json(&crate::core::coordinator::request(
            &root,
            crate::core::coordinator::wire::Request::List,
        )?)?,
        #[cfg(unix)]
        Some(Command::New {
            root,
            cwd,
            cols,
            rows,
            request_id,
            command,
        }) => print_json(&start_session(
            &root,
            cwd,
            Size::new(cols, rows)?,
            request_id,
            command,
        )?)?,
        #[cfg(unix)]
        Some(Command::Attach {
            root,
            session,
            json,
        }) => crate::core::attach::run(&root, &session, json)?,
        #[cfg(unix)]
        Some(Command::Start {
            directory,
            cwd,
            cols,
            rows,
            command,
        }) => {
            print_json(&worker::launch(
                &directory,
                &cwd.unwrap_or(std::env::current_dir()?),
                Size::new(cols, rows)?,
                command,
            )?)?;
        }
        #[cfg(unix)]
        Some(Command::Worker {
            directory,
            cwd,
            cols,
            rows,
            command,
        }) => {
            worker::run(&directory, &cwd, Size::new(cols, rows)?, command)?;
        }
        #[cfg(unix)]
        Some(Command::Status { directory }) => print_json(&worker::status(&directory)?)?,
        #[cfg(unix)]
        Some(Command::Send {
            directory,
            request_id,
        }) => {
            let mut bytes = Vec::new();
            io::stdin()
                .take(protocol::MAX_INPUT as u64 + 1)
                .read_to_end(&mut bytes)?;
            anyhow::ensure!(
                !bytes.is_empty() && bytes.len() <= protocol::MAX_INPUT,
                "input must contain 1..={} bytes",
                protocol::MAX_INPUT
            );
            let id = request_id.unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
            // Print the ID on error too, so an ambiguous response can be looked up.
            let receipt = protocol::request(
                &directory,
                Request::Input {
                    id: id.clone(),
                    bytes,
                },
            )
            .with_context(|| {
                format!("input request {id}; query input-receipt before sending again")
            })?;
            print_json(&receipt)?;
        }
        #[cfg(unix)]
        Some(Command::InputReceipt {
            directory,
            request_id,
        }) => {
            let receipt = match protocol::request(
                &directory,
                Request::Receipt {
                    id: request_id.clone(),
                },
            ) {
                Ok(receipt) => receipt,
                Err(_) => Session::open_read_only(&directory.join("session.db"))?
                    .input_receipt(&request_id)?
                    .unwrap_or(serde_json::Value::Null),
            };
            print_json(&receipt)?;
        }
        #[cfg(unix)]
        Some(Command::SetSize {
            directory,
            cols,
            rows,
        }) => print_json(&protocol::request(
            &directory,
            Request::Resize {
                size: Size::new(cols, rows)?,
            },
        )?)?,
        #[cfg(unix)]
        Some(Command::Terminate { directory }) => {
            print_json(&protocol::request(&directory, Request::Terminate)?)?
        }
        None => {
            Cli::command().print_help()?;
            println!();
        }
        Some(Command::Init {
            database,
            cols,
            rows,
        }) => {
            let session = Session::create(&database, Size::new(cols, rows)?)?;
            print_json(&session.view()?)?;
        }
        Some(Command::Record { database }) => {
            let mut session = Session::open(&database)?;
            let mut input = io::stdin().lock();
            let mut buffer = vec![0; MAX_OUTPUT_BYTES];
            loop {
                let count = match input.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(count) => count,
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                    Err(error) => return Err(error).context("read terminal output from stdin"),
                };
                let sequence = session.append(Event::Output(buffer[..count].to_vec()))?;
                print_json(&serde_json::json!({ "committed_sequence": sequence }))?;
            }
        }
        Some(Command::Show { database }) => {
            print_json(&Session::open_read_only(&database)?.view()?)?;
        }
        Some(Command::Resize {
            database,
            cols,
            rows,
        }) => {
            let mut session = Session::open(&database)?;
            session.append(Event::Resize(Size::new(cols, rows)?))?;
            print_json(&session.view()?)?;
        }
        Some(Command::Checkpoint { database }) => {
            let mut session = Session::open(&database)?;
            session.checkpoint()?;
            print_json(&serde_json::json!({ "checkpoint_sequence": session.sequence() }))?;
        }
        Some(Command::Verify { database }) => {
            let mut session = Session::open_read_only(&database)?;
            session.verify()?;
            print_json(&serde_json::json!({ "verified_sequence": session.sequence() }))?;
        }
        Some(Command::Compact { database }) => {
            let mut session = Session::open(&database)?;
            print_json(&session.compact()?)?;
        }
    }
    Ok(())
}

/// Create a coordinated session; an empty command runs $SHELL (or /bin/sh).
#[cfg(unix)]
pub(crate) fn start_session(
    root: &Path,
    cwd: Option<PathBuf>,
    size: Size,
    request_id: Option<String>,
    mut command: Vec<String>,
) -> Result<serde_json::Value> {
    let id = request_id.unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let cwd = match cwd {
        Some(cwd) => cwd,
        None => std::env::current_dir()?,
    };
    if command.is_empty() {
        command.push(std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into()));
    }
    crate::core::coordinator::request(
        root,
        crate::core::coordinator::wire::Request::Start {
            request_id: id.clone(),
            cwd: cwd
                .canonicalize()?
                .to_str()
                .context("coordinated cwd must be UTF-8")?
                .into(),
            size,
            command,
        },
    )
    .with_context(|| format!("start request {id}; reuse this request ID after uncertainty"))
}

/// The session's directory name, which stays unique even if recordings share a UUID.
#[cfg(all(unix, feature = "desktop"))]
fn session_selector(started: &serde_json::Value) -> Result<String> {
    Ok(started["directory"]
        .as_str()
        .and_then(|directory| Path::new(directory).file_name())
        .and_then(|name| name.to_str())
        .context("start response has no session directory")?
        .to_owned())
}

/// `$XDG_DATA_HOME/limora`, else `~/.local/share/limora`.
#[cfg(all(unix, feature = "desktop"))]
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
#[cfg(all(unix, feature = "desktop"))]
const WINDOW_SESSION: &str = "LIMORA_WINDOW_SESSION";

#[cfg(all(unix, feature = "desktop"))]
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
    if let Some(selector) = std::env::var_os(WINDOW_SESSION) {
        return crate::desktop::run(&root, &selector.to_string_lossy());
    }
    ensure_core(&root)?;
    let folder = crate::desktop::add_space(&root, folder)?;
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

/// Start `limora core ROOT` in the background unless one already answers,
/// such as the systemd service. A second core exits on the root's lock.
#[cfg(all(unix, feature = "desktop"))]
fn ensure_core(root: &Path) -> Result<()> {
    use std::os::unix::{net::UnixStream, process::CommandExt};
    use std::process::Stdio;

    let socket = root.join("core.sock");
    if UnixStream::connect(&socket).is_ok() {
        return Ok(());
    }
    std::process::Command::new(std::env::current_exe()?)
        .arg("core")
        .arg(root)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .context("start the core")?;
    // Up to 5s.
    for _ in 0..100 {
        if UnixStream::connect(&socket).is_ok() {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    anyhow::bail!(
        "the core did not start; run `limora core {}` to see why",
        root.display()
    )
}

fn print_json(value: &impl Serialize) -> Result<()> {
    let mut output = io::stdout().lock();
    serde_json::to_writer(&mut output, value)?;
    writeln!(output)?;
    output.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(all(unix, feature = "desktop"))]
    #[test]
    fn a_bare_path_opens_the_window() {
        let cli = Cli::try_parse_from(["limora", "."]).unwrap();
        assert_eq!(cli.folder, Some(PathBuf::from(".")));
        assert!(cli.command.is_none());
    }

    #[cfg(unix)]
    #[test]
    fn subcommands_still_win_over_a_path() {
        let cli = Cli::try_parse_from(["limora", "sessions", "/tmp/x"]).unwrap();
        assert!(matches!(cli.command, Some(Command::Sessions { .. })));
    }

    #[cfg(all(unix, feature = "desktop"))]
    #[test]
    fn the_window_opens_only_through_a_path() {
        assert!(Cli::try_parse_from(["limora", "gui", "/tmp/x"]).is_err());
        let cli = Cli::try_parse_from(["limora", "gui"]).unwrap();
        assert_eq!(cli.folder, Some(PathBuf::from("gui")));
    }

    #[cfg(all(unix, feature = "desktop"))]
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
