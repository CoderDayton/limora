//! Independent Unix PTY owner with private controls and durable recording.

pub mod protocol;

use std::collections::{HashMap, VecDeque};
use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, Read, Write};
use std::os::fd::BorrowedFd;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Context, Result, bail, ensure};
use nix::fcntl::{FcntlArg, OFlag, fcntl};
use nix::sys::signal::{Signal, killpg};
use nix::unistd::Pid;
use portable_pty::{CommandBuilder, MasterPty, PtySize};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::Session;
use crate::terminal::{
    Event, Size,
    status::{self, Records},
};
use protocol::{MAX_INPUT, Request};

const DATABASE: &str = "session.db";
/// Per-session markers Claude Code sets in its children. A shell must not
/// inherit them: `claude` run in it would think it is a child session and
/// turn transcript saving off. User settings such as token limits stay.
const INHERITED_SESSION_VARS: [&str; 10] = [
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
];
const IO_INTERVAL: Duration = Duration::from_millis(10);
const MAX_REPLIES: usize = 256 * 1024;
/// How often to check that the program behind a live status still runs.
const STATUS_CHECK: Duration = Duration::from_millis(500);
/// Status changes alone save at most this often, so a program reporting in a
/// tight loop costs at most 10 commits a second.
const STATUS_SAVE: Duration = Duration::from_millis(100);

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
}

/// Create a private session directory and wait for the detached worker's receipt.
pub fn launch(directory: &Path, cwd: &Path, size: Size, mut command: Vec<String>) -> Result<Value> {
    size.validate()?;
    let cwd = cwd.canonicalize().context("resolve working directory")?;
    ensure!(cwd.is_dir(), "working directory is not a directory");
    if command.is_empty() {
        command.push(std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into()));
    }
    ensure!(!command[0].is_empty(), "empty command");
    ensure!(
        serde_json::to_vec(&(&cwd, &command))?.len() <= 8 * 1024,
        "worker command and directory exceed the prototype's control-message budget"
    );
    let parent = directory
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .canonicalize()?;
    let directory = parent.join(
        directory
            .file_name()
            .context("session directory needs a name")?,
    );
    ensure!(
        directory.join("worker.sock").as_os_str().len() < 100,
        "session path is too long for a Unix socket; choose a shorter directory"
    );
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&directory)
        .context("create session directory (must not exist)")?;
    let log = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(directory.join("worker.log"))?;
    let mut child = Command::new(own_executable()?)
        .arg("_worker")
        .arg(&directory)
        .arg("--cwd")
        .arg(&cwd)
        .arg("--cols")
        .arg(size.cols.to_string())
        .arg("--rows")
        .arg(size.rows.to_string())
        .arg("--")
        .args(&command)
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

pub fn run(directory: &Path, cwd: &Path, size: Size, command: Vec<String>) -> Result<()> {
    nix::unistd::setsid().context("detach worker from launcher session")?;
    ensure!(!command.is_empty(), "worker requires a command");
    let mut session = Session::create(&directory.join(DATABASE), size)?;
    let mut runtime = Runtime {
        phase: "starting".into(),
        command: command.clone(),
        cwd: cwd.into(),
        worker_pid: std::process::id(),
        child_pid: None,
        exit_code: None,
        signal: None,
        error: None,
        resize_pending: false,
        status: Records::default(),
        title: String::new(),
    };
    session.set_runtime(&runtime)?;
    let result = run_inner(directory, &mut session, &mut runtime, size);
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
) -> Result<()> {
    let listener = UnixListener::bind(directory.join("worker.sock"))?;
    let _socket = SocketGuard(directory.join("worker.sock"));
    listener.set_nonblocking(true)?;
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
    command.cwd(&runtime.cwd);
    command.env("TERM", "xterm-256color");
    // Whatever launched the worker may itself run inside another Claude Code
    // session; its markers must not leak into the shells started here.
    for name in INHERITED_SESSION_VARS {
        command.env_remove(name);
    }

    let child = pair
        .slave
        .spawn_command(command)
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
    let mut owner = Owner {
        session,
        runtime,
        master,
        reader,
        writer,
        child: &mut child,
        pending_output: None,
        replies: VecDeque::new(),
        pending_receipt: None,
        paused: None,
        eof: false,
        exited: false,
        runtime_dirty: false,
        final_checkpoint_saved: false,
        reporters: HashMap::new(),
        read_group: None,
        seen_group: None,
        checked: Instant::now(),
        status_dirty: false,
        saved: Instant::now(),
        cell: (0, 0),
    };
    owner.serve(listener)
}

