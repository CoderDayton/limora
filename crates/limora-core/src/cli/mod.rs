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
use crate::caps::{self, Change, Limit};
#[cfg(unix)]
use crate::session::default_shell;
use crate::session::{DATABASE, Session};
use crate::terminal::{Event, MAX_OUTPUT_BYTES, Size};
#[cfg(unix)]
use crate::worker::{
    self,
    protocol::{self, Request},
};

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
    /// Commands to run again after a reboot or a worker crash.
    #[cfg(unix)]
    #[command(subcommand)]
    Restore(RestoreCommand),
    /// Show or set the memory and CPU a session's programs may use together.
    ///
    /// Without SESSION it is the default, which each new session starts with.
    /// A session's own limit can change while it runs. At the memory limit
    /// the program using the most is stopped; the shell and its history stay.
    #[cfg(unix)]
    Limit {
        session: Option<String>,
        /// Like 4G or 512M, or `none`
        #[arg(long, value_name = "SIZE", value_parser = parse_memory)]
        memory: Option<u64>,
        /// How many CPUs, like 2 or 0.5, or `none`
        #[arg(long, value_name = "CPUS", value_parser = parse_cpu)]
        cpu: Option<f64>,
    },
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

#[cfg(unix)]
#[derive(Subcommand)]
enum RestoreCommand {
    /// List the commands.
    Ls,
    /// Add COMMAND in one pair of quotes, like "npm run dev". A `*` stands for any arguments.
    Add { command: String },
    /// Remove COMMAND, written as `lc restore ls` shows it.
    Rm { command: String },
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

/// A memory limit as typed; zero for none.
#[cfg(unix)]
pub fn parse_memory(text: &str) -> Result<u64, String> {
    if text.trim().eq_ignore_ascii_case("none") {
        return Ok(0);
    }
    caps::parse_bytes(text)
}

/// A CPU limit as typed; zero for none.
#[cfg(unix)]
pub fn parse_cpu(text: &str) -> Result<f64, String> {
    if text.trim().eq_ignore_ascii_case("none") {
        return Ok(0.);
    }
    text.trim()
        .parse()
        .map_err(|_| format!("{text:?} is not a number of CPUs; write one like 2 or 0.5"))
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
    use crate::coordinator;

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
            crate::attach::run(root, &target.name, json_flag)?
        }
        Command::Read { session } => {
            let target = find(root, &session)?;
            let view = Session::open_whole(&target.directory.join(DATABASE))?.view()?;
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
        Command::Restore(command) => restore(root, command, output)?,
        Command::Limit {
            session,
            memory,
            cpu,
        } => limit(root, session.as_deref(), Change { memory, cpu }, output)?,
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
fn restore(root: &Path, command: RestoreCommand, output: Output) -> Result<()> {
    use crate::coordinator::wire::Request;
    let commands = restore_commands(
        root,
        match command {
            RestoreCommand::Ls => Request::RestoreList,
            RestoreCommand::Add { command } => Request::RestoreAdd { command },
            RestoreCommand::Rm { command } => Request::RestoreRemove { command },
        },
    )?;
    if output.json {
        return print_json(&json!({ "commands": commands }));
    }
    if commands.is_empty() {
        println!("no commands; add one with `lc restore add \"npm run dev\"`");
    }
    for command in commands {
        println!("{command}");
    }
    Ok(())
}

/// Ask the core for its restore list with one of the `Restore` requests;
/// a change answers with the list after it.
#[cfg(unix)]
pub fn restore_commands(
    root: &Path,
    request: crate::coordinator::wire::Request,
) -> Result<Vec<String>> {
    let mut reply = request_newer(root, request)?;
    serde_json::from_value(reply["commands"].take()).context("the restore list's shape")
}

/// Send a request that a running core may be too old to know.
#[cfg(unix)]
fn request_newer(root: &Path, request: crate::coordinator::wire::Request) -> Result<Value> {
    crate::coordinator::request(root, request).map_err(|error| {
        if format!("{error:#}").contains("unknown variant `") {
            anyhow::anyhow!("the running core is older than this; run `lc restart`")
        } else {
            error
        }
    })
}

/// The limit of `session`, or without one the default for new sessions,
/// after `change`.
#[cfg(unix)]
pub fn session_limit(root: &Path, session: Option<&str>, change: Change) -> Result<Limit> {
    use crate::coordinator::wire::Request;
    let session = session
        .map(|session| find(root, session))
        .transpose()?
        .map(|target| target.name);
    let request = if change == Change::default() {
        Request::Limit { session }
    } else {
        Request::SetLimit { session, change }
    };
    serde_json::from_value(request_newer(root, request)?).context("the limit's shape")
}

#[cfg(unix)]
fn limit(root: &Path, session: Option<&str>, change: Change, output: Output) -> Result<()> {
    if let Some(reason) = caps::UNAVAILABLE {
        bail!("{reason}");
    }
    let answer = session_limit(root, session, change)?;
    if output.json {
        return print_json(&answer);
    }
    let none = || "no limit".to_owned();
    let caps = answer.limit;
    println!(
        "memory  {}",
        caps.memory.map_or_else(none, caps::show_bytes)
    );
    println!(
        "cpus    {}",
        caps.cpu.map_or_else(none, |cpus| cpus.to_string())
    );
    if answer.in_force == Some(false) && !caps.is_none() {
        println!("not in force: the session is not running, or could not be limited");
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
            output.value(&Session::open_whole(&file)?.view()?)?;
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
    let reply = crate::coordinator::request(root, crate::coordinator::wire::Request::List)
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

pub(crate) mod spaces;

#[cfg(unix)]
pub mod service;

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
    crate::coordinator::request(
        root,
        crate::coordinator::wire::Request::Start {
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
    crate::coordinator::request_within(
        root,
        crate::coordinator::wire::Request::Revive {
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
        let cli = Cli::try_parse_from(["lc", "limit", "--memory", "4G", "--cpu", "none"]);
        assert!(matches!(
            cli.unwrap().command,
            Some(Command::Limit { session: None, memory: Some(bytes), cpu: Some(0.) }) if bytes == 4 << 30
        ));
    }
}
