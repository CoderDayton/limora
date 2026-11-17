//! The `lc` command line: run the core, and start, find, drive and inspect
//! its sessions. Tools for recording files live under `lc recording`.

use std::io::{self, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use clap::{Parser, Subcommand};
use serde::Serialize;
use serde_json::{Value, json};

use crate::api::{self, Recording, RecordingState};
#[cfg(unix)]
use crate::core::default_shell;
#[cfg(unix)]
use crate::core::worker::{
    self,
    protocol::{self, Request},
};
use crate::core::{DATABASE, Session};
use crate::terminal::{Event, MAX_OUTPUT_BYTES, Size};

#[derive(Parser)]
#[command(
    name = "lc",
    version,
    about = "Limora core: terminal sessions that outlive the window",
    after_help = "SESSION is an id (any unique start of one), a title, or a session's folder.\n\
                  With no command, lc lists live sessions."
)]
struct Cli {
    /// The data folder [default: $XDG_DATA_HOME/limora, else ~/.local/share/limora]
    #[arg(long, global = true, value_name = "DIR")]
    root: Option<PathBuf>,
    /// Print JSON; the default when output is not a terminal
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Run the core in the foreground. Sessions outlive it.
    #[cfg(unix)]
    Serve,
    /// Stop the core. Sessions keep running.
    #[cfg(unix)]
    Stop,
    /// Start the core in the background, stopping a running one first.
    #[cfg(unix)]
    Restart,
    /// Whether the core is running, and how many sessions it has.
    #[cfg(unix)]
    Status,
    /// List live sessions.
    #[cfg(unix)]
    Ls {
        /// Ended sessions too
        #[arg(long, short)]
        all: bool,
    },
    /// Start a session in DIR (default: here), running $SHELL or the command after `--`.
    #[cfg(unix)]
    New {
        dir: Option<PathBuf>,
        /// COLSxROWS
        #[arg(long, value_parser = parse_size, default_value = "80x24")]
        size: Size,
        /// Repeat a start whose answer was lost; never starts a second session
        #[arg(long, value_name = "UUID")]
        request_id: Option<String>,
        #[arg(last = true)]
        command: Vec<String>,
    },
    /// Take a session over in this terminal (Ctrl-] detaches). With --json, follow it as JSON.
    #[cfg(unix)]
    Attach { session: String },
    /// Print a session's text.
    #[cfg(unix)]
    Read { session: String },
    /// Type TEXT and Enter into a session; with no TEXT, send stdin as it is.
    #[cfg(unix)]
    Send {
        session: String,
        /// Everything after SESSION, flags included, is the text
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        text: Vec<String>,
        /// Type TEXT without pressing Enter (put it before SESSION)
        #[arg(long)]
        no_enter: bool,
        /// Name this input, to look it up with `lc receipt` if the answer is lost
        #[arg(long, value_name = "UUID")]
        request_id: Option<String>,
    },
    /// What became of an earlier send, without sending it again.
    #[cfg(unix)]
    Receipt { session: String, request_id: String },
    /// Resize a live session to COLSxROWS.
    #[cfg(unix)]
    Resize {
        session: String,
        #[arg(value_parser = parse_size)]
        size: Size,
    },
    /// End a session's program.
    #[cfg(unix)]
    End { session: String },
    /// A session's process, size and folders.
    #[cfg(unix)]
    Info { session: String },
    /// Saved spaces and their live sessions.
    #[cfg(unix)]
    Spaces,
    /// Inspect or repair a recording file (a session's session.db).
    #[command(subcommand)]
    Recording(RecordingCommand),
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
        /// Continue this earlier session's recording.
        #[arg(long)]
        seed: Option<PathBuf>,
        #[arg(long, requires = "seed", default_value = "")]
        banner: String,
        #[arg(long = "type")]
        typed: Option<String>,
        #[arg(last = true)]
        command: Vec<String>,
    },
}

#[derive(Subcommand)]
enum RecordingCommand {
    /// Recovered state as JSON, without running escape sequences.
    Show { file: PathBuf },
    /// Check every journal checksum and compare snapshots with a full replay.
    Verify { file: PathBuf },
    /// Save and verify a full snapshot. Keeps the journal.
    Checkpoint { file: PathBuf },
    /// Compress older events losslessly, keeping the two latest checkpoints.
    Compact { file: PathBuf },
    /// Create a recording. Never overwrites a file.
    Init {
        file: PathBuf,
        /// COLSxROWS
        #[arg(long, value_parser = parse_size, default_value = "80x24")]
        size: Size,
    },
    /// Journal terminal output from stdin, printing a receipt after each commit.
    Record { file: PathBuf },
    /// Record a resize to COLSxROWS.
    Resize {
        file: PathBuf,
        #[arg(value_parser = parse_size)]
        size: Size,
    },
}