struct Owner<'a> {
    session: &'a mut Session,
    runtime: &'a mut Runtime,
    master: Box<dyn MasterPty + Send>,
    reader: Box<dyn Read + Send>,
    writer: Box<dyn Write + Send>,
    child: &'a mut ManagedChild,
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
    /// The last group other than the session's seen in front.
    seen_group: Option<i32>,
    checked: Instant,
    /// Status changed since the runtime was last saved.
    status_dirty: bool,
    saved: Instant,
    /// A cell's size in pixels, from the attached window; 0 until one says.
    cell: (u16, u16),
}

impl Owner<'_> {
    fn serve(&mut self, listener: UnixListener) -> Result<()> {
        loop {
            match self.tick().and_then(|()| self.finish_if_ready()) {
                Ok(true) => return Ok(()),
                Ok(false) => self.paused = None,
                Err(error) => self.paused = Some(format!("{error:#}")),
            }
            match listener.accept() {
                Ok((mut stream, _)) => {
                    stream.set_read_timeout(Some(Duration::from_millis(250)))?;
                    stream.set_write_timeout(Some(Duration::from_millis(250)))?;
                    let result = self.control(&mut stream);
                    // Disconnecting or malformed clients must not end a session.
                    let _ = protocol::respond(&mut stream, result);
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                Err(error) => return Err(error.into()),
            }
            std::thread::sleep(if self.paused.is_some() {
                Duration::from_millis(100)
            } else {
                IO_INTERVAL
            });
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
        if let Some(bytes) = &self.pending_output {
            let (_, live) = self.session.append_live(Event::Output(bytes.clone()))?;
            self.pending_output = None;
            self.signals(live.signals);
            if live.title != self.runtime.title {
                self.runtime.title = live.title;
                self.status_dirty = true;
            }
            for reply in live.replies {
                ensure!(
                    self.replies.len() + reply.len() <= MAX_REPLIES,
                    "terminal reply queue exceeded limit"
                );
                self.replies.extend(reply);
            }
        }
        self.check_reporter();
        self.sync_size()?;
        if !self.replies.is_empty() && !self.eof {
            let bytes = self.replies.make_contiguous();
            match self.writer.write(bytes) {
                Ok(count) => {
                    self.replies.drain(..count);
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                Err(error) => return Err(error.into()),
            }
        }
        if !self.eof && self.replies.len() < MAX_REPLIES / 2 {
            let mut buffer = [0; 4096];
            match self.reader.read(&mut buffer) {
                Ok(0) => self.eof = true,
                Ok(count) => {
                    self.pending_output = Some(buffer[..count].to_vec());
                    self.read_group = self.front_group();
                }
                Err(error)
                    if error.kind() == io::ErrorKind::WouldBlock
                        || error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) if cfg!(target_os = "linux") && error.raw_os_error() == Some(5) => {
                    self.eof = true
                }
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

    /// The group credited with output just read: the one in front, or, with
    /// the session's own group back in front, the program last seen there.
    /// Output written just before an exit is often read after it. The
    /// session's own group is never credited; its statuses end with it or at
    /// a prompt.
    fn front_group(&mut self) -> Option<i32> {
        let own = self
            .runtime
            .child_pid
            .and_then(|pid| i32::try_from(pid).ok());
        let front = self
            .master
            .process_group_leader()
            .filter(|group| *group > 0);
        if front.is_some() && front != own {
            self.seen_group = front;
            return front;
        }
        self.seen_group
    }

    fn finish_if_ready(&mut self) -> Result<bool> {
        if !self.eof || !self.exited || self.pending_output.is_some() {
            return Ok(false);
        }
        if !self.final_checkpoint_saved {
            self.session
                .checkpoint()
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
                    self.reporters.clear();
                    self.seen_group = None;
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

    fn persist_runtime(&mut self) -> Result<()> {
        self.runtime_dirty = true;
        self.session.set_runtime(self.runtime)?;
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

    fn control(&mut self, stream: &mut UnixStream) -> Result<Value> {
        #[cfg(target_os = "linux")]
        {
            use nix::sys::socket::{getsockopt, sockopt::PeerCredentials};
            ensure!(
                getsockopt(stream, PeerCredentials)?.uid() == nix::unistd::getuid().as_raw(),
                "worker peer belongs to a different user"
            );
        }
        let request = protocol::receive(stream)?;
        if matches!(request, Request::Status) {
            return Ok(
                json!({ "connected": true, "session_id": self.session.id(), "committed_sequence": self.session.sequence(),
                "size": self.session.size()?, "process": self.runtime, "paused_error": self.paused }),
            );
        }
        if matches!(request, Request::Terminate) {
            self.runtime.phase = "terminating".into();
            // Explicit termination stays available even when storage is full.
            let _ = self.persist_runtime();
            self.child.terminate(self.master.process_group_leader())?;
            return Ok(json!({ "termination_requested": true }));
        }
        if let Request::Receipt { id } = request {
            return Ok(self.session.input_receipt(&id)?.unwrap_or(Value::Null));
        }
        ensure!(self.paused.is_none(), "worker is paused: {:?}", self.paused);
        ensure!(!self.exited && !self.eof, "process has ended");
        match request {
            Request::Input { id, bytes } => {
                uuid::Uuid::parse_str(&id).context("input request id must be a UUID")?;
                ensure!(
                    !bytes.is_empty() && bytes.len() <= MAX_INPUT,
                    "input must contain 1..={MAX_INPUT} bytes"
                );
                if let Some(receipt) = self.session.input_receipt(&id)? {
                    return Ok(receipt);
                }
                ensure!(
                    self.replies.is_empty(),
                    "terminal replies are pending; input was not written"
                );
                let mut receipt = json!({ "request_id": id, "requested_bytes": bytes.len(), "written_bytes": null, "delivery": "uncertain" });
                // A crash between the syscall and its recorded outcome must not
                // cause input to be resent. Reusing an ID returns its receipt.
                self.session.set_input_receipt(&id, &receipt)?;
                let count =
                    match self.writer.write(&bytes) {
                        Ok(count) => count,
                        Err(error) if error.kind() == io::ErrorKind::WouldBlock => 0,
                        Err(error) => return Err(error).context(
                            "input delivery is uncertain; query its receipt instead of retrying",
                        ),
                    };
                receipt["written_bytes"] = json!(count);
                receipt["delivery"] = json!(if count == bytes.len() {
                    "written"
                } else if count == 0 {
                    "not_written"
                } else {
                    "partial"
                });
                self.pending_receipt = Some(receipt.clone());
                self.session
                    .set_input_receipt(&id, &receipt)
                    .context("input may have been written; inspect its receipt")?;
                self.pending_receipt = None;
                Ok(receipt)
            }
            Request::Resize { size } => {
                size.validate()?;
                self.runtime.resize_pending = true;
                self.persist_runtime()?;
                let (_, live) = self.session.append_live(Event::Resize(size))?;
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
            _ => bail!("unsupported worker operation"),
        }
    }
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
            match killpg(Pid::from_raw(group), Signal::SIGKILL) {
                Ok(()) | Err(nix::errno::Errno::ESRCH) => {}
                Err(error) => return Err(error.into()),
            }
        }
        // The original group remains a target even after its leader exited.
        match killpg(self.original_group, Signal::SIGKILL) {
            Ok(()) | Err(nix::errno::Errno::ESRCH) => {}
            Err(error) => return Err(error.into()),
        }
        Ok(())
    }
}
impl Drop for ManagedChild {
    fn drop(&mut self) {
        let _ = self.terminate(None);
        let _ = self.child.wait();
    }
}
