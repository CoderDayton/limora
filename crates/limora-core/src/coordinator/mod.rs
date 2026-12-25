//! Discovery and streaming of committed recordings, served on tokio.
//!
//! Connections are tasks, not threads. Short requests and every SQLite or
//! terminal-engine call run on the blocking pool, bounded by the limits in
//! [`crate::limits`]; attached panes share one tailer per recording (see
//! `hub`).

mod heads;
mod hub;
mod registry;
mod restart;
pub(crate) mod unit;
mod viewer;
pub mod wire;

use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt};
use std::os::unix::net::{UnixDatagram, UnixListener, UnixStream};
use std::path::Path;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use tokio::sync::Semaphore;

use crate::agents;
use crate::api::Recording;
use crate::caps::{Caps, Change, Limit};
use crate::limits::{self, limits};
use crate::restore;
use crate::session::{DATABASE, default_shell};
use crate::storage::Store;
use crate::worker::{self, protocol};
use heads::Heads;
use hub::Hubs;
use registry::Registry;
use wire::{Cursor, Envelope, Packet, Request, VERSION};

pub(crate) const CORE_SOCKET: &str = "core.sock";
const STATUS_PROBE_BUDGET: Duration = Duration::from_millis(100);
const LIST_PROBE_BUDGET: Duration = Duration::from_millis(500);
/// Worker probes a listing runs at once.
const PROBE_THREADS: usize = 16;
/// Names a revived session after the one it continues, so asking twice
/// gives the same session.
const REVIVE_NAMESPACE: uuid::Uuid =
    uuid::Uuid::from_u128(0x6c1f_0e2a_9d4b_4f61_a3c8_52e7_b1d0_9a44);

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
    let mut stream = UnixStream::connect(root.join(CORE_SOCKET))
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
    heads: Heads,
    controllers: Mutex<HashMap<String, String>>,
    /// One lock per session being started, so a repeated request waits for
    /// the first while starts of different sessions run side by side.
    starts: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    /// Folders of sessions being started, counted once against the
    /// recording limit whether or not they exist yet.
    reserved: Mutex<HashSet<String>>,
    /// Held while the restore list or a limit is changed.
    changes: Mutex<()>,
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
    crate::storage::create_root(root)?;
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
    let socket = root.join(CORE_SOCKET);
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
    // Only the core that won the lock leaves its launcher's unit.
    unit::detach();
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
        heads: Heads::default(),
        controllers: Mutex::new(HashMap::new()),
        starts: Mutex::new(HashMap::new()),
        reserved: Mutex::new(HashSet::new()),
        changes: Mutex::new(()),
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
        tokio::spawn(restart::run(Arc::clone(&state)));
        accept(listener, state, &socket).await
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

const SOCKET_CHECK: Duration = Duration::from_secs(2);

fn identity(socket: &Path) -> std::io::Result<(u64, u64)> {
    fs::symlink_metadata(socket).map(|metadata| (metadata.dev(), metadata.ino()))
}