/// How results are printed: JSON lines, or text for a person.
#[derive(Clone, Copy)]
struct Output {
    json: bool,
}

impl Output {
    /// A structured result: compact JSON, or indented for reading.
    fn value(self, value: &impl Serialize) -> Result<()> {
        if self.json {
            return print_json(value);
        }
        let mut output = io::stdout().lock();
        serde_json::to_writer_pretty(&mut output, value)?;
        writeln!(output)?;
        Ok(())
    }
}

fn parse_size(text: &str) -> Result<Size, String> {
    let (cols, rows) = text
        .split_once(['x', 'X'])
        .ok_or_else(|| "expected COLSxROWS, like 120x40".to_owned())?;
    let number = |part: &str| {
        part.trim()
            .parse::<u16>()
            .map_err(|_| format!("{part:?} is not a size"))
    };
    Size::new(number(cols)?, number(rows)?).map_err(|error| error.to_string())
}

/// Runs the CLI.
pub fn run() -> Result<()> {
    let cli = Cli::parse();
    let output = Output {
        json: cli.json || !io::stdout().is_terminal(),
    };
    let command = match cli.command {
        Some(Command::Recording(command)) => return recording(command, output),
        #[cfg(unix)]
        Some(command) => command,
        #[cfg(unix)]
        None => Command::Ls { all: false },
        #[cfg(not(unix))]
        _ => bail!("only `lc recording` works on this platform"),
    };
    #[cfg(unix)]
    {
        let root = match cli.root {
            Some(root) => root,
            None => crate::default_root()?,
        };
        sessions(&root, command, output, cli.json)
    }
}

#[cfg(unix)]
fn sessions(root: &Path, command: Command, output: Output, json_flag: bool) -> Result<()> {
    use crate::core::coordinator;

    if !matches!(command, Command::Serve | Command::Worker { .. }) && root.is_dir() {
        crate::limits::init(root)?;
    }
    match command {
        Command::Serve => coordinator::serve(root)?,
        Command::Stop => {
            let pid = service::stop(root)?;
            if output.json {
                print_json(&json!({ "stopped": pid }))?;
            } else {
                println!("stopped the core (pid {pid}); sessions keep running");
            }
        }
        Command::Restart => {
            let stopped = service::running(root)?.is_some();
            if stopped {
                service::stop(root)?;
            }
            let pid = service::start(root)?;
            if output.json {
                print_json(&json!({ "pid": pid, "restarted": stopped }))?;
            } else {
                let verb = if stopped { "restarted" } else { "started" };
                println!("{verb} the core (pid {pid})");
            }
        }
        Command::Status => status(root, output)?,
        Command::Ls { all } => list_sessions(root, all, output)?,
        Command::New {
            dir,
            size,
            request_id,
            command,
        } => {
            let started = start_session(root, dir, size, request_id, command)?;
            if output.json {
                print_json(&started)?;
            } else {
                let started = api::Started::parse(started)?;
                let name = started.selector()?;
                let reused = if started.reused {
                    " (already started)"
                } else {
                    ""
                };
                println!("{}{reused}", short(&name));
            }
        }
        Command::Attach { session } => {
            let target = find(root, &session)?;
            crate::core::attach::run(root, &target.name, json_flag)?
        }
        Command::Read { session } => {
            let target = find(root, &session)?;
            let view = Session::open_read_only(&target.directory.join(DATABASE))?.view()?;
            if output.json {
                print_json(&view)?;
            } else {
                let mut out = io::stdout().lock();
                out.write_all(view.terminal.text.trim_end().as_bytes())?;
                writeln!(out)?;
            }
        }
        Command::Send {
            session,
            text,
            no_enter,
            request_id,
        } => send(root, &session, text, no_enter, request_id, output)?,
        Command::Receipt {
            session,
            request_id,
        } => {
            let target = find(root, &session)?;
            let receipt = match protocol::request(
                &target.directory,
                Request::Receipt {
                    id: request_id.clone(),
                },
            ) {
                Ok(receipt) => receipt,
                Err(_) => Session::open_read_only(&target.directory.join(DATABASE))?
                    .input_receipt(&request_id)?
                    .unwrap_or(Value::Null),
            };
            output.value(&receipt)?;
        }
        Command::Resize { session, size } => {
            let target = find(root, &session)?;
            output.value(&protocol::request(
                &target.directory,
                Request::Resize { size },
            )?)?
        }
        Command::End { session } => {
            let target = find(root, &session)?;
            output.value(&protocol::request(&target.directory, Request::Terminate)?)?
        }
        Command::Info { session } => {
            let target = find(root, &session)?;
            output.value(&worker::status(&target.directory)?)?
        }
        Command::Spaces => list_spaces(root, output)?,
        Command::Worker {
            directory,
            cwd,
            cols,
            rows,
            seed,
            banner,
            typed,
            command,
        } => {
            let seed = seed.map(|from| worker::Seed { from, banner });
            worker::run(
                &directory,
                &cwd,
                Size::new(cols, rows)?,
                command,
                seed,
                typed,
            )?
        }
        Command::Recording(_) => unreachable!("handled before the root is known"),
    }
    Ok(())
}

