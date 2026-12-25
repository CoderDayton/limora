//! Independent Unix PTY owner with private controls and durable recording.

pub(crate) mod group;
pub mod protocol;

use std::collections::{HashMap, VecDeque};
use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, Read, Write};
use std::os::fd::{BorrowedFd, RawFd};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::os::unix::net::{UnixDatagram, UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicI32, AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Context, Result, bail, ensure};
use nix::fcntl::{FcntlArg, OFlag, fcntl};
use nix::sys::signal::{Signal, killpg};
use nix::sys::termios::LocalFlags;
use nix::unistd::Pid;
use portable_pty::{CommandBuilder, MasterPty, PtySize};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::agents::{self, Conversation};
use crate::caps::Caps;
use crate::limits::limits;
use crate::process;
use crate::restore::Running;
use crate::session::{DATABASE, Session, default_shell};
use crate::storage::{Store, parent_directory, sync_folder};
use crate::terminal::{
    Event, Ground, Size,
    status::{self, Records},
};
use group::Limiter;
use protocol::{INPUT_CAP, INPUT_REPLY, INPUT_STALL, Request};

pub(crate) const WORKER_SOCKET: &str = "worker.sock";
/// The coordinator's commit-hint socket, in the root above each recording.
pub(crate) const HINT_SOCKET: &str = "notify.sock";
/// The window's [`Ground`], in the same root.
pub const GROUND: &str = "ground.json";
/// Per-session markers Claude Code sets in its children. A shell must not
/// inherit them: `claude` run in it would think it is a child session and
/// turn transcript saving off. User settings such as token limits stay.
const INHERITED_SESSION_VARS: [&str; 11] = [
    "CLAUDECODE",
    "CLAUDE_CODE_CHILD_SESSION",
    "CLAUDE_CODE_SESSION_ID",
    "CLAUDE_CODE_SESSION_ATTENDED",
    "CLAUDE_CODE_ENTRYPOINT",
    "CLAUDE_CODE_EXECPATH",
    "CLAUDE_CODE_BRIDGE_SESSION_ID",
    "CLAUDE_CODE_MESSAGING_SOCKET",
    "CLAUDE_CODE_MESSAGING_TOKEN",
    "CLAUDE_PID",
    // The agent hook reports it; an inherited one hides every report.
    "CODEX_THREAD_ID",
];
const IO_INTERVAL: Duration = Duration::from_millis(10);
/// Wait between attempts to write queued input while the PTY is full.
const INPUT_POLL: Duration = Duration::from_millis(1);
/// Most bytes written for the front input per owner loop, so control and
/// output are not starved by a PTY that drains as fast as it is filled.
const INPUT_BURST: usize = 256 << 10;
/// PTY chunks in flight between the reader thread and the owner; a full
/// channel blocks the reader, which is the backpressure.
const OUTPUT_QUEUE: usize = 8;
/// Control requests queued for the owner; more are answered "busy".
const CONTROL_QUEUE: usize = 16;
/// Control connections served at once, so a stalled client costs its own
/// timeouts and no more.
const CONTROL_CONNECTIONS: usize = 8;
/// How long a connection waits for the owner's answer, inputs aside.
const CONTROL_REPLY: Duration = Duration::from_secs(10);

/// What the PTY reader thread hands the owner.
enum Output {
    /// Bytes read, with the group credited with them (see [`front_group`]).
    Chunk(Vec<u8>, Option<i32>),
    Eof,
    Failed(String),
}

type Job = (Request, mpsc::SyncSender<Result<Value>>);

/// An input the PTY has not fully taken. Its receipt stays `uncertain` until
/// the outcome is known.
struct PendingInput {
    id: String,
    receipt: Value,
    bytes: Vec<u8>,
    written: usize,
    /// When it reached the front of the queue, for [`INPUT_CAP`].
    front_since: Option<Instant>,
    /// When the PTY last accepted a byte of it, or it reached the front.
    progress: Instant,
    reply: mpsc::SyncSender<Result<Value>>,
}
/// How often to check that the program behind a live status still runs.
const STATUS_CHECK: Duration = Duration::from_millis(500);
/// Applied output after which cold scrollback is compressed; each pass only
/// meets the pages written since the last, so it stays a few milliseconds.
/// A window's replica uses the same policy.
pub(crate) const COMPRESS_BYTES: usize = 4 << 20;
/// Output idle this long also triggers a pass, for what is left under the above.
pub(crate) const COMPRESS_IDLE: Duration = Duration::from_secs(2);
/// Status changes alone save at most this often, so a program reporting in a
/// tight loop costs at most 10 commits a second.
const STATUS_SAVE: Duration = Duration::from_millis(100);
/// How often, at most, to note the program in front, its folder and its
/// agent report while output flows.
const SAMPLE_EVERY: Duration = Duration::from_secs(1);
/// How long after output to look for a new program in front on every tick:
/// a command's first command line can be gone in tens of milliseconds.
const FRONT_WATCH: Duration = Duration::from_millis(500);
/// Quiet samples taken after a new program came to the front, which may
/// still rename itself.
const FRONT_SETTLE: u8 = 3;
const RECORDING_CHECK: Duration = Duration::from_secs(1);
/// A revived shell gets its typed command at its first prompt mark, or once
/// it reads a command line (see [`reads_command`]) and has printed and gone
/// quiet this long, or been up for [`TYPE_CAP`].
const TYPE_QUIET: Duration = Duration::from_millis(300);
const TYPE_CAP: Duration = Duration::from_secs(5);
/// Leaves whatever modes the dead program had on before the banner. The
/// screen switch is 1047, not 1049, which would move the cursor back over
/// the history.
const REVIVE_RESET: &str = "\x1b[?1047l\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1006l\x1b[?1015l\
    \x1b[?1004l\x1b[?2004l\x1b[?2026l\x1b[?1l\x1b>\x1b[=0u\x1b[?25h\x1b[0m";
/// Origin mode off, wrapping on, the whole screen scrolling again. Each
/// moves the cursor home, so the banner puts it back.
const REVIVE_REGION: &str = "\x1b[?6l\x1b[?7h\x1b[r";

/// The banner under a revived session's history: at the dead program's
/// cursor, with what it had drawn below (a status line, the rest of an
/// input box) erased.
fn revive_banner(session: &mut Session, text: &str) -> Result<()> {
    session.append(Event::Output(REVIVE_RESET.into()))?;
    let (col, row) = session.cursor()?;
    let banner = format!(
        "{REVIVE_REGION}\x1b[{};{}H\x1b[J\r\n\x1b[2m── {text} ──\x1b[0m\r\n",
        row + 1,
        col + 1
    );
    session.append(Event::Output(banner.into_bytes()))?;
    Ok(())
}

/// A dim line from Limora itself, below whatever is being printed.
fn note(session: &mut Session, text: &str) -> Result<()> {
    // Ends an escape sequence cut off halfway.
    session.append_live(Event::Output(b"\x18".to_vec()))?;
    let (col, _) = session.cursor()?;
    let below = if col > 0 { "\r\n" } else { "" };
    let line = format!("{below}\x1b[0;2m── {text} ──\x1b[0m\r\n");
    session.append_live(Event::Output(line.into_bytes()))?;
    Ok(())
}