async fn accept(listener: UnixListener, state: Arc<ContextState>, socket: &Path) -> Result<()> {
    let bound = identity(socket)?;
    let listener = tokio::net::UnixListener::from_std(listener)?;
    loop {
        let Ok(accepted) = tokio::time::timeout(SOCKET_CHECK, listener.accept()).await else {
            ensure!(
                identity(socket).map_or_else(
                    |error| error.kind() != std::io::ErrorKind::NotFound,
                    |now| now == bound
                ),
                "{} was removed or replaced; stopping so a new core can start",
                socket.display()
            );
            continue;
        };
        let stream = match accepted {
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

async fn on_state<T: Send + 'static>(
    state: &Arc<ContextState>,
    work: impl FnOnce(&ContextState) -> Result<T> + Send + 'static,
) -> Result<T> {
    let state = Arc::clone(state);
    blocking(move || work(&state)).await
}

fn head(heads: &Heads, database: &Path) -> Result<heads::Head> {
    heads.get(database, |database| {
        let mut store = Store::open(database, false)?;
        let (sequence, process) = store.head()?;
        Ok((store.id, sequence, process))
    })
}

/// One listing entry: the recording's head and whether its worker answers.
fn inspect(heads: &Heads, path: &Path, probe_deadline: Instant) -> Recording {
    let read = || -> Result<Recording> {
        let (id, sequence, process) = head(heads, &path.join(DATABASE))?;
        let status = protocol::sample_status(
            path,
            probe_deadline.min(Instant::now() + STATUS_PROBE_BUDGET),
        );
        Ok(Recording {
            session_id: Some(id),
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
    let databases: Vec<_> = dirs.iter().map(|dir| dir.join(DATABASE)).collect();
    state.heads.keep(&databases);
    let deadline = Instant::now() + LIST_PROBE_BUDGET;
    let next = AtomicUsize::new(0);
    let entries = Mutex::new(vec![Recording::default(); dirs.len()]);
    std::thread::scope(|scope| {
        for _ in 0..PROBE_THREADS.min(dirs.len()) {
            scope.spawn(|| {
                loop {
                    let index = next.fetch_add(1, Ordering::SeqCst);
                    let Some(path) = dirs.get(index) else { break };
                    let entry = inspect(&state.heads, path, deadline);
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
    typed: Option<String>,
) -> Result<Value> {
    let request_id = uuid::Uuid::parse_str(&request_id)?.to_string();
    alone(state, &request_id, || {
        let path = state.registry.root().join(&request_id);
        if path.exists() {
            return reused(&path);
        }
        let _place = Reservation::take(state, &request_id)?;
        worker::launch(
            &path,
            Path::new(&cwd),
            size,
            command,
            None,
            typed.as_deref(),
            Caps::load(state.registry.root())?,
        )
    })
}

/// Run `start` holding `id`'s lock: the same id waits, others do not.
fn alone<T>(state: &ContextState, id: &str, start: impl FnOnce() -> Result<T>) -> Result<T> {
    let lock = Arc::clone(
        state
            .starts
            .lock()
            .unwrap()
            .entry(id.to_owned())
            .or_default(),
    );
    let result = {
        let _held = lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        start()
    };
    let mut starts = state.starts.lock().unwrap();
    // The map's reference and this one: nobody else waits on it.
    if Arc::strong_count(&lock) == 2 {
        starts.remove(id);
    }
    result
}

/// A start's place under the recording limit, held until it is done.
struct Reservation<'a>(&'a ContextState, String);

impl<'a> Reservation<'a> {
    fn take(state: &'a ContextState, id: &str) -> Result<Self> {
        let mut reserved = state.reserved.lock().unwrap();
        // A reserved start's folder may already exist; count it once.
        let others = state
            .registry
            .list(true)?
            .iter()
            .filter(|path| {
                !path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| reserved.contains(name))
            })
            .count();
        ensure!(
            others + reserved.len() < limits().max_recordings,
            "coordinator recording limit reached"
        );
        reserved.insert(id.to_owned());
        Ok(Self(state, id.to_owned()))
    }
}

impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        self.0.reserved.lock().unwrap().remove(&self.1);
    }
}

/// The start that already made `path`.
fn reused(path: &Path) -> Result<Value> {
    let mut store = Store::open(&path.join(DATABASE), false).context(
        "original start may be pending; inspect its directory; do not launch a duplicate",
    )?;
    let (sequence, process) = store.head()?;
    Ok(
        json!({ "directory": path, "session_id": store.id, "reused": true,
        "committed_sequence": sequence, "last_process": process }),
    )
}

/// Whether `path` is a start the machine went down in before it had a usable
/// recording. Nothing was written there since this boot, so no worker is at
/// work on it.
fn cut_short(path: &Path) -> bool {
    let written = fs::metadata(path).and_then(|folder| folder.modified());
    let old = written
        .ok()
        .zip(booted())
        .is_some_and(|(written, booted)| written < booted);
    old && !reused(path).is_ok_and(|receipt| receipt["last_process"].is_object())
}

/// When this machine started, to within a second; Linux only.
fn booted() -> Option<SystemTime> {
    let stat = fs::read_to_string("/proc/stat").ok()?;
    let seconds = stat.lines().find_map(|line| line.strip_prefix("btime "))?;
    Some(UNIX_EPOCH + Duration::from_secs(seconds.trim().parse().ok()?))
}

/// Continue a session whose worker is gone, such as after a reboot: a new
/// session with its history, in its last folder, its agent resumed. The old
/// one is marked replaced. Refused while its worker still holds it.
fn revive(state: &ContextState, session: &str, size: crate::terminal::Size) -> Result<Value> {
    size.validate()?;
    let (old, _) = state.registry.resolve(session)?;
    let name = old
        .file_name()
        .and_then(|name| name.to_str())
        .context("session folder name")?;
    let id = uuid::Uuid::new_v5(&REVIVE_NAMESPACE, name.as_bytes()).to_string();
    alone(state, &id, || revive_alone(state, &old, name, &id, size))
}

fn revive_alone(
    state: &ContextState,
    old: &Path,
    name: &str,
    id: &str,
    size: crate::terminal::Size,
) -> Result<Value> {
    let mut id = id.to_owned();
    let mut path = state.registry.root().join(&id);
    while cut_short(&path) {
        id = uuid::Uuid::new_v5(&REVIVE_NAMESPACE, id.as_bytes()).to_string();
        path = state.registry.root().join(&id);
    }
    let id = id.as_str();
    if path.exists() {
        let receipt = reused(&path)?;
        // An earlier revive may have started it but failed to mark the old
        // one; finish that now, best effort. One that never started
        // replaces nothing.
        let started = receipt["last_process"]["phase"]
            .as_str()
            .is_some_and(|phase| phase != "failed");
        if started
            && let Ok(mut previous) = Store::open(&old.join(DATABASE), true)
            && let Ok((_, Some(process))) = previous.head()
            && crate::api::running(&process)
        {
            let _ = mark_replaced(&mut previous, process, id);
        }
        return Ok(receipt);
    }
    // A live worker holds this lock, so taking it proves the worker is gone.
    let mut previous = Store::open(&old.join(DATABASE), true).context(
        "the session's worker still holds it; only a session whose worker is gone can be revived",
    )?;
    let mut process = previous.head()?.1.unwrap_or(Value::Null);
    ensure!(
        crate::api::running(&process),
        "the session ended; only one whose worker died with it can be revived"
    );
    let _place = Reservation::take(state, id)?;
    let shell = default_shell();
    let home = space_home(state.registry.root(), &process).unwrap_or_else(|| {
        std::env::var_os("HOME").map_or_else(|| "/".into(), std::path::PathBuf::from)
    });
    // A conversation closed before its first message has no transcript, and
    // resuming it fails; the pane gets a shell and a note instead.
    if serde_json::from_value::<agents::Conversation>(process["agent"].clone())
        .is_ok_and(|conversation| !conversation.resumable())
    {
        process["agent"] = Value::Null;
    }
    let rules = restore::rules(state.registry.root());
    let plan = agents::revival(&process, &shell, &home, &rules, Path::is_dir);
    let seed = worker::Seed {
        from: old.to_path_buf(),
        banner: plan.banner,
    };
    let mut receipt = worker::launch(
        &path,
        &plan.cwd,
        size,
        plan.command,
        Some(&seed),
        plan.typed.as_deref(),
        Caps::load(old)?,
    )?;
    mark_replaced(&mut previous, process, id)?;
    receipt["revived_from"] = json!(name);
    Ok(receipt)
}

/// Change or read the restore list, answering with what it holds after.
fn restore_list(
    state: &ContextState,
    change: impl FnOnce(&Path) -> Result<Vec<String>>,
) -> Result<Value> {
    let _held = changing(state);
    Ok(json!({ "commands": change(state.registry.root())? }))
}

fn changing(state: &ContextState) -> std::sync::MutexGuard<'_, ()> {
    state
        .changes
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The limit of `session`, or without one the default for new sessions.
fn limit(state: &ContextState, session: Option<&str>) -> Result<Value> {
    let Some(session) = session else {
        let limit = Caps::load(state.registry.root())?;
        let in_force = None;
        return Ok(serde_json::to_value(Limit { limit, in_force })?);
    };
    let (path, _) = state.registry.resolve(session)?;
    let limit = Caps::load(&path)?;
    let held = protocol::request(&path, protocol::Request::Status)
        .ok()
        .and_then(|status| serde_json::from_value::<Caps>(status["limit"].clone()).ok());
    let in_force = Some(held == Some(limit));
    Ok(serde_json::to_value(Limit { limit, in_force })?)
}

fn set_limit(state: &ContextState, session: Option<&str>, change: Change) -> Result<Value> {
    let _held = changing(state);
    let Some(session) = session else {
        let root = state.registry.root();
        let limit = Caps::load(root)?.changed(change)?;
        limit.save(root)?;
        let in_force = None;
        return Ok(serde_json::to_value(Limit { limit, in_force })?);
    };
    let (path, _) = state.registry.resolve(session)?;
    let limit = Caps::load(&path)?.changed(change)?;
    // In force first: a limit that cannot be is not saved either.
    protocol::request(&path, protocol::Request::Limit { limit }).map_err(|error| {
        if format!("{error:#}").contains("unknown variant `limit`") {
            anyhow::anyhow!("this session was started by an older version, which has no limits; a new session can have one")
        } else {
            error.context("limit the session")
        }
    })?;
    limit.save(&path)?;
    let in_force = Some(true);
    Ok(serde_json::to_value(Limit { limit, in_force })?)
}

fn space_home(root: &Path, process: &Value) -> Option<std::path::PathBuf> {
    use crate::cli::spaces;
    let mut saved = spaces::load(root);
    saved.retain(|space| space.path.is_dir());
    ["directory", "cwd"]
        .iter()
        .filter_map(|key| process[*key].as_str())
        .find_map(|folder| Some(spaces::owner(&saved, Path::new(folder), true)?.path.clone()))
}

fn mark_replaced(store: &mut Store, mut process: Value, by: &str) -> Result<()> {
    process["phase"] = json!("replaced");
    process["replaced_by"] = json!(by);
    store
        .set_runtime(&process)
        .context("mark the old session replaced")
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
            | protocol::Request::Ground { .. }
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
        Request::List => on_state(state, list).await?,
        Request::Start {
            request_id,
            cwd,
            size,
            command,
            typed,
        } => {
            on_state(state, move |state| {
                start(state, request_id, cwd, size, command, typed)
            })
            .await?
        }
        Request::Revive { session, size } => {
            on_state(state, move |state| revive(state, &session, size)).await?
        }
        Request::RestoreList => {
            on_state(state, |state| restore_list(state, restore::commands)).await?
        }
        Request::RestoreAdd { command } => {
            on_state(state, move |state| {
                restore_list(state, |root| restore::add(root, &command))
            })
            .await?
        }
        Request::RestoreRemove { command } => {
            on_state(state, move |state| {
                restore_list(state, |root| restore::remove(root, &command))
            })
            .await?
        }
        Request::Limit { session } => {
            on_state(state, move |state| limit(state, session.as_deref())).await?
        }
        Request::SetLimit { session, change } => {
            on_state(state, move |state| {
                set_limit(state, session.as_deref(), change)
            })
            .await?
        }
        Request::Control {
            session,
            token,
            request,
        } => on_state(state, move |state| control(state, &session, token, request)).await?,
        Request::Detach { session, token } => {
            on_state(state, move |state| detach(state, &session, &token)).await?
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
        Request::Past {
            session,
            recording,
            mark,
            line,
        } => {
            // May take seconds, so it holds an attachment's slot too.
            let attached = Slot::take(&state.attached, limits().max_attached)
                .context("too many attached panes")?;
            drop(slot);
            let (path, _) = on_state(state, move |state| state.registry.resolve(&session)).await?;
            let parsers = &state.parsers;
            let result = viewer::send_past(stream, path, recording, mark, line, parsers).await;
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
    let (path, id) = on_state(state, move |state| state.registry.resolve(&session)).await?;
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

#[cfg(test)]
mod tests {
    use super::space_home;
    use serde_json::json;

    #[test]
    fn a_revived_shell_whose_folder_is_gone_starts_in_its_space() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let disk = tempfile::tempdir()?;
        let app = disk.path().join("app");
        std::fs::create_dir(&app)?;
        let gone = disk.path().join("app-fix");
        let saved = json!({"spaces": [
            {"path": disk.path()},
            {"path": app, "worktrees": [{"id": "a", "path": gone, "gone": true}]},
        ]});
        std::fs::write(root.path().join("spaces.json"), saved.to_string())?;
        let process = json!({"directory": gone.join("src"), "cwd": gone});
        assert_eq!(space_home(root.path(), &process), Some(app.clone()));
        let inside = json!({"cwd": app.join("deleted")});
        assert_eq!(space_home(root.path(), &inside), Some(app.clone()));
        std::fs::remove_dir(&app)?;
        assert_eq!(
            space_home(root.path(), &process),
            Some(disk.path().to_owned()),
            "a missing space folder falls through to the next one holding it"
        );
        assert_eq!(space_home(root.path(), &json!({"cwd": "/elsewhere"})), None);
        Ok(())
    }
}