#[cfg(unix)]
fn list_sessions(root: &Path, all: bool, output: Output) -> Result<()> {
    let list = listing(root)?;
    let shown: Vec<&Recording> = list.iter().filter(|entry| all || !over(entry)).collect();
    if output.json {
        print_json(&shown)?;
    } else if shown.is_empty() {
        let hint = if all {
            ""
        } else {
            " (lc ls --all shows ended ones)"
        };
        println!("no live sessions{hint}");
    } else {
        print_sessions(&shown, &spaces::load(root));
    }
    Ok(())
}

#[cfg(unix)]
fn list_spaces(root: &Path, output: Output) -> Result<()> {
    // Spaces are saved by the window; with no core they show without sessions.
    let list = listing(root).unwrap_or_default();
    let spaces = spaces::load(root);
    let live = |space: &spaces::Space| -> Vec<&str> {
        list.iter()
            .filter(|entry| !over(entry))
            .filter(|entry| spaces::owner(&spaces, &start_dir(entry), false) == Some(space))
            .filter_map(Recording::selector)
            .collect()
    };
    if output.json {
        let rows: Vec<Value> = spaces
            .iter()
            .map(|space| json!({ "name": space.name, "path": space.path, "sessions": live(space) }))
            .collect();
        return print_json(&rows);
    }
    if spaces.is_empty() {
        println!("no spaces; open a folder in the window to add one");
    }
    let width = spaces
        .iter()
        .map(|space| space.name.chars().count())
        .max()
        .unwrap_or(0);
    for space in &spaces {
        let count = live(space).len();
        println!(
            "{:width$}  {count:>2} live  {}",
            space.name,
            tilde(&space.path)
        );
    }
    Ok(())
}

/// Type `text` (and Enter), or send stdin as it is.
#[cfg(unix)]
fn send(
    root: &Path,
    session: &str,
    text: Vec<String>,
    no_enter: bool,
    request_id: Option<String>,
    output: Output,
) -> Result<()> {
    let target = find(root, session)?;
    let max = crate::limits::limits().max_input;
    let bytes = if text.is_empty() {
        let mut bytes = Vec::new();
        io::stdin().take(max as u64 + 1).read_to_end(&mut bytes)?;
        bytes
    } else {
        let mut typed = text.join(" ").into_bytes();
        if !no_enter {
            typed.push(b'\r');
        }
        typed
    };
    ensure!(
        !bytes.is_empty() && bytes.len() <= max,
        "input must contain 1..={max} bytes"
    );
    let id = request_id.unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    // The id is printed on error too, so an unanswered send can be looked up.
    let receipt = protocol::request(
        &target.directory,
        Request::Input {
            id: id.clone(),
            bytes,
        },
    )
    .with_context(|| {
        format!("input {id}; check `lc receipt {session} {id}` before sending again")
    })?;
    output.value(&receipt)
}