/// The folder the session `from` belongs to in the window, if it is still
/// there: a revived session stays in that space wherever its shell went.
fn space_of(from: &Path) -> Option<PathBuf> {
    let (_, process) = Store::open(&from.join(DATABASE), false).ok()?.head().ok()?;
    let cwd = PathBuf::from(process?["cwd"].as_str()?);
    cwd.is_dir().then_some(cwd)
}

/// What ran in `from`'s session, kept until its command is typed again.
fn running_of(from: &Path) -> Option<Running> {
    let (_, process) = Store::open(&from.join(DATABASE), false).ok()?.head().ok()?;
    serde_json::from_value(process?["running"].clone()).ok()
}

/// Whether a shell with these terminal modes reads a command line, not an
/// answer to something its startup asked (an update prompt, a passphrase).
/// A line editor (zsh, bash, fish) reads keys raw and draws them itself. A
/// plain shell reads whole echoed lines, as a question would; nothing tells
/// those apart.
fn reads_command(shell: &str, canonical: bool, echo: bool) -> bool {
    (!canonical && !echo) || (canonical && echo && matches!(shell, "sh" | "dash" | "ash"))
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Runtime {
    phase: String,
    command: Vec<String>,
    cwd: PathBuf,
    worker_pid: u32,
    child_pid: Option<u32>,
    exit_code: Option<u32>,
    signal: Option<String>,
    error: Option<String>,
    resize_pending: bool,
    /// What programs in the terminal report through OSC 7501.
    #[serde(default, skip_serializing_if = "Records::is_empty")]
    status: Records,
    /// The window title the program last set, such as an agent's
    /// conversation title.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    title: String,
    /// The program last seen in front, by name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    foreground: Option<String>,
    /// The shell's folder when last seen; it follows `cd`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    directory: Option<PathBuf>,
    /// The conversation the agent in front last reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    agent: Option<Conversation>,
    /// The command in front, for the core's restore list; none at a prompt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    running: Option<Running>,
}

/// A session that continues an earlier one's recording.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Seed {
    /// The earlier session's folder.
    pub from: PathBuf,
    /// Printed under the earlier history.
    pub banner: String,
}

/// Create a private session directory and wait for the detached worker's
/// receipt, continuing `seed`'s recording when given. Its programs are held
/// to `caps`.
pub fn launch(
    directory: &Path,
    cwd: &Path,
    size: Size,
    mut command: Vec<String>,
    seed: Option<&Seed>,
    typed: Option<&str>,
    caps: Caps,
) -> Result<Value> {
    size.validate()?;
    let cwd = cwd.canonicalize().context("resolve working directory")?;
    ensure!(cwd.is_dir(), "working directory is not a directory");
    if command.is_empty() {
        command.push(default_shell());
    }
    ensure!(!command[0].is_empty(), "empty command");
    ensure!(
        serde_json::to_vec(&(&cwd, &command, seed, typed))?.len() <= limits().worker_config,
        "worker command and directory exceed the {}-byte control-message budget (raise worker_config in core.json)",
        limits().worker_config
    );
    let parent = parent_directory(directory).canonicalize()?;
    let directory = parent.join(
        directory
            .file_name()
            .context("session directory needs a name")?,
    );
    ensure!(
        directory.join(WORKER_SOCKET).as_os_str().len() < 100,
        "session path is too long for a Unix socket; choose a shorter directory"
    );
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&directory)
        .context("create session directory (must not exist)")?;
    if !caps.is_none() {
        caps.save(&directory)?;
    }
    // On disk before the receipt: a revive then marks the old session replaced.
    sync_folder(&parent).context("sync the sessions folder")?;
    let log = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(directory.join("worker.log"))?;
    let mut worker = Command::new(own_executable()?);
    worker
        .arg("_worker")
        .arg(&directory)
        .arg("--cwd")
        .arg(&cwd)
        .arg("--cols")
        .arg(size.cols.to_string())
        .arg("--rows")
        .arg(size.rows.to_string());
    if let Some(seed) = seed {
        worker.arg("--seed").arg(&seed.from);
        worker.arg("--banner").arg(&seed.banner);
    }
    if let Some(typed) = typed {
        worker.arg("--type").arg(typed);
    }
    let mut child = worker
        .arg("--")
        .args(&command)
        .env(crate::limits::ENV, crate::limits::to_env())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(log)
        .spawn()?;
    let stdout = child.stdout.take().context("worker readiness pipe")?;
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let result = io::BufReader::new(stdout)
            .take(32 * 1024)
            .read_line(&mut line)
            .map(|_| line);
        let _ = sender.send(result);
    });
    // Reap the child when it eventually ends without tying its lifetime to ours.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    let receipt = receiver.recv_timeout(Duration::from_secs(15)).context(
        "worker startup is uncertain; inspect worker.log/status, do not launch a duplicate",
    )??;
    ensure!(
        !receipt.is_empty(),
        "worker failed before ready; inspect {}/worker.log",
        directory.display()
    );
    Ok(serde_json::from_str(&receipt)?)
}

/// The running program, even after a rebuild replaced or deleted its file.
/// Linux resolves `/proc/self/exe` to the original inode; other systems fall
/// back to the path, which then runs whatever binary is there now.
fn own_executable() -> Result<PathBuf> {
    let proc = Path::new("/proc/self/exe");
    if cfg!(target_os = "linux") && proc.exists() {
        return Ok(proc.into());
    }
    std::env::current_exe().context("locate the limora executable")
}

pub fn status(directory: &Path) -> Result<Value> {
    match protocol::request(directory, Request::Status) {
        Ok(value) => Ok(value),
        Err(error) => {
            let session = Session::open_read_only(&directory.join(DATABASE))?;
            Ok(
                json!({ "connected": false, "connection_error": format!("{error:#}"),
                "process_liveness": "unknown", "recording": session.view()? }),
            )
        }
    }
}

