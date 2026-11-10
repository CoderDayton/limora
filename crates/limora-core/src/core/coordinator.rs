//! Discovery and streaming of committed recordings, served on tokio.
//!
//! Connections are tasks, not threads. Short requests and every SQLite or
//! terminal-engine call run on the blocking pool, bounded by the limits in
//! [`crate::limits`]; attached panes share one tailer per recording (see
//! `hub`).

mod hub;
mod registry;
mod viewer;
pub mod wire;

use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt};
use std::os::unix::net::{UnixDatagram, UnixListener, UnixStream};
use std::path::Path;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use tokio::sync::Semaphore;

use super::worker::{self, protocol};
use crate::api::Recording;
use crate::limits::{self, limits};
use crate::storage::Store;
use hub::Hubs;
use registry::Registry;
use wire::{Cursor, Envelope, Packet, Request, VERSION};

const STATUS_PROBE_BUDGET: Duration = Duration::from_millis(100);
const LIST_PROBE_BUDGET: Duration = Duration::from_millis(500);
/// Worker probes a listing runs at once.
const PROBE_THREADS: usize = 16;

pub fn request(root: &Path, request: Request) -> Result<Value> {
    request_within(root, request, Duration::from_secs(3))
}

/// Gives up when the coordinator is stalled past `timeout`.
pub fn request_within(root: &Path, request: Request, timeout: Duration) -> Result<Value> {
    let mut stream = open(root, request, Some(timeout))?;
    match wire::read_within(&mut stream, false, timeout)? {
        Packet::Result { value } => Ok(value),
        Packet::Error { message } => bail!("{message}"),
        _ => bail!("unexpected coordinator response"),
    }
}

pub fn connect(root: &Path, request: Request) -> Result<UnixStream> {
    open(root, request, None)
}

fn open(root: &Path, request: Request, timeout: Option<Duration>) -> Result<UnixStream> {
    let mut stream = UnixStream::connect(root.join("core.sock"))
        .context("connect to the core (start it with `lc restart`)")?;
    stream.set_read_timeout(timeout)?;
    stream.set_write_timeout(timeout)?;
    wire::write(
        &mut stream,
        &Envelope {
            version: VERSION,
            request,
        },
    )?;
    Ok(stream)
}

struct ContextState {
    registry: Registry,
    controllers: Mutex<HashMap<String, String>>,
    starts: Mutex<()>,
    requests: Arc<AtomicUsize>,
    attached: Arc<AtomicUsize>,
    hubs: Arc<Hubs>,
    /// Bounds concurrent terminal rebuilds, the CPU-heavy ANSI/VT replay.
    parsers: Semaphore,
}

/// A connection's place under its limit, given back when it ends.
struct Slot(Arc<AtomicUsize>);