fn recording(command: RecordingCommand, output: Output) -> Result<()> {
    match command {
        RecordingCommand::Show { file } => {
            output.value(&Session::open_read_only(&file)?.view()?)?;
        }
        RecordingCommand::Verify { file } => {
            let mut session = Session::open_read_only(&file)?;
            session.verify()?;
            output.value(&json!({ "verified_sequence": session.sequence() }))?;
        }
        RecordingCommand::Checkpoint { file } => {
            let mut session = Session::open(&file)?;
            session.checkpoint()?;
            output.value(&json!({ "checkpoint_sequence": session.sequence() }))?;
        }
        RecordingCommand::Compact { file } => {
            let mut session = Session::open(&file)?;
            output.value(&session.compact()?)?;
        }
        RecordingCommand::Init { file, size } => {
            output.value(&Session::create(&file, size)?.view()?)?;
        }
        RecordingCommand::Record { file } => {
            let mut session = Session::open(&file)?;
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
                print_json(&json!({ "committed_sequence": sequence }))?;
            }
        }
        RecordingCommand::Resize { file, size } => {
            let mut session = Session::open(&file)?;
            session.append(Event::Resize(size))?;
            output.value(&session.view()?)?;
        }
    }
    Ok(())
}

/// The core's listing, with a hint when no core answers.
#[cfg(unix)]
fn listing(root: &Path) -> Result<Vec<Recording>> {
    let reply =
        crate::core::coordinator::request(root, crate::core::coordinator::wire::Request::List)
            .with_context(|| {
                format!(
                    "the core is not running in {}; start it with `lc restart`",
                    root.display()
                )
            })?;
    api::entries(reply)
}

#[cfg(unix)]
fn status(root: &Path, output: Output) -> Result<()> {
    let pid = service::running(root)?;
    let list = pid.and_then(|_| listing(root).ok());
    let live = list.iter().flatten().filter(|entry| !over(entry)).count();
    let total = list.as_ref().map(Vec::len);
    if output.json {
        return print_json(&json!({
            "running": pid.is_some(),
            "pid": pid,
            "root": root,
            "version": env!("CARGO_PKG_VERSION"),
            "sessions": total.map(|total| json!({ "live": live, "recorded": total })),
            "limits": crate::limits::limits(),
        }));
    }
    match pid {
        Some(pid) => println!("core      running, pid {pid}"),
        None => println!("core      stopped; start it with `lc restart`"),
    }
    println!("root      {}", tilde(root));
    println!("version   {}", env!("CARGO_PKG_VERSION"));
    if let Some(total) = total {
        println!("sessions  {live} live, {total} recorded");
    }
    Ok(())
}

/// A session found by the user's words: its folder, and its name for the core.
#[cfg(unix)]
struct Target {
    directory: PathBuf,
    name: String,
}

/// Resolve SESSION: a session's folder, or an id, id start or title the core lists.
#[cfg(unix)]
fn find(root: &Path, session: &str) -> Result<Target> {
    let path = Path::new(session);
    if session.contains('/') || session == "." {
        ensure!(
            path.join(DATABASE).is_file(),
            "{session} is not a session's folder (it has no session.db)"
        );
        let directory = path.canonicalize()?;
        let name = directory
            .file_name()
            .context("a session's folder has a name")?
            .to_string_lossy()
            .into_owned();
        return Ok(Target { directory, name });
    }
    let list = listing(root)?;
    let entry = pick(&list, session)?;
    Ok(Target {
        directory: entry.directory.clone().context("listing has no folder")?,
        name: entry.selector().context("listing has no name")?.to_owned(),
    })
}

/// The one session `words` names: an exact id, a unique id start, else a
/// title. Live sessions win a tie with ended ones.
fn pick<'a>(list: &'a [Recording], words: &str) -> Result<&'a Recording> {
    ensure!(!words.is_empty(), "name a session");
    fn ids(entry: &Recording) -> [Option<&str>; 2] {
        [entry.name.as_deref(), entry.session_id.as_deref()]
    }
    let tiers: [&dyn Fn(&&Recording) -> bool; 3] = [
        &|entry| ids(entry).contains(&Some(words)),
        &|entry| ids(entry).iter().flatten().any(|id| id.starts_with(words)),
        &|entry| title(entry).eq_ignore_ascii_case(words),
    ];
    for matches in tiers {
        let found: Vec<&Recording> = list.iter().filter(|entry| matches(entry)).collect();
        let live: Vec<&Recording> = found.iter().copied().filter(|entry| !over(entry)).collect();
        match (found.as_slice(), live.as_slice()) {
            ([], _) => continue,
            ([one], _) | (_, [one]) => return Ok(one),
            _ => {
                let names: Vec<String> = found
                    .iter()
                    .filter_map(|entry| entry.selector().map(short))
                    .collect();
                bail!("{words:?} matches {}: {}", found.len(), names.join(", "));
            }
        }
    }
    bail!("no session {words:?}; `lc ls --all` lists them")
}