/// The window's last colours, kept in the root: a program may ask before any
/// window attaches.
fn saved_ground(directory: &Path) -> Option<Ground> {
    let bytes = fs::read(directory.parent()?.join(GROUND)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

pub fn run(
    directory: &Path,
    cwd: &Path,
    size: Size,
    command: Vec<String>,
    seed: Option<Seed>,
    typed: Option<String>,
) -> Result<()> {
    #[cfg(target_os = "linux")]
    let _ = nix::sys::prctl::set_name(c"lc-worker");
    nix::unistd::setsid().context("detach worker from launcher session")?;
    let mut limiter = Limiter::new(crate::coordinator::unit::isolate(directory));
    ensure!(!command.is_empty(), "worker requires a command");
    let path = directory.join(DATABASE);
    let mut session = match &seed {
        Some(seed) => {
            let mut session = Session::create_from(&path, &seed.from.join(DATABASE), size)?;
            revive_banner(&mut session, &seed.banner)?;
            session
        }
        None => Session::create(&path, size)?,
    };
    if let Some(ground) = saved_ground(directory) {
        session.set_ground(ground)?;
    }
    if let Err(error) = Caps::load(directory).and_then(|caps| limiter.set(caps)) {
        note(
            &mut session,
            &format!("memory and CPU limit not applied: {error:#}"),
        )?;
    }
    let mut runtime = Runtime {
        phase: "starting".into(),
        command: command.clone(),
        // A revived session keeps its space and starts in `cwd`.
        cwd: seed
            .as_ref()
            .and_then(|seed| space_of(&seed.from))
            .unwrap_or_else(|| cwd.into()),
        worker_pid: std::process::id(),
        child_pid: None,
        exit_code: None,
        signal: None,
        error: None,
        resize_pending: false,
        status: Records::default(),
        title: String::new(),
        foreground: None,
        directory: seed.is_some().then(|| cwd.into()),
        agent: None,
        running: seed
            .as_ref()
            .filter(|_| typed.is_some())
            .and_then(|seed| running_of(&seed.from)),
    };
    session.set_runtime(&runtime)?;
    let typed = typed.map(String::into_bytes);
    let result = run_inner(directory, &mut session, &mut runtime, size, typed, limiter);
    if let Err(error) = &result {
        runtime.phase = "failed".into();
        runtime.error = Some(format!("{error:#}"));
        let _ = session.set_runtime(&runtime);
    }
    result
}

fn run_inner(
    directory: &Path,
    session: &mut Session,
    runtime: &mut Runtime,
    size: Size,
    typed: Option<Vec<u8>>,
    limiter: Limiter,
) -> Result<()> {
    let listener = UnixListener::bind(directory.join(WORKER_SOCKET))?;
    let _socket = SocketGuard(directory.join(WORKER_SOCKET));
    let pair = portable_pty::native_pty_system().openpty(pty_size(size, (0, 0)))?;
    let master = pair.master;
    let raw = master
        .as_raw_fd()
        .context("native PTY has no file descriptor")?;
    // SAFETY: master owns this descriptor and outlives both fcntl calls. The
    // borrowed descriptor never closes it; clones share its nonblocking flags.
    let descriptor = unsafe { BorrowedFd::borrow_raw(raw) };
    let flags = OFlag::from_bits_truncate(fcntl(descriptor, FcntlArg::F_GETFL)?);
    fcntl(descriptor, FcntlArg::F_SETFL(flags | OFlag::O_NONBLOCK))?;
    let reader = master.try_clone_reader()?;
    let writer = master.take_writer()?;
    let mut command = CommandBuilder::new(&runtime.command[0]);
    command.args(&runtime.command[1..]);
    command.cwd(runtime.directory.as_ref().unwrap_or(&runtime.cwd));
    command.env("TERM", "xterm-256color");
    command.env("COLORTERM", "truecolor");
    command.env("TERM_PROGRAM", "limora");
    command.env("TERM_PROGRAM_VERSION", env!("CARGO_PKG_VERSION"));
    // Agent hooks report their conversation here (see `agents`).
    command.env(agents::SESSION_VAR, directory);
    // Whatever launched the worker may itself run inside another Claude Code
    // session; its markers must not leak into the shells started here.
    for name in INHERITED_SESSION_VARS {
        command.env_remove(name);
    }

    let child = limiter
        .spawning(|| pair.slave.spawn_command(command))?
        .context("spawn PTY command")?;
    drop(pair.slave);
    let mut child = ManagedChild::new(child)?;
    runtime.child_pid = child.child.process_id();
    runtime.phase = "running".into();
    session.set_runtime(runtime)?;
    println!(
        "{}",
        json!({"session_id": session.id(), "worker_pid": std::process::id(),
        "child_pid": runtime.child_pid, "database": directory.join(DATABASE), "directory": directory })
    );
    io::stdout().flush()?;
    let seen_group = Arc::new(AtomicI32::new(0));
    // One token wakes the owner; the reader and control threads send it after
    // queueing, the owner checks both queues after every wake or timeout.
    let (wake, woken) = mpsc::sync_channel::<()>(1);
    let output = spawn_reader(
        reader,
        raw,
        runtime.child_pid.and_then(|pid| i32::try_from(pid).ok()),
        seen_group.clone(),
        wake.clone(),
    )?;
    let requests = spawn_control(listener, wake)?;
    let mut owner = Owner {
        session,
        runtime,
        master,
        writer,
        child: &mut child,
        output,
        requests,
        wake: woken,
        pending_input: VecDeque::new(),
        queued_input: 0,
        pending_output: None,
        replies: VecDeque::with_capacity(4096),
        pending_receipt: None,
        paused: None,
        eof: false,
        exited: false,
        runtime_dirty: false,
        final_checkpoint_saved: false,
        reporters: HashMap::new(),
        read_group: None,
        seen_group,
        checked: Instant::now(),
        status_dirty: false,
        saved: Instant::now(),
        cell: (0, 0),
        uncompressed: 0,
        output_at: Instant::now(),
        hint: Hinter::new(directory),
        report: directory.join(agents::REPORT),
        report_seen: None,
        agent_leader: None,
        tty: None,
        login: default_shell().rsplit('/').next().map(str::to_owned),
        front: None,
        settle: 0,
        sample_due: true,
        sampled: Instant::now(),
        typing: typed.map(|bytes| TypeAhead {
            bytes,
            since: Instant::now(),
            printed: false,
            prompted: false,
        }),
        recording_checked: Instant::now(),
        limiter,
    };
    owner.tty = owner.master.tty_name();
    owner.serve()
}

struct Owner<'a> {
    session: &'a mut Session,
    runtime: &'a mut Runtime,
    master: Box<dyn MasterPty + Send>,
    writer: Box<dyn Write + Send>,
    child: &'a mut ManagedChild,
    /// Chunks from the PTY reader thread, in read order.
    output: mpsc::Receiver<Output>,
    /// Requests from the control threads.
    requests: mpsc::Receiver<Job>,
    /// Wakes the owner when either queue gained something.
    wake: mpsc::Receiver<()>,
    /// Inputs awaiting the PTY, oldest first; bytes are written at most once.
    pending_input: VecDeque<PendingInput>,
    /// Total length of `pending_input`, capped at `max_input`.
    queued_input: usize,
    pending_output: Option<Vec<u8>>,
    replies: VecDeque<u8>,
    pending_receipt: Option<Value>,
    paused: Option<String>,
    eof: bool,
    exited: bool,
    runtime_dirty: bool,
    final_checkpoint_saved: bool,
    /// Each record's reporting process group, when it is not the session's
    /// own; its records end when that group is gone.
    reporters: HashMap<String, i32>,
    /// The group credited with the output being applied.
    read_group: Option<i32>,
    /// The last group other than the session's seen in front, 0 for none;
    /// the reader thread sets it, a shell prompt clears it.
    seen_group: Arc<AtomicI32>,
    checked: Instant,
    /// Status changed since the runtime was last saved.
    status_dirty: bool,
    saved: Instant,
    /// A cell's size in pixels, from the attached window; 0 until one says.
    cell: (u16, u16),
    /// Output applied since the last compression pass.
    uncompressed: usize,
    /// When output was last applied.
    output_at: Instant,
    hint: Hinter,
    /// Where agent hooks write their report.
    report: PathBuf,
    /// The report's modification time, and the program in front, when
    /// last read.
    report_seen: Option<(SystemTime, u32)>,
    /// The program in front whose conversation `runtime.agent` holds.
    agent_leader: Option<u32>,
    /// The session's terminal, as [`process::stdio_on`] names it.
    tty: Option<PathBuf>,
    /// The login shell's name.
    login: Option<String>,
    /// The program last seen in front and its first command line, none for
    /// the session's own shell.
    front: Option<(u32, Option<Running>)>,
    /// Quiet samples still to take, see [`FRONT_SETTLE`].
    settle: u8,
    /// Output arrived since the last sample.
    sample_due: bool,
    sampled: Instant,
    /// A revived session's command, until it is typed.
    typing: Option<TypeAhead>,
    recording_checked: Instant,
    limiter: Limiter,
}

/// Bytes to type once the program is ready, for a revived session.
struct TypeAhead {
    bytes: Vec<u8>,
    since: Instant,
    /// The program printed something since it started.
    printed: bool,
    /// A shell prompt mark was seen.
    prompted: bool,
}

/// Tells the coordinator, after a commit, which recording to read. A hint
/// only: it never blocks or fails the worker, and losing it costs the
/// coordinator's fallback poll.
struct Hinter {
    socket: Option<UnixDatagram>,
    target: PathBuf,
    name: Vec<u8>,
}

impl Hinter {
    fn new(directory: &Path) -> Self {
        let root = parent_directory(directory);
        Self {
            socket: UnixDatagram::unbound()
                .and_then(|socket| socket.set_nonblocking(true).map(|()| socket))
                .ok(),
            target: root.join(HINT_SOCKET),
            name: directory
                .file_name()
                .map(|name| name.as_encoded_bytes().to_vec())
                .unwrap_or_default(),
        }
    }

    fn send(&self) {
        if let Some(socket) = &self.socket {
            let _ = socket.send_to(&self.name, &self.target);
        }
    }
}

impl Owner<'_> {
    /// Control first, then housekeeping, then at most one output chunk, so
    /// requests wait for one apply at most.
    fn serve(&mut self) -> Result<()> {
        loop {
            self.drain_requests();
            match self
                .tick()
                .map(|()| self.pump_input())
                .and_then(|()| self.finish_if_ready())
            {
                Ok(true) => return Ok(()),
                Ok(false) => {
                    self.paused = None;
                    self.reclaim();
                }
                Err(error) => {
                    self.paused = Some(format!("{error:#}"));
                    self.nap(Duration::from_millis(100));
                    continue;
                }
            }
            if self.pending_output.is_some() {
                continue;
            }
            if self.eof || self.replies.len() >= limits().max_replies / 2 {
                self.nap(self.interval());
                continue;
            }
            match self.output.try_recv() {
                Ok(Output::Chunk(bytes, group)) => {
                    self.pending_output = Some(bytes);
                    self.read_group = group;
                }
                Ok(Output::Eof) | Err(mpsc::TryRecvError::Disconnected) => self.eof = true,
                Ok(Output::Failed(message)) => {
                    eprintln!("PTY read failed: {message}");
                    self.eof = true;
                }
                Err(mpsc::TryRecvError::Empty) => self.nap(self.interval()),
            }
        }
    }

    /// Poll promptly while input waits for the PTY.
    fn interval(&self) -> Duration {
        if self.pending_input.is_empty() {
            IO_INTERVAL
        } else {
            INPUT_POLL
        }
    }

    fn drain_requests(&mut self) {
        while let Ok(job) = self.requests.try_recv() {
            self.answer(job);
        }
    }

    /// Wait up to `duration` for a wake; the caller's loop then checks both
    /// queues, so a token consumed here never hides work.
    fn nap(&mut self, duration: Duration) {
        let _ = self.wake.recv_timeout(duration);
    }

    fn answer(&mut self, (request, reply): Job) {
        match request {
            Request::Input { id, bytes } => self.input(id, bytes, reply),
            // The connection may have timed out and left.
            request => {
                let _ = reply.send(self.control(request));
            }
        }
    }

    /// Accept an input: the reply goes out now on refusal or a full write,
    /// else when the queue has delivered it or its deadline passed.
    fn input(&mut self, id: String, bytes: Vec<u8>, reply: mpsc::SyncSender<Result<Value>>) {
        match self.begin_input(id, bytes, &reply) {
            Ok(Some(receipt)) => {
                let _ = reply.send(Ok(receipt));
            }
            Ok(None) => {}
            Err(error) => {
                let _ = reply.send(Err(error));
            }
        }
    }

    fn begin_input(
        &mut self,
        id: String,
        bytes: Vec<u8>,
        reply: &mpsc::SyncSender<Result<Value>>,
    ) -> Result<Option<Value>> {
        ensure!(self.paused.is_none(), "worker is paused: {:?}", self.paused);
        ensure!(!self.exited && !self.eof, "process has ended");
        uuid::Uuid::parse_str(&id).context("input request id must be a UUID")?;
        let max = limits().max_input;
        ensure!(
            !bytes.is_empty() && bytes.len() <= max,
            "input must contain 1..={max} bytes"
        );
        if let Some(receipt) = self.session.input_receipt(&id)? {
            return Ok(Some(receipt));
        }
        ensure!(
            self.replies.is_empty(),
            "terminal replies are pending; input was not written"
        );
        ensure!(
            self.queued_input + bytes.len() <= max,
            "input queue is full; input was not written"
        );
        let receipt = json!({ "request_id": id, "requested_bytes": bytes.len(), "written_bytes": null, "delivery": "uncertain" });
        // A crash between a write and its recorded outcome must not cause
        // input to be resent: the receipt is durable before the first byte
        // and stays `uncertain` until the outcome is known. Reusing an ID
        // returns its receipt.
        self.session.set_input_receipt(&id, &receipt)?;
        self.queued_input += bytes.len();
        self.pending_input.push_back(PendingInput {
            id,
            receipt,
            bytes,
            written: 0,
            front_since: None,
            progress: Instant::now(),
            reply: reply.clone(),
        });
        self.pump_input();
        Ok(None)
    }

    /// Write what the PTY accepts to the oldest input, then settle it once
    /// it is complete, its deadline passed, or the program ended. Later
    /// inputs wait behind it, so order holds.
    fn pump_input(&mut self) {
        while let Some(front) = self.pending_input.front_mut() {
            if self.pending_receipt.is_some() {
                return;
            }
            let ended = self.exited || self.eof;
            let now = Instant::now();
            let front_since = *front.front_since.get_or_insert(now);
            if front_since == now {
                front.progress = now;
            }
            let mut budget = INPUT_BURST;
            let mut failure = None;
            // A terminal reply must not land inside input: tick holds them back.
            while !ended && front.written < front.bytes.len() && budget > 0 {
                let end = front.bytes.len().min(front.written + budget);
                match self.writer.write(&front.bytes[front.written..end]) {
                    Ok(0) => break,
                    Ok(count) => {
                        front.written += count;
                        front.progress = Instant::now();
                        budget -= count;
                    }
                    Err(error)
                        if matches!(
                            error.kind(),
                            io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                        ) =>
                    {
                        break;
                    }
                    Err(error) => {
                        failure = Some(error);
                        break;
                    }
                }
            }
            let complete = front.written == front.bytes.len();
            let now = Instant::now();
            let expired = ended
                || now.duration_since(front.progress) >= INPUT_STALL
                || now.duration_since(front_since) >= INPUT_CAP;
            if failure.is_none() && !complete && !expired {
                return;
            }
            let Some(mut settled) = self.pending_input.pop_front() else {
                return;
            };
            self.queued_input -= settled.bytes.len();
            if let Some(error) = failure {
                // Bytes may be in the PTY: the receipt stays `uncertain`.
                let _ = settled.reply.send(Err(anyhow::Error::from(error).context(
                    "input delivery is uncertain; query its receipt instead of retrying",
                )));
                continue;
            }
            let count = settled.written;
            settled.receipt["written_bytes"] = json!(count);
            settled.receipt["delivery"] = json!(if complete {
                "written"
            } else if count == 0 {
                "not_written"
            } else {
                "partial"
            });
            self.pending_receipt = Some(settled.receipt.clone());
            let saved = self
                .session
                .set_input_receipt(&settled.id, &settled.receipt)
                .context("input may have been written; inspect its receipt");
            if saved.is_ok() {
                self.pending_receipt = None;
            }
            let _ = settled.reply.send(saved.map(|()| settled.receipt));
        }
    }

    fn tick(&mut self) -> Result<()> {
        if self.runtime_dirty || (self.status_dirty && self.saved.elapsed() >= STATUS_SAVE) {
            self.persist_runtime()?;
        }
        if let Some(receipt) = &self.pending_receipt {
            let id = receipt["request_id"].as_str().context("input receipt id")?;
            self.session.set_input_receipt(id, receipt)?;
            self.pending_receipt = None;
        }
        // Above what the shell says about it, which is in this output.
        self.note_stopped(self.pending_output.is_some())?;
        if let Some(bytes) = &self.pending_output {
            let (_, live) = self.session.append_live(Event::Output(bytes.clone()))?;
            self.uncompressed += bytes.len();
            self.output_at = Instant::now();
            self.pending_output = None;
            self.hint.send();
            self.sample_due = true;
            if let Some(typing) = &mut self.typing {
                typing.printed = true;
            }
            self.signals(live.signals);
            if live.title != self.runtime.title {
                self.runtime.title = live.title;
                self.status_dirty = true;
            }
            for reply in live.replies {
                ensure!(
                    self.replies.len() + reply.len() <= limits().max_replies,
                    "terminal reply queue exceeded limit"
                );
                self.replies.extend(reply);
            }
        }
        self.check_reporter();
        self.sample();
        self.check_recording()?;
        self.type_ahead();
        self.sync_size()?;
        if !self.replies.is_empty() && !self.eof && self.pending_input.is_empty() {
            let bytes = self.replies.make_contiguous();
            match self.writer.write(bytes) {
                Ok(count) => {
                    self.replies.drain(..count);
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                Err(error) => return Err(error.into()),
            }
        }
        if !self.exited
            && let Some(status) = self.child.poll_exit()?
        {
            self.exited = true;
            self.runtime.phase = "draining".into();
            self.runtime.exit_code = Some(status.exit_code());
            self.runtime.signal = status.signal().map(str::to_owned);
            self.runtime.status.program_ended();
            self.reporters.clear();
            self.persist_runtime()?;
        }
        Ok(())
    }

    /// Say in the terminal when a program was stopped at the memory limit.
    fn note_stopped(&mut self, now: bool) -> Result<()> {
        if let Some(text) = self.limiter.stopped(now) {
            note(self.session, &text)?;
            self.limiter.told();
            self.hint.send();
        }
        Ok(())
    }

    fn finish_if_ready(&mut self) -> Result<bool> {
        if !self.eof
            || !self.exited
            || self.pending_output.is_some()
            || !self.pending_input.is_empty()
        {
            return Ok(false);
        }
        if !self.final_checkpoint_saved {
            self.note_stopped(true)?;
            self.session
                .save()
                .context("save final terminal checkpoint")?;
            self.final_checkpoint_saved = true;
        }
        // Publish "exited" only after persistence succeeds. A transient failure
        // leaves the socket, lease, and observed exit intact for the next tick.
        let mut finished = self.runtime.clone();
        finished.phase = "exited".into();
        self.session
            .set_runtime(&finished)
            .context("persist process exit")?;
        *self.runtime = finished;
        self.hint.send();
        Ok(true)
    }

    /// Apply what the output reported; [`STATUS_SAVE`] paces the saving.
    fn signals(&mut self, signals: Vec<status::Signal>) {
        for signal in signals {
            let changed = match signal {
                status::Signal::Query => false,
                status::Signal::Report(report) => {
                    let id = report.id.clone().unwrap_or_default();
                    match self.read_group.filter(|_| report.state.is_some()) {
                        Some(group) => self.reporters.insert(id, group),
                        None => self.reporters.remove(&id),
                    };
                    self.runtime.status.apply(report, unix_millis())
                }
                status::Signal::Prompt => {
                    if let Some(typing) = &mut self.typing {
                        typing.prompted = true;
                    }
                    self.reporters.clear();
                    self.seen_group.store(0, Ordering::Relaxed);
                    self.runtime.status.program_ended()
                }
                status::Signal::Reset => {
                    self.reporters.clear();
                    self.runtime.status.reset()
                }
            };
            self.status_dirty |= changed;
        }
    }

    /// Drop live statuses once the program that reported them is gone, even
    /// when no shell prompt marks its end.
    fn check_reporter(&mut self) {
        if self.checked.elapsed() < STATUS_CHECK || self.reporters.is_empty() {
            return;
        }
        self.checked = Instant::now();
        let gone: Vec<String> = self
            .reporters
            .iter()
            .filter(|(_, group)| {
                killpg(Pid::from_raw(**group), None) == Err(nix::errno::Errno::ESRCH)
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in gone {
            self.reporters.remove(&id);
            self.status_dirty |= self.runtime.status.ended(&id);
        }
    }

    fn check_recording(&mut self) -> Result<()> {
        if self.exited || self.recording_checked.elapsed() < RECORDING_CHECK {
            return Ok(());
        }
        self.recording_checked = Instant::now();
        if !self.session.deleted() {
            return Ok(());
        }
        eprintln!("recording deleted; ending its program");
        self.child.terminate(self.master.process_group_leader())
    }

    /// Note the program in front, the shell's folder and a new agent
    /// report, at most once a [`SAMPLE_EVERY`]: after output, or when a
    /// report lands while the screen is quiet. They say what to bring back
    /// if the worker dies with the machine.
    fn sample(&mut self) {
        if self.exited {
            return;
        }
        if self.output_at.elapsed() < FRONT_WATCH {
            self.watch_front();
        }
        if self.sampled.elapsed() < SAMPLE_EVERY {
            return;
        }
        if !self.sample_due && self.settle == 0 && !self.watch_front() {
            // Quiet: one stat a second, for a hook that wrote after the
            // agent's last output.
            self.sampled = Instant::now();
            let modified = fs::metadata(&self.report)
                .and_then(|meta| meta.modified())
                .ok();
            if modified.is_none() || modified == self.report_seen.map(|(seen, _)| seen) {
                return;
            }
        }
        self.sample_due = false;
        self.settle = self.settle.saturating_sub(1);
        self.sampled = Instant::now();
        let leader = self.leader();
        let mut changed = false;
        let cmdline = leader.and_then(process::arguments);
        if let Some(leader) = leader
            && self.typing.is_none()
        {
            // The first program of a pipeline can end before the rest.
            let running = cmdline
                .as_deref()
                .and_then(|cmdline| self.running(leader, cmdline));
            if running != self.runtime.running {
                self.runtime.running = running;
                changed = true;
            }
        }
        let foreground = cmdline.as_deref().and_then(agents::program_name);
        if foreground.is_some() && foreground != self.runtime.foreground {
            self.runtime.foreground = foreground;
            changed = true;
        }
        let directory = self.runtime.child_pid.and_then(process::cwd);
        if directory.is_some() && directory != self.runtime.directory {
            self.runtime.directory = directory;
            changed = true;
        }
        let reported = leader.and_then(|leader| self.read_report(leader));
        // The agent whose conversation is kept left the front: a later run
        // there must not be resumed in it.
        if leader.is_some() && self.agent_leader.is_some() && leader != self.agent_leader {
            changed |= self.runtime.agent.take().is_some();
            self.agent_leader = None;
        }
        // `claude -p` in front answers and quits: no conversation to keep.
        if let (Some(name), Some(cmdline)) = (self.runtime.foreground.as_deref(), &cmdline)
            && agents::one_shot(name, cmdline)
        {
            changed |= self.runtime.agent.take().is_some();
            self.agent_leader = None;
            self.status_dirty |= changed;
            return;
        }
        // An agent started as `claude --resume ID` names its conversation,
        // once per process; a later report from it wins.
        let named = || {
            if self.agent_leader == leader {
                return None;
            }
            agents::from_argv(self.runtime.foreground.as_deref()?, cmdline.as_deref()?)
        };
        if let Some(conversation) = reported.or_else(named) {
            self.agent_leader = leader;
            if self.runtime.agent.as_ref() != Some(&conversation) {
                self.runtime.agent = Some(conversation);
                changed = true;
            }
        }
        self.status_dirty |= changed;
    }

    /// The process leading the terminal's foreground group.
    fn leader(&self) -> Option<u32> {
        self.master
            .process_group_leader()
            .and_then(|group| u32::try_from(group).ok())
            .filter(|group| *group > 0)
    }

    /// Keep the first command line of a program new in front; whether one is.
    fn watch_front(&mut self) -> bool {
        let Some(leader) = self.leader() else {
            return false;
        };
        if self.front.as_ref().is_some_and(|(pid, _)| *pid == leader) {
            return false;
        }
        let first =
            process::arguments(leader).and_then(|cmdline| self.read_running(leader, &cmdline));
        if first.is_none() && self.runtime.child_pid != Some(leader) {
            // Another shell, or a child that has not become its program yet.
            return self.runtime.running.is_some();
        }
        self.front = Some((leader, first));
        self.settle = FRONT_SETTLE;
        true
    }

    fn running(&self, leader: u32, cmdline: &[u8]) -> Option<Running> {
        let mut running = self.read_running(leader, cmdline)?;
        if let Some((_, Some(first))) = self.front.as_ref().filter(|(pid, _)| *pid == leader)
            && first.args != running.args
        {
            running.started = first.args.clone();
            running.whole &= first.whole;
        }
        Some(running)
    }

    fn read_running(&self, leader: u32, cmdline: &[u8]) -> Option<Running> {
        // A pipe or redirection puts something else in one of these.
        let whole = (self.tty.as_deref()).is_some_and(|tty| process::stdio_on(leader, tty));
        Running::read(cmdline, self.login.as_deref(), whole)
    }

    /// A report written since the last read, when the agent that wrote it
    /// is the program in front (or its direct child, for agents a launcher
    /// script starts). A nested agent an agent runs is neither. A new
    /// program in front reads it again.
    fn read_report(&mut self, leader: u32) -> Option<Conversation> {
        let modified = fs::metadata(&self.report).ok()?.modified().ok()?;
        if self.report_seen == Some((modified, leader)) {
            return None;
        }
        self.report_seen = Some((modified, leader));
        let bytes = fs::read(&self.report).ok()?;
        let (conversation, pid) = agents::parse_report(&bytes)?;
        (pid == leader || process::parent(pid) == Some(leader)).then_some(conversation)
    }

    /// Whether the shell reads a command line now, by its terminal modes.
    fn at_prompt(&self) -> bool {
        let Some(raw) = self.master.as_raw_fd() else {
            return true;
        };
        // SAFETY: `master` owns the descriptor for the length of this call.
        let descriptor = unsafe { BorrowedFd::borrow_raw(raw) };
        let Ok(modes) = nix::sys::termios::tcgetattr(descriptor) else {
            return true;
        };
        let shell = Path::new(&self.runtime.command[0])
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default()
            .trim_start_matches('-');
        reads_command(
            shell,
            modes.local_flags.contains(LocalFlags::ICANON),
            modes.local_flags.contains(LocalFlags::ECHO),
        )
    }

    /// Type a revived session's command once its program is ready for it.
    fn type_ahead(&mut self) {
        let Some(typing) = &self.typing else {
            return;
        };
        let quiet = typing.printed && self.output_at.elapsed() >= TYPE_QUIET;
        let settled = quiet || typing.since.elapsed() >= TYPE_CAP;
        // No cap past this: a shell still asking something is its user's.
        if !(typing.prompted || (settled && self.at_prompt())) {
            return;
        }
        let bytes = typing.bytes.clone();
        // No one waits on this input's reply.
        let (reply, _) = mpsc::sync_channel(1);
        let id = uuid::Uuid::new_v4().to_string();
        match self.begin_input(id, bytes, &reply) {
            Ok(_) => self.typing = None,
            // Pending terminal replies clear on their own; try again later.
            Err(_) if !self.exited && !self.eof => {}
            Err(_) => self.typing = None,
        }
    }

    /// Compress cold scrollback after enough output, or once output pauses.
    /// Best effort: it changes storage only, so a failure is not a fault.
    fn reclaim(&mut self) {
        if self.uncompressed < COMPRESS_BYTES
            && (self.uncompressed == 0 || self.output_at.elapsed() < COMPRESS_IDLE)
        {
            return;
        }
        self.uncompressed = 0;
        let _ = self.session.compress();
    }

    fn persist_runtime(&mut self) -> Result<()> {
        self.runtime_dirty = true;
        self.session.set_runtime(self.runtime)?;
        self.hint.send();
        self.runtime_dirty = false;
        self.status_dirty = false;
        self.saved = Instant::now();
        Ok(())
    }

    fn sync_size(&mut self) -> Result<()> {
        let desired = self.session.size()?;
        let actual = self.master.get_size()?;
        let wanted = pty_size(desired, self.cell);
        if actual != wanted {
            self.runtime.resize_pending = true;
            self.persist_runtime()?;
            self.master.resize(wanted)?;
        }
        if self.runtime.resize_pending {
            self.runtime.resize_pending = false;
            self.persist_runtime()?;
        }
        Ok(())
    }

    fn control(&mut self, request: Request) -> Result<Value> {
        let request = match request {
            Request::Status => {
                return Ok(
                    json!({ "connected": true, "session_id": self.session.id(), "committed_sequence": self.session.sequence(),
                    "size": self.session.size()?, "process": self.runtime, "paused_error": self.paused,
                    "limit": self.limiter.caps() }),
                );
            }
            Request::Terminate => {
                self.runtime.phase = "terminating".into();
                // Explicit termination stays available even when storage is full.
                let _ = self.persist_runtime();
                self.child.terminate(self.master.process_group_leader())?;
                return Ok(json!({ "termination_requested": true }));
            }
            Request::Receipt { id } => {
                return Ok(self.session.input_receipt(&id)?.unwrap_or(Value::Null));
            }
            Request::Limit { limit } => {
                ensure!(!self.exited && !self.eof, "process has ended");
                self.limiter.set(limit)?;
                return Ok(json!({ "limit": self.limiter.caps() }));
            }
            request => request,
        };
        ensure!(self.paused.is_none(), "worker is paused: {:?}", self.paused);
        ensure!(!self.exited && !self.eof, "process has ended");
        match request {
            // Input is queued by `input`, never answered here.
            Request::Resize { size } => {
                size.validate()?;
                self.runtime.resize_pending = true;
                self.persist_runtime()?;
                let (_, live) = self.session.append_live(Event::Resize(size))?;
                self.hint.send();
                for reply in live.replies {
                    self.replies.extend(reply);
                }
                self.sync_size()
                    .context("emulator resize committed; PTY resize may be pending")?;
                Ok(
                    json!({ "size": self.session.size()?, "committed_sequence": self.session.sequence(), "applied": true }),
                )
            }
            Request::CellSize { width, height } => {
                ensure!(
                    (1..=512).contains(&width) && (1..=1024).contains(&height),
                    "cell size out of range"
                );
                self.cell = (width, height);
                self.session
                    .set_cell_pixels(u32::from(width), u32::from(height))?;
                self.sync_size()?;
                Ok(json!({ "applied": true }))
            }
            Request::Ground { ground } => {
                let report = self.session.set_ground(ground)?;
                self.replies.extend(report);
                Ok(json!({ "applied": true }))
            }
            _ => bail!("unsupported worker operation"),
        }
    }
}

/// Read the PTY on its own thread: wait for readability, read up to one
/// event's worth, sample the foreground group, and queue the chunk. The full
/// queue blocks this thread, so a slow owner slows the program, not memory.
fn spawn_reader(
    mut reader: Box<dyn Read + Send>,
    raw: RawFd,
    own: Option<i32>,
    seen: Arc<AtomicI32>,
    wake: mpsc::SyncSender<()>,
) -> Result<mpsc::Receiver<Output>> {
    let (sender, receiver) = mpsc::sync_channel(OUTPUT_QUEUE);
    std::thread::Builder::new()
        .name("pty-reader".into())
        .spawn(move || {
            let mut buffer = vec![0; crate::terminal::MAX_OUTPUT_BYTES];
            let mut flushed = Instant::now();
            loop {
                wait_readable(raw, 1000);
                // Merge what arrives within one IO_INTERVAL into a single
                // event, so many tiny writes do not become many journal
                // events (each is also a frame to every viewer).
                let (mut length, mut end) = (0, None);
                let started = Instant::now();
                // After a quiet spell the first read is a lone interactive
                // write, such as an echo: send it now. Steady streams are
                // not quiet, so they still merge.
                let lone = flushed.elapsed() >= IO_INTERVAL;
                loop {
                    match reader.read(&mut buffer[length..]) {
                        Ok(0) => end = Some(Output::Eof),
                        Ok(count) => length += count,
                        Err(error)
                            if error.kind() == io::ErrorKind::WouldBlock
                                || error.kind() == io::ErrorKind::Interrupted => {}
                        Err(error)
                            if cfg!(target_os = "linux") && error.raw_os_error() == Some(5) =>
                        {
                            end = Some(Output::Eof)
                        }
                        Err(error) => end = Some(Output::Failed(error.to_string())),
                    }
                    let left = IO_INTERVAL.saturating_sub(started.elapsed());
                    if end.is_some()
                        || length == 0
                        || length == buffer.len()
                        || left.is_zero()
                        || lone
                        || !wait_readable(raw, left.as_millis().min(2) as i32)
                    {
                        break;
                    }
                }
                if length > 0 {
                    let group = front_group(raw, own, &seen);
                    if sender
                        .send(Output::Chunk(buffer[..length].to_vec(), group))
                        .is_err()
                    {
                        return;
                    }
                    // Full means a wake is already waiting.
                    let _ = wake.try_send(());
                    flushed = Instant::now();
                }
                if let Some(end) = end {
                    let _ = sender.send(end);
                    let _ = wake.try_send(());
                    return;
                }
            }
        })
        .context("start the PTY reader thread")?;
    Ok(receiver)
}

/// Wait up to `millis` for the PTY to be readable or hung up.
#[cfg(not(target_os = "macos"))]
fn wait_readable(raw: RawFd, millis: i32) -> bool {
    let mut poll = nix::libc::pollfd {
        fd: raw,
        events: nix::libc::POLLIN,
        revents: 0,
    };
    // SAFETY: `poll` is valid storage for one entry for this call; the
    // owner's master keeps `raw` open until the process ends.
    unsafe { nix::libc::poll(&mut poll, 1, millis) > 0 }
}

/// The same with `select`: `poll` on macOS does not support devices.
#[cfg(target_os = "macos")]
fn wait_readable(raw: RawFd, millis: i32) -> bool {
    use nix::libc;
    let none = std::ptr::null_mut();
    let mut timeout = libc::timeval {
        tv_sec: (millis / 1000).into(),
        tv_usec: millis % 1000 * 1000,
    };
    // SAFETY: an all-zero set is an empty one, the worker opens far fewer
    // files than a set holds, and the owner's master keeps `raw` open until
    // the process ends.
    unsafe {
        let mut readable: libc::fd_set = std::mem::zeroed();
        libc::FD_SET(raw, &mut readable);
        libc::select(raw + 1, &mut readable, none, none, &mut timeout) > 0
    }
}

/// The group credited with output just read: the one in front, or, with the
/// session's own group back in front, the program last seen there. Output
/// written just before an exit is often read after it. The session's own
/// group is never credited; its statuses end with it or at a prompt. It is
/// sampled when the chunk is read, as before the reader had its own thread.
fn front_group(raw: RawFd, own: Option<i32>, seen: &AtomicI32) -> Option<i32> {
    // SAFETY: tcgetpgrp only inspects the descriptor, which stays open.
    let front = Some(unsafe { nix::libc::tcgetpgrp(raw) }).filter(|group| *group > 0);
    if front.is_some() && front != own {
        seen.store(front.unwrap_or(0), Ordering::Relaxed);
        return front;
    }
    Some(seen.load(Ordering::Relaxed)).filter(|group| *group > 0)
}

/// Accept control connections on their own thread. Each connection is served
/// by a short-lived thread (at most [`CONTROL_CONNECTIONS`]) that reads the
/// request, queues it for the owner and writes the answer, so no socket
/// I/O happens on the owner thread.
fn spawn_control(
    listener: UnixListener,
    wake: mpsc::SyncSender<()>,
) -> Result<mpsc::Receiver<Job>> {
    let (jobs, receiver) = mpsc::sync_channel(CONTROL_QUEUE);
    let active = Arc::new(AtomicUsize::new(0));
    std::thread::Builder::new()
        .name("control-accept".into())
        .spawn(move || {
            loop {
                let stream = match listener.accept() {
                    Ok((stream, _)) => stream,
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                    Err(error) => {
                        eprintln!("control accept failed: {error}");
                        std::thread::sleep(Duration::from_millis(100));
                        continue;
                    }
                };
                while active.load(Ordering::Acquire) >= CONTROL_CONNECTIONS {
                    std::thread::sleep(Duration::from_millis(5));
                }
                active.fetch_add(1, Ordering::AcqRel);
                let (jobs, slot, wake) = (jobs.clone(), Slot(active.clone()), wake.clone());
                let spawned = std::thread::Builder::new()
                    .name("control-conn".into())
                    .spawn(move || {
                        let _slot = slot;
                        let mut stream = stream;
                        let result = stream
                            .set_read_timeout(Some(Duration::from_millis(250)))
                            .and_then(|()| {
                                stream.set_write_timeout(Some(Duration::from_millis(250)))
                            })
                            .map_err(anyhow::Error::from)
                            .and_then(|()| relay(&mut stream, &jobs, &wake));
                        // Disconnecting or malformed clients must not end a session.
                        let _ = protocol::respond(&mut stream, result);
                    });
                // A failed spawn drops the closure, and with it the slot.
                if let Err(error) = spawned {
                    eprintln!("control thread failed: {error}");
                }
            }
        })
        .context("start the control thread")?;
    Ok(receiver)
}

/// Frees a connection slot when its thread ends.
struct Slot(Arc<AtomicUsize>);
impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

fn relay(
    stream: &mut UnixStream,
    jobs: &mpsc::SyncSender<Job>,
    wake: &mpsc::SyncSender<()>,
) -> Result<Value> {
    #[cfg(target_os = "linux")]
    {
        use nix::sys::socket::{getsockopt, sockopt::PeerCredentials};
        ensure!(
            getsockopt(stream, PeerCredentials)?.uid() == nix::unistd::getuid().as_raw(),
            "worker peer belongs to a different user"
        );
    }
    #[cfg(target_os = "macos")]
    ensure!(
        nix::unistd::getpeereid(&*stream)?.0 == nix::unistd::getuid(),
        "worker peer belongs to a different user"
    );
    let request = protocol::receive(stream)?;
    let wait = if matches!(request, Request::Input { .. }) {
        INPUT_REPLY
    } else {
        CONTROL_REPLY
    };
    let (reply, answer) = mpsc::sync_channel(1);
    match jobs.try_send((request, reply)) {
        Ok(()) => {
            let _ = wake.try_send(());
        }
        Err(mpsc::TrySendError::Full(_)) => bail!("worker is busy; retry"),
        Err(mpsc::TrySendError::Disconnected(_)) => bail!("worker is shutting down"),
    }
    answer
        .recv_timeout(wait)
        .context("worker did not answer in time")?
}

fn unix_millis() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64)
}

/// The PTY's size, with pixels when a window gave its cell size.
fn pty_size(size: Size, cell: (u16, u16)) -> PtySize {
    PtySize {
        cols: size.cols,
        rows: size.rows,
        pixel_width: size.cols.saturating_mul(cell.0),
        pixel_height: size.rows.saturating_mul(cell.1),
    }
}

struct SocketGuard(PathBuf);
impl Drop for SocketGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

struct ManagedChild {
    child: Box<dyn portable_pty::Child + Send + Sync>,
    original_group: Pid,
}
impl ManagedChild {
    fn new(child: Box<dyn portable_pty::Child + Send + Sync>) -> Result<Self> {
        // portable-pty creates a new session/group led by the spawned child.
        let pid = child.process_id().context("PTY child has no process ID")?;
        let original_group = Pid::from_raw(i32::try_from(pid)?);
        ensure!(original_group.as_raw() > 0, "invalid PTY process group");
        Ok(Self {
            child,
            original_group,
        })
    }

    fn poll_exit(&self) -> Result<Option<portable_pty::ExitStatus>> {
        // Keep the exited leader waitable until the PTY drains and persistence
        // finishes. WNOWAIT reserves its PID, preventing group-ID reuse while
        // descendants may still need termination. No other code reaps it.
        let (code, status) = unsafe {
            // SAFETY: siginfo_t is valid zeroed storage; waitid receives its
            // address for this call only. With WEXITED, si_pid/si_status are
            // accessed only for an initialized child-exit notification.
            let mut info: nix::libc::siginfo_t = std::mem::zeroed();
            if nix::libc::waitid(
                nix::libc::P_PID,
                self.original_group.as_raw() as nix::libc::id_t,
                &mut info,
                nix::libc::WEXITED | nix::libc::WNOHANG | nix::libc::WNOWAIT,
            ) == -1
            {
                return Err(io::Error::last_os_error().into());
            }
            if info.si_pid() == 0 {
                return Ok(None);
            }
            (info.si_code, info.si_status())
        };
        Ok(Some(match code {
            nix::libc::CLD_EXITED => portable_pty::ExitStatus::with_exit_code(status as u32),
            nix::libc::CLD_KILLED | nix::libc::CLD_DUMPED => {
                portable_pty::ExitStatus::with_signal(Signal::try_from(status)?.as_ref())
            }
            _ => bail!("unexpected PTY child wait status {code}"),
        }))
    }

    fn terminate(&mut self, foreground: Option<i32>) -> Result<()> {
        if let Some(group) =
            foreground.filter(|group| *group > 0 && *group != self.original_group.as_raw())
        {
            kill_group(Pid::from_raw(group))?;
        }
        // The original group remains a target even after its leader exited.
        kill_group(self.original_group)
    }
}

fn kill_group(group: Pid) -> Result<()> {
    match killpg(group, Signal::SIGKILL) {
        Ok(()) | Err(nix::errno::Errno::ESRCH) => Ok(()),
        Err(error) => Err(error.into()),
    }
}
impl Drop for ManagedChild {
    fn drop(&mut self) {
        let _ = self.terminate(None);
        let _ = self.child.wait();
    }
}