impl Slot {
    fn take(count: &Arc<AtomicUsize>, limit: usize) -> Option<Self> {
        if count.fetch_add(1, Ordering::SeqCst) >= limit {
            count.fetch_sub(1, Ordering::SeqCst);
            return None;
        }
        Some(Self(Arc::clone(count)))
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

pub fn serve(root: &Path) -> Result<()> {
    if !root.exists() {
        if let Some(parent) = root.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::DirBuilder::new().mode(0o700).create(root)?;
    }
    let metadata = fs::symlink_metadata(root)?;
    ensure!(
        metadata.is_dir()
            && !metadata.file_type().is_symlink()
            && metadata.uid() == nix::unistd::geteuid().as_raw()
            && metadata.mode() & 0o077 == 0,
        "coordinator root must be a private directory owned by the current user (mode 0700)"
    );
    let root = root.canonicalize()?;
    limits::init(&root)?;
    let socket = root.join("core.sock");
    ensure!(
        socket.as_os_str().len() < 100,
        "coordinator socket path is too long"
    );
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(root.join("core.lock"))?;
    lock.try_lock().context("coordinator is already running")?;
    if let Ok(metadata) = fs::symlink_metadata(&socket) {
        ensure!(
            metadata.file_type().is_socket(),
            "refusing to replace a non-socket core.sock"
        );
        fs::remove_file(&socket)?;
    }
    let listener = UnixListener::bind(&socket)?;
    listener.set_nonblocking(true)?;
    // Workers' commit hints; the coordinator works, more slowly, without them.
    let hints = root.join(worker::HINT_SOCKET);
    let replaceable = match fs::symlink_metadata(&hints) {
        Ok(metadata) => metadata.file_type().is_socket() && fs::remove_file(&hints).is_ok(),
        Err(_) => true,
    };
    let hints = replaceable
        .then(|| UnixDatagram::bind(&hints).ok())
        .flatten()
        .filter(|socket| socket.set_nonblocking(true).is_ok());
    let state = Arc::new(ContextState {
        registry: Registry::new(root),
        controllers: Mutex::new(HashMap::new()),
        starts: Mutex::new(()),
        requests: Arc::new(AtomicUsize::new(0)),
        attached: Arc::new(AtomicUsize::new(0)),
        hubs: Arc::new(Hubs::default()),
        parsers: Semaphore::new(limits().parser_slots()),
    });
    println!(
        "{}",
        json!({ "coordinator_pid": std::process::id(), "socket": socket })
    );
    // Worker and blocking threads each get a glibc arena that keeps a burst's
    // high-water mark; a few shared ones cost no throughput and hold less.
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: mallopt only sets an allocator tunable; no threads exist yet to race it.
    unsafe {
        nix::libc::mallopt(nix::libc::M_ARENA_MAX, 4);
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_name("lc-core")
        .build()
        .context("start the coordinator runtime")?;
    // The lock stays held for the process's life.
    let _lock = lock;
    runtime.block_on(async {
        if let Some(hints) = hints {
            tokio::spawn(hint_loop(hints, Arc::clone(&state)));
        }
        accept(listener, state).await
    })
}

/// Wake the tailer of each recording a worker says it committed to. The
/// datagram is the recording directory's name and nothing else; it carries no
/// data the tailer trusts, so a stray or forged one costs a journal read at
/// worst, and only the user can reach the 0700 root. Unknown names, and
/// names that are not a single path component, are dropped.
async fn hint_loop(socket: UnixDatagram, state: Arc<ContextState>) {
    let Ok(socket) = tokio::net::UnixDatagram::from_std(socket) else {
        return;
    };
    let mut buffer = [0_u8; 256];
    loop {
        match socket.recv(&mut buffer).await {
            Ok(length) => {
                let Ok(name) = std::str::from_utf8(&buffer[..length]) else {
                    continue;
                };
                let mut parts = Path::new(name).components();
                if let (Some(std::path::Component::Normal(name)), None) =
                    (parts.next(), parts.next())
                {
                    state.hubs.hint(&state.registry.root().join(name));
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
        }
    }
}

async fn accept(listener: UnixListener, state: Arc<ContextState>) -> Result<()> {
    let listener = tokio::net::UnixListener::from_std(listener)?;
    loop {
        let stream = match listener.accept().await {
            Ok((stream, _)) => stream,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => {
                // fd exhaustion or an aborted connection must not end the coordinator.
                eprintln!("coordinator accept failed: {error}");
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                continue;
            }
        };
        let Some(slot) = Slot::take(&state.requests, limits().max_requests) else {
            drop(stream);
            continue;
        };
        tokio::spawn(connection(Arc::clone(&state), stream, slot));
    }
}

async fn connection(state: Arc<ContextState>, mut stream: tokio::net::UnixStream, slot: Slot) {
    if let Err(error) = handle(&state, &mut stream, slot).await {
        let message = format!("{error:#}");
        let _ = wire::write_async(&mut stream, &Packet::Error { message }).await;
    }
}

/// Run blocking work (SQLite, worker sockets, the terminal engine) off the
/// reactor.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    tokio::task::spawn_blocking(work).await?
}

/// One listing entry: the recording's head and whether its worker answers.
fn inspect(path: &Path, probe_deadline: Instant) -> Recording {
    let read = || -> Result<Recording> {
        let mut store = Store::open(&path.join("session.db"), false)?;
        let (sequence, process) = store.head()?;
        let status = protocol::sample_status(
            path,
            probe_deadline.min(Instant::now() + STATUS_PROBE_BUDGET),
        );
        Ok(Recording {
            session_id: Some(store.id),
            committed_sequence: Some(sequence),
            last_process: process.unwrap_or(Value::Null),
            connected: status.is_ok(),
            connection_error: status.err().map(|error| format!("{error:#}")),
            ..Recording::default()
        })
    };
    let mut entry = read().unwrap_or_else(|error| Recording {
        error: Some(format!("{error:#}")),
        ..Recording::default()
    });
    entry.name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned());
    entry.directory = Some(path.to_owned());
    entry
}

/// Every recording, probed by a few threads at once. All probes share one
/// budget: stopped owners must not accumulate one RPC timeout per recording
/// and exhaust the client's deadline.
fn list(state: &ContextState) -> Result<Value> {
    let dirs = state.registry.list(true)?;
    let deadline = Instant::now() + LIST_PROBE_BUDGET;
    let next = AtomicUsize::new(0);
    let entries = Mutex::new(vec![Recording::default(); dirs.len()]);
    std::thread::scope(|scope| {
        for _ in 0..PROBE_THREADS.min(dirs.len()) {
            scope.spawn(|| {
                loop {
                    let index = next.fetch_add(1, Ordering::SeqCst);
                    let Some(path) = dirs.get(index) else { break };
                    let entry = inspect(path, deadline);
                    entries.lock().unwrap()[index] = entry;
                }
            });
        }
    });
    Ok(serde_json::to_value(entries.into_inner().unwrap())?)
}

fn start(
    state: &ContextState,
    request_id: String,
    cwd: String,
    size: crate::terminal::Size,
    command: Vec<String>,
) -> Result<Value> {
    let request_id = uuid::Uuid::parse_str(&request_id)?.to_string();
    let _start = state.starts.lock().unwrap();
    let path = state.registry.root().join(request_id);
    if path.exists() {
        let mut store = Store::open(&path.join("session.db"), false).context(
            "original start may be pending; inspect its directory; do not launch a duplicate",
        )?;
        let (sequence, process) = store.head()?;
        return Ok(
            json!({ "directory": path, "session_id": store.id, "reused": true,
            "committed_sequence": sequence, "last_process": process }),
        );
    }
    ensure!(
        state.registry.list(true)?.len() < limits().max_recordings,
        "coordinator recording limit reached"
    );
    worker::launch(&path, Path::new(&cwd), size, command)
}

fn control(
    state: &ContextState,
    session: &str,
    token: Option<String>,
    request: protocol::Request,
) -> Result<Value> {
    let (path, id) = state.registry.resolve(session)?;
    if matches!(
        request,
        protocol::Request::Input { .. }
            | protocol::Request::Resize { .. }
            | protocol::Request::CellSize { .. }
    ) {
        ensure!(
            token
                .as_ref()
                .is_some_and(|token| state.controllers.lock().unwrap().get(&id) == Some(token)),
            "input/resize requires the current attachment controller token"
        );
    }
    protocol::request(&path, request)
}

fn detach(state: &ContextState, session: &str, token: &str) -> Result<Value> {
    let (_, id) = state.registry.resolve(session)?;
    let mut controllers = state.controllers.lock().unwrap();
    ensure!(
        controllers.get(&id).map(String::as_str) == Some(token),
        "attachment controller token is stale"
    );
    controllers.remove(&id);
    Ok(json!({ "detached": true }))
}

async fn handle(
    state: &Arc<ContextState>,
    stream: &mut tokio::net::UnixStream,
    slot: Slot,
) -> Result<()> {
    #[cfg(target_os = "linux")]
    ensure!(
        stream.peer_cred()?.uid() == nix::unistd::geteuid().as_raw(),
        "coordinator peer belongs to another user"
    );
    let envelope: Envelope = wire::read_request_async(stream).await?;
    ensure!(
        envelope.version == VERSION,
        "incompatible coordinator protocol"
    );
    let value = match envelope.request {
        Request::List => {
            let state = Arc::clone(state);
            blocking(move || list(&state)).await?
        }
        Request::Start {
            request_id,
            cwd,
            size,
            command,
        } => {
            let state = Arc::clone(state);
            blocking(move || start(&state, request_id, cwd, size, command)).await?
        }
        Request::Control {
            session,
            token,
            request,
        } => {
            let state = Arc::clone(state);
            blocking(move || control(&state, &session, token, request)).await?
        }
        Request::Detach { session, token } => {
            let state = Arc::clone(state);
            blocking(move || detach(&state, &session, &token)).await?
        }
        Request::Attach {
            session,
            cursor,
            control,
            previous_token,
        } => {
            // Held open for the pane's life: trade the request slot for one
            // of the attachments'.
            let attached = Slot::take(&state.attached, limits().max_attached)
                .context("too many attached panes")?;
            drop(slot);
            let result = attach(state, stream, session, cursor, control, previous_token).await;
            drop(attached);
            return result;
        }
    };
    drop(slot);
    wire::write_async(stream, &Packet::Result { value }).await
}

async fn attach(
    state: &Arc<ContextState>,
    stream: &mut tokio::net::UnixStream,
    session: String,
    cursor: Option<Cursor>,
    control: bool,
    previous_token: Option<String>,
) -> Result<()> {
    let (path, id) = {
        let state = Arc::clone(state);
        blocking(move || state.registry.resolve(&session)).await?
    };
    if let Some(cursor) = &cursor {
        ensure!(
            cursor.session_id == id,
            "session identity changed; refusing to attach to a replacement recording"
        );
    }
    let controller = if control {
        let token = claim_control(state, &id, previous_token.as_ref()).await?;
        Some(Controller {
            state: Arc::clone(state),
            id: id.clone(),
            token,
        })
    } else {
        None
    };
    let (hub, tails) = state.hubs.watch(&id, &path);
    viewer::stream_recording(stream, &hub, tails, cursor, controller, &state.parsers).await
}

/// How long a new controller waits for a closed one to be noticed: its
/// stream sees the hang-up at its next write, at most half a second on.
const CONTROL_HANDOVER: Duration = Duration::from_secs(2);

/// Make a new controller token for `id` once it has no controller other than
/// `previous`.
async fn claim_control(
    state: &ContextState,
    id: &str,
    previous: Option<&String>,
) -> Result<String> {
    let deadline = Instant::now() + CONTROL_HANDOVER;
    loop {
        {
            let mut controllers = state.controllers.lock().unwrap();
            match controllers.get(id) {
                Some(existing) if Some(existing) != previous => {
                    ensure!(
                        Instant::now() < deadline,
                        "session already has an interactive controller"
                    );
                }
                _ => {
                    let token = uuid::Uuid::new_v4().to_string();
                    controllers.insert(id.to_owned(), token.clone());
                    return Ok(token);
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

struct Controller {
    state: Arc<ContextState>,
    id: String,
    token: String,
}

impl Controller {
    fn current(&self) -> bool {
        self.state.controllers.lock().unwrap().get(&self.id) == Some(&self.token)
    }
}

impl Drop for Controller {
    fn drop(&mut self) {
        let mut controllers = self.state.controllers.lock().unwrap();
        if controllers.get(&self.id) == Some(&self.token) {
            controllers.remove(&self.id);
        }
    }
}