/// The recording's [`RecordingState`] as `lc` prints it.
fn state(entry: &Recording) -> &'static str {
    match entry.state() {
        RecordingState::Live => "live",
        RecordingState::Lost => "lost",
        RecordingState::Ended => "ended",
        RecordingState::Replaced => "replaced",
        RecordingState::Broken => "broken",
    }
}

/// Ended, or continued in another session.
fn over(entry: &Recording) -> bool {
    matches!(
        entry.state(),
        RecordingState::Ended | RecordingState::Replaced
    )
}

/// The terminal's title, else the program's name.
fn title(entry: &Recording) -> String {
    let process = &entry.last_process;
    match process["title"].as_str() {
        Some(title) if !title.is_empty() => title.to_owned(),
        _ => process["command"][0]
            .as_str()
            .map(|command| {
                Path::new(command)
                    .file_name()
                    .map_or(command.into(), |name| name.to_string_lossy().into_owned())
            })
            .unwrap_or_default(),
    }
}

fn start_dir(entry: &Recording) -> PathBuf {
    let start = PathBuf::from(entry.last_process["cwd"].as_str().unwrap_or(""));
    start.canonicalize().unwrap_or(start)
}

/// Enough of an id to name it: the first 8 characters.
fn short(name: &str) -> String {
    name.chars().take(8).collect()
}

/// A path with the home folder written as `~`.
fn tilde(path: &Path) -> String {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    match home.and_then(|home| path.strip_prefix(&home).ok().map(Path::to_path_buf)) {
        Some(rest) if rest.as_os_str().is_empty() => "~".into(),
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}

fn print_sessions(list: &[&Recording], spaces: &[spaces::Space]) {
    let rows: Vec<[String; 5]> = list
        .iter()
        .map(|entry| {
            let start = start_dir(entry);
            let space = spaces::owner(spaces, &start, over(entry) || !start.exists())
                .map_or("-".into(), |space| space.name.clone());
            [
                entry.selector().map(short).unwrap_or_default(),
                state(entry).into(),
                space,
                title(entry),
                tilde(&start),
            ]
        })
        .collect();
    let head = ["ID", "STATE", "SPACE", "TITLE", "FOLDER"];
    let mut widths = head.map(str::len);
    for row in &rows {
        for (width, cell) in widths.iter_mut().zip(row) {
            *width = (*width).max(cell.chars().count());
        }
    }
    let line = |cells: [&str; 5]| {
        let [id, state, space, title, folder] = cells;
        let [a, b, c, d, _] = widths;
        println!("{id:a$}  {state:b$}  {space:c$}  {title:d$}  {folder}");
    };
    line(head);
    for row in &rows {
        line([&row[0], &row[1], &row[2], &row[3], &row[4]]);
    }
}

/// The spaces the window saved in `ROOT/spaces.json`, read-only here.
pub(crate) mod spaces {
    use std::path::{Path, PathBuf};

    #[derive(Debug, PartialEq, Eq)]
    pub struct Space {
        pub name: String,
        pub path: PathBuf,
        pub worktrees: Vec<(PathBuf, bool)>,
    }

    /// The saved spaces in sidebar order; none when the file is missing or unreadable.
    pub fn load(root: &Path) -> Vec<Space> {
        let Ok(text) = std::fs::read(root.join("spaces.json")) else {
            return Vec::new();
        };
        let Ok(value) = serde_json::from_slice::<serde_json::Value>(&text) else {
            return Vec::new();
        };
        // The first format was a bare list of paths.
        let items = value
            .get("spaces")
            .unwrap_or(&value)
            .as_array()
            .cloned()
            .unwrap_or_default();
        items
            .iter()
            .filter_map(|item| {
                let path = PathBuf::from(item.get("path").unwrap_or(item).as_str()?);
                let name = item
                    .get("name")
                    .and_then(|name| name.as_str())
                    .map(str::to_owned)
                    .or_else(|| Some(path.file_name()?.to_string_lossy().into_owned()))
                    .unwrap_or_else(|| path.display().to_string());
                let worktrees = item
                    .get("worktrees")
                    .and_then(|worktrees| worktrees.as_array())
                    .into_iter()
                    .flatten()
                    .filter_map(|worktree| {
                        let gone = worktree.get("gone").and_then(|gone| gone.as_bool());
                        let at = PathBuf::from(worktree.get("path")?.as_str()?);
                        Some((at, gone.unwrap_or(false)))
                    })
                    .collect();
                Some(Space {
                    name,
                    path,
                    worktrees,
                })
            })
            .collect()
    }

    /// The space a folder belongs to: the deepest one holding it.
    pub fn owner<'a>(spaces: &'a [Space], path: &Path, settled: bool) -> Option<&'a Space> {
        let at = crate::claims::owner(
            spaces,
            path,
            settled,
            |space| &space.path,
            |space| {
                space
                    .worktrees
                    .iter()
                    .map(|(worktree, gone)| (worktree.as_path(), *gone))
                    .collect()
            },
        )?;
        spaces.get(at)
    }
}

/// Starting and stopping the core process.
#[cfg(unix)]
pub mod service {
    use std::os::unix::{fs::MetadataExt, net::UnixStream, process::CommandExt};
    use std::path::Path;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    use anyhow::{Context, Result, bail};

    use crate::core::CORE_SOCKET;

    /// How long a core gets to come up or go away.
    const PATIENCE: Duration = Duration::from_secs(5);

    /// The running core's pid: the process holding the root's lock.
    pub fn running(root: &Path) -> Result<Option<u32>> {
        let lock = root.join("core.lock");
        let Ok(file) = std::fs::File::open(&lock) else {
            return Ok(None);
        };
        let metadata = file.metadata()?;
        let deadline = Instant::now() + Duration::from_millis(100);
        loop {
            if file.try_lock().is_ok() {
                return Ok(None);
            }
            if let Some(pid) = holder(metadata.dev(), metadata.ino())? {
                return Ok(Some(pid));
            }
            // During exit /proc can lose the holder's descriptors before
            // the kernel releases its lock. Let that transition finish.
            if Instant::now() >= deadline {
                bail!("{} is locked, but by no process found", lock.display());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// The pid holding a flock on the file with this device and inode, from
    /// `/proc/locks` lines like `1: FLOCK ADVISORY WRITE 4242 00:1b:9876 0 EOF`.
    #[cfg(target_os = "linux")]
    fn holder(device: u64, inode: u64) -> Result<Option<u32>> {
        let (major, minor) = (nix::sys::stat::major(device), nix::sys::stat::minor(device));
        let locks = std::fs::read_to_string("/proc/locks")?;
        Ok(locks.lines().find_map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            let id: Vec<&str> = fields.get(5)?.split(':').collect();
            let [maj, min, ino] = id[..] else { return None };
            if fields.get(1) != Some(&"FLOCK") || ino.parse::<u64>().ok()? != inode {
                return None;
            }
            let pid = fields.get(4)?.parse().ok()?;
            let same_device = u64::from_str_radix(maj, 16).ok()? == major
                && u64::from_str_radix(min, 16).ok()? == minor;
            (same_device || mapped_holder(pid, device, inode, &fields)).then_some(pid)
        }))
    }

    /// Btrfs subvolumes can report a different st_dev from the superblock
    /// device in /proc/locks. Confirm both the file identity and the lock on
    /// the holder's descriptor before accepting such a device mismatch.
    #[cfg(target_os = "linux")]
    fn mapped_holder(pid: u32, device: u64, inode: u64, lock: &[&str]) -> bool {
        let Ok(entries) = std::fs::read_dir(format!("/proc/{pid}/fd")) else {
            return false;
        };
        entries.flatten().any(|entry| {
            let Ok(metadata) = std::fs::metadata(entry.path()) else {
                return false;
            };
            if metadata.dev() != device || metadata.ino() != inode {
                return false;
            }
            let Ok(info) = std::fs::read_to_string(
                Path::new(&format!("/proc/{pid}/fdinfo")).join(entry.file_name()),
            ) else {
                return false;
            };
            info.lines().any(|line| {
                line.strip_prefix("lock:").is_some_and(|description| {
                    description
                        .split_whitespace()
                        .skip(1)
                        .eq(lock.iter().copied().skip(1))
                })
            })
        })
    }

    #[cfg(not(target_os = "linux"))]
    fn holder(_: u64, _: u64) -> Result<Option<u32>> {
        bail!("finding the core's process is only supported on Linux")
    }

    /// Ask the core to exit and wait until it has. Workers, and so shells,
    /// run in their own sessions and keep running.
    pub fn stop(root: &Path) -> Result<u32> {
        let pid = running(root)?.context("the core is not running")?;
        let target = nix::unistd::Pid::from_raw(i32::try_from(pid)?);
        nix::sys::signal::kill(target, nix::sys::signal::Signal::SIGTERM)
            .with_context(|| format!("stop the core (pid {pid})"))?;
        let deadline = Instant::now() + PATIENCE;
        while running(root)?.is_some() {
            if Instant::now() > deadline {
                bail!("the core (pid {pid}) did not exit; `kill -9 {pid}` ends it");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        Ok(pid)
    }

    /// Start `lc serve` in the background with this binary and wait until it answers.
    pub fn start(root: &Path) -> Result<u32> {
        spawn(&std::env::current_exe()?, root)?;
        running(root)?.context("the core started but holds no lock")
    }

    /// Start `CORE serve --root ROOT` detached, and wait for its socket.
    pub fn spawn(core: &Path, root: &Path) -> Result<()> {
        let socket = root.join(CORE_SOCKET);
        Command::new(core)
            .arg("serve")
            .arg("--root")
            .arg(root)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()
            .with_context(|| format!("start the core with {}", core.display()))?;
        let deadline = Instant::now() + PATIENCE;
        while Instant::now() < deadline {
            if UnixStream::connect(&socket).is_ok() {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        bail!(
            "the core did not start; run `lc serve --root {}` to see why",
            root.display()
        )
    }
}

/// Create a coordinated session in `cwd` (default: here); an empty command
/// runs $SHELL (or /bin/sh).
#[cfg(unix)]
pub fn start_session(
    root: &Path,
    cwd: Option<PathBuf>,
    size: Size,
    request_id: Option<String>,
    command: Vec<String>,
) -> Result<Value> {
    start_request(root, cwd, size, request_id, command, None)
}

#[cfg(unix)]
pub fn start_typing(
    root: &Path,
    cwd: Option<PathBuf>,
    size: Size,
    command: Vec<String>,
    typed: String,
) -> Result<Value> {
    let id = uuid::Uuid::new_v4().to_string();
    let first = start_request(
        root,
        cwd.clone(),
        size,
        Some(id.clone()),
        command.clone(),
        Some(typed.clone()),
    );
    match first {
        Err(error) if older_core(&error) => {
            let started = start_request(root, cwd, size, Some(id), command, None)?;
            let directory = started["directory"]
                .as_str()
                .context("the start reply names the session's folder")?;
            protocol::request(
                Path::new(directory),
                Request::Input {
                    id: uuid::Uuid::new_v4().to_string(),
                    bytes: typed.into_bytes(),
                },
            )
            .context("the session started but its command was not typed")?;
            Ok(started)
        }
        other => other,
    }
}

#[cfg(unix)]
fn older_core(error: &anyhow::Error) -> bool {
    format!("{error:#}").contains("unknown field `typed`")
}

#[cfg(unix)]
fn start_request(
    root: &Path,
    cwd: Option<PathBuf>,
    size: Size,
    request_id: Option<String>,
    mut command: Vec<String>,
    typed: Option<String>,
) -> Result<Value> {
    let id = request_id.unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let cwd = match cwd {
        Some(cwd) => cwd,
        None => std::env::current_dir()?,
    };
    if command.is_empty() {
        command.push(default_shell());
    }
    crate::core::coordinator::request(
        root,
        crate::core::coordinator::wire::Request::Start {
            request_id: id.clone(),
            cwd: cwd
                .canonicalize()
                .with_context(|| format!("{} is not a folder", cwd.display()))?
                .to_str()
                .context("the session's folder must be UTF-8")?
                .into(),
            size,
            command,
            typed,
        },
    )
    .with_context(|| format!("start {id}; repeat with --request-id {id} if unsure it started"))
}

/// Bring back a session whose worker is gone: a new session that continues
/// its recording in the same folder, resuming the agent that was in front.
/// Asking again returns the same new session.
#[cfg(unix)]
pub fn revive_session(root: &Path, session: &str, size: Size) -> Result<Value> {
    // Copying a long history takes longer than a plain start.
    crate::core::coordinator::request_within(
        root,
        crate::core::coordinator::wire::Request::Revive {
            session: session.into(),
            size,
        },
        std::time::Duration::from_secs(20),
    )
    .with_context(|| format!("revive {session}"))
}

pub fn print_json(value: &impl Serialize) -> Result<()> {
    let mut output = io::stdout().lock();
    serde_json::to_writer(&mut output, value)?;
    writeln!(output)?;
    output.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn a_core_without_typed_starts_is_told_apart_from_other_failures() {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct OldStart {
            command: Vec<String>,
        }
        let refused = serde_json::from_str::<OldStart>(r#"{"command":[],"typed":"x\r"}"#)
            .map(|start| start.command.len())
            .context("coordinator request");
        assert!(older_core(&refused.unwrap_err()));
        assert!(!older_core(&anyhow::anyhow!("/nope is not a folder")));
    }

    fn entry(name: &str, title: &str, phase: &str, connected: bool) -> Recording {
        Recording {
            name: Some(name.into()),
            session_id: Some(format!("id-{name}")),
            last_process: json!({ "phase": phase, "title": title, "cwd": "/w/app" }),
            connected,
            ..Recording::default()
        }
    }

    #[test]
    fn a_session_is_named_by_id_start_or_title() {
        let list = [
            entry("a1b2c3", "server", "running", true),
            entry("a1ffff", "claude", "running", true),
            entry("b9", "server", "exited", false),
        ];
        let name = |words| pick(&list, words).map(|entry| entry.name.clone().unwrap());
        assert_eq!(name("a1b").unwrap(), "a1b2c3");
        assert_eq!(name("id-b9").unwrap(), "b9");
        assert_eq!(name("Claude").unwrap(), "a1ffff");
        // An ended session does not make a live one's title ambiguous.
        assert_eq!(name("server").unwrap(), "a1b2c3");
        assert!(name("a1").unwrap_err().to_string().contains("matches 2"));
        assert!(name("zz").is_err());
    }

    #[test]
    fn sizes_read_as_cols_x_rows() {
        let size = parse_size("120x40").unwrap();
        assert_eq!((size.cols, size.rows), (120, 40));
        assert!(parse_size("120").is_err());
        assert!(parse_size("0x40").is_err());
    }

    #[test]
    fn a_folder_belongs_to_the_deepest_space_holding_it() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(
            root.path().join("spaces.json"),
            r#"{"spaces":[{"path":"/w"},{"path":"/w/app","name":"App"}],"removed":[]}"#,
        )
        .unwrap();
        let spaces = spaces::load(root.path());
        assert_eq!(spaces[0].name, "w");
        let owner =
            |path: &str| spaces::owner(&spaces, Path::new(path), false).map(|s| s.name.clone());
        assert_eq!(owner("/w/app/src").as_deref(), Some("App"));
        assert_eq!(owner("/w/other").as_deref(), Some("w"));
        assert_eq!(owner("/elsewhere"), None);
    }

    #[test]
    fn a_saved_worktree_belongs_to_its_space() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(
            root.path().join("spaces.json"),
            r#"{"spaces":[{"path":"/w"},{"path":"/r/sub","worktrees":[{"id":"a","path":"/r"}]},
                {"path":"/w/app","name":"App","worktrees":[{"id":"b","path":"/w/app"},
                {"id":"c","path":"/t/app-fix"},{"id":"d","path":"/t/app-old","gone":true}]}]}"#,
        )
        .unwrap();
        let spaces = spaces::load(root.path());
        let owner =
            |path: &str| spaces::owner(&spaces, Path::new(path), false).map(|s| s.name.clone());
        assert_eq!(owner("/t/app-fix/src").as_deref(), Some("App"));
        assert_eq!(owner("/t/app-old/src"), None);
        let settled = spaces::owner(&spaces, Path::new("/t/app-old/src"), true);
        assert_eq!(settled.map(|s| s.name.as_str()), Some("App"));
        assert_eq!(owner("/w/app").as_deref(), Some("App"));
        assert_eq!(owner("/r/other"), None);
        assert_eq!(owner("/t/other"), None);
    }

    #[test]
    fn commands_parse() {
        let cli = Cli::try_parse_from(["lc", "send", "a1", "ls", "-la"]).unwrap();
        assert!(matches!(cli.command, Some(Command::Send { ref text, .. }) if text.len() == 2));
        let cli = Cli::try_parse_from(["lc", "ls", "--root", "/r"]).unwrap();
        assert_eq!(cli.root, Some(PathBuf::from("/r")));
        assert!(Cli::try_parse_from(["lc", "core", "/r"]).is_err());
    }
}
