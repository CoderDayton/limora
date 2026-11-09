//! Rebuildable filesystem discovery and streaming of committed recordings.

pub mod wire;

use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::net::Shutdown;
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};

use super::worker::{self, protocol};
use crate::storage::Store;
use crate::terminal::codec_id;
use wire::{Cursor, Envelope, Packet, Request, VERSION};

const STATUS_PROBE_BUDGET: Duration = Duration::from_millis(100);
const LIST_PROBE_BUDGET: Duration = Duration::from_millis(500);
/// Short requests served at once.
const MAX_REQUESTS: usize = 16;
/// Attachments held open at once: each pane of each window holds one, so
/// they get their own room and never crowd out short requests.
const MAX_ATTACHED: usize = 512;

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
        .context("connect to coordinator (run `limora core ROOT`)")?;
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
    root: PathBuf,
    controllers: Mutex<HashMap<String, String>>,
    starts: Mutex<()>,
    requests: AtomicUsize,
    attached: AtomicUsize,
}

/// A connection's place under its limit, given back when it ends.
struct Slot<'a>(&'a AtomicUsize);

impl<'a> Slot<'a> {
    fn take(count: &'a AtomicUsize, limit: usize) -> Option<Self> {
        if count.fetch_add(1, Ordering::SeqCst) >= limit {
            count.fetch_sub(1, Ordering::SeqCst);
            return None;
        }
        Some(Self(count))
    }
}

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

pub fn serve(root: &Path) -> Result<()> {
    if !root.exists() {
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
    let state = Arc::new(ContextState {
        root,
        controllers: Mutex::new(HashMap::new()),
        starts: Mutex::new(()),
        requests: AtomicUsize::new(0),
        attached: AtomicUsize::new(0),
    });
    println!(
        "{}",
        json!({ "coordinator_pid": std::process::id(), "socket": socket })
    );
    for incoming in listener.incoming() {
        let stream = match incoming {
            Ok(stream) => stream,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error.into()),
        };
        match Slot::take(&state.requests, MAX_REQUESTS) {
            // Its thread gives it back.
            Some(slot) => std::mem::forget(slot),
            None => {
                let _ = stream.shutdown(Shutdown::Both);
                continue;
            }
        }
        let state = Arc::clone(&state);
        std::thread::spawn(move || {
            let mut slot = Slot(&state.requests);
            let mut stream = stream;
            if let Err(error) = handle(&state, &mut stream, &mut slot) {
                let _ = wire::write(
                    &mut stream,
                    &Packet::Error {
                        message: format!("{error:#}"),
                    },
                );
            }
        });
    }
    Ok(())
}

fn recordings(state: &ContextState) -> Result<Vec<PathBuf>> {
    let mut entries = Vec::new();
    for entry in fs::read_dir(&state.root)? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() || !entry.path().join("session.db").is_file() {
            continue;
        }
        entries.push(entry.path());
        ensure!(
            entries.len() <= 256,
            "coordinator supports at most 256 recordings per root"
        );
    }
    entries.sort();
    Ok(entries)
}

fn resolve(state: &ContextState, session: &str) -> Result<(PathBuf, String)> {
    let mut found = None;
    for path in recordings(state)? {
        let by_name = path.file_name().is_some_and(|name| name == session);
        let store = match Store::open(&path.join("session.db"), false) {
            Ok(store) => store,
            Err(error) if by_name => return Err(error.context("open requested recording")),
            Err(_) => continue,
        };
        if by_name || store.id == session {
            ensure!(
                found.is_none(),
                "ambiguous session identity; use its directory name"
            );
            found = Some((path, store.id));
        }
    }
    found.context("session was not found under this coordinator root")
}

fn handle<'a>(
    state: &'a Arc<ContextState>,
    stream: &mut UnixStream,
    slot: &mut Slot<'a>,
) -> Result<()> {
    #[cfg(target_os = "linux")]
    {
        use nix::sys::socket::{getsockopt, sockopt::PeerCredentials};
        ensure!(
            getsockopt(stream, PeerCredentials)?.uid() == nix::unistd::geteuid().as_raw(),
            "coordinator peer belongs to another user"
        );
    }
    let envelope: Envelope = wire::read(stream, true)?;
    ensure!(
        envelope.version == VERSION,
        "incompatible coordinator protocol"
    );
    let value = match envelope.request {
        Request::List => {
            let mut entries = Vec::new();
            // All probes share a budget: stopped owners must not accumulate
            // one RPC timeout per recording and exhaust the client's deadline.
            let probe_deadline = Instant::now() + LIST_PROBE_BUDGET;
            for path in recordings(state)? {
                let inspect = || -> Result<Value> {
                    let mut store = Store::open(&path.join("session.db"), false)?;
                    let (sequence, process) = store.head()?;
                    let status = protocol::sample_status(
                        &path,
                        probe_deadline.min(Instant::now() + STATUS_PROBE_BUDGET),
                    );
                    let connected = status.is_ok();
                    Ok(
                        json!({ "session_id": store.id, "committed_sequence": sequence,
                        "last_process": process, "connected": connected,
                        "connection_error": status.err().map(|error| format!("{error:#}")) }),
                    )
                };
                let mut entry = match inspect() {
                    Ok(entry) => entry,
                    Err(error) => json!({ "error": format!("{error:#}"), "connected": false }),
                };
                entry["name"] = json!(path.file_name().map(|name| name.to_string_lossy()));
                entry["directory"] = json!(path);
                entries.push(entry);
            }
            json!(entries)
        }
        Request::Start {
            request_id,
            cwd,
            size,
            command,
        } => {
            let request_id = uuid::Uuid::parse_str(&request_id)?.to_string();
            let _start = state.starts.lock().unwrap();
            let path = state.root.join(request_id);
            if path.exists() {
                let mut store = Store::open(&path.join("session.db"), false)
                    .context("original start may be pending; inspect its directory; do not launch a duplicate")?;
                let (sequence, process) = store.head()?;
                json!({ "directory": path, "session_id": store.id, "reused": true,
                    "committed_sequence": sequence, "last_process": process })
            } else {
                ensure!(
                    recordings(state)?.len() < 256,
                    "coordinator recording limit reached"
                );
                worker::launch(&path, Path::new(&cwd), size, command)?
            }
        }
        Request::Control {
            session,
            token,
            request,
        } => {
            let (path, id) = resolve(state, &session)?;
            if matches!(
                request,
                protocol::Request::Input { .. }
                    | protocol::Request::Resize { .. }
                    | protocol::Request::CellSize { .. }
            ) {
                ensure!(
                    token.as_ref().is_some_and(
                        |token| state.controllers.lock().unwrap().get(&id) == Some(token)
                    ),
                    "input/resize requires the current attachment controller token"
                );
            }
            protocol::request(&path, request)?
        }
        Request::Detach { session, token } => {
            let (_, id) = resolve(state, &session)?;
            let mut controllers = state.controllers.lock().unwrap();
            ensure!(
                controllers.get(&id) == Some(&token),
                "attachment controller token is stale"
            );
            controllers.remove(&id);
            json!({ "detached": true })
        }
        Request::Attach {
            session,
            cursor,
            control,
            previous_token,
        } => {
            // Held open for the pane's life: trade the request slot for one
            // of the attachments'.
            *slot = Slot::take(&state.attached, MAX_ATTACHED).context("too many attached panes")?;
            let (path, id) = resolve(state, &session)?;
            if let Some(cursor) = &cursor {
                ensure!(
                    cursor.session_id == id,
                    "session identity changed; refusing to attach to a replacement recording"
                );
            }
            let controller = if control {
                let mut controllers = claim_control(state, &id, previous_token.as_ref())?;
                let token = uuid::Uuid::new_v4().to_string();
                controllers.insert(id.clone(), token.clone());
                Some(Controller {
                    state: Arc::clone(state),
                    id: id.clone(),
                    token,
                })
            } else {
                None
            };
            return stream_recording(stream, &path, &id, cursor, controller);
        }
    };
    wire::write(stream, &Packet::Result { value })
}

/// How long a new controller waits for a closed one to be noticed: its
/// stream sees the hang-up at its next heartbeat, every half second.
const CONTROL_HANDOVER: Duration = Duration::from_secs(2);

/// The controllers, locked, once `id` has none other than `previous`.
fn claim_control<'a>(
    state: &'a ContextState,
    id: &str,
    previous: Option<&String>,
) -> Result<std::sync::MutexGuard<'a, HashMap<String, String>>> {
    let deadline = Instant::now() + CONTROL_HANDOVER;
    loop {
        let controllers = state.controllers.lock().unwrap();
        match controllers.get(id) {
            Some(existing) if Some(existing) != previous => {
                ensure!(
                    Instant::now() < deadline,
                    "session already has an interactive controller"
                );
            }
            _ => return Ok(controllers),
        }
        drop(controllers);
        std::thread::sleep(Duration::from_millis(50));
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

fn stream_recording(
    stream: &mut UnixStream,
    path: &Path,
    id: &str,
    cursor: Option<Cursor>,
    controller: Option<Controller>,
) -> Result<()> {
    let mut store = Store::open(&path.join("session.db"), false)?;
    ensure!(
        store.id == id,
        "recording identity changed during attachment"
    );
    let mut sequence;
    if let Some(cursor) = cursor {
        store.updates(cursor.sequence)?;
        sequence = cursor.sequence;
        wire::write(
            stream,
            &Packet::Begin {
                version: VERSION,
                session_id: id.into(),
                codec: codec_id(),
                sequence,
                snapshot: false,
                token: controller.as_ref().map(|lease| lease.token.clone()),
            },
        )?;
    } else {
        let recovered = store.recover()?;
        sequence = recovered.sequence;
        let snapshot = recovered.engine.attachment_snapshot()?;
        wire::write(
            stream,
            &Packet::Begin {
                version: VERSION,
                session_id: id.into(),
                codec: codec_id(),
                sequence,
                snapshot: true,
                token: controller.as_ref().map(|lease| lease.token.clone()),
            },
        )?;
        for chunk in snapshot.chunks(16 * 1024) {
            wire::write(
                stream,
                &Packet::Snapshot {
                    bytes: chunk.to_vec(),
                },
            )?;
        }
    }
    wire::write(stream, &Packet::Ready)?;
    let mut last_status = Instant::now() - Duration::from_secs(1);
    loop {
        ensure!(
            controller.as_ref().is_none_or(Controller::current),
            "attachment controller was replaced"
        );
        let updates = store.updates(sequence)?;
        for event in updates.events {
            sequence = event.sequence;
            wire::write(stream, &Packet::Event { event })?;
        }
        if sequence == updates.committed_sequence {
            if updates.runtime.as_ref().is_some_and(|process| {
                matches!(process["phase"].as_str(), Some("exited" | "failed"))
            }) {
                return wire::write(
                    stream,
                    &Packet::End {
                        sequence,
                        process: updates.runtime,
                    },
                );
            }
            if last_status.elapsed() >= Duration::from_millis(500) {
                let status = protocol::sample_status(path, Instant::now() + STATUS_PROBE_BUDGET);
                // A busy worker can miss the RPC deadline while SQLite retries
                // storage. Only a missing/refused socket establishes that there
                // is no reachable owner; timeouts must remain reconnectable.
                let unavailable = status.as_ref().err().is_some_and(|error| {
                    error.chain().any(|cause| {
                        cause.downcast_ref::<std::io::Error>().is_some_and(|error| {
                            matches!(
                                error.kind(),
                                std::io::ErrorKind::NotFound
                                    | std::io::ErrorKind::ConnectionRefused
                            )
                        })
                    })
                });
                let (head, process) = store.head()?;
                // A worker may have committed its last output between the read
                // above and disconnecting. Drain that tail before ending.
                if head != sequence {
                    continue;
                }
                if unavailable {
                    if process.as_ref().is_some_and(|process| {
                        matches!(process["phase"].as_str(), Some("exited" | "failed"))
                    }) {
                        continue;
                    }
                    return wire::write(stream, &Packet::Offline { sequence, process });
                }
                wire::write(stream, &Packet::Heartbeat { sequence, process })?;
                last_status = Instant::now();
            }
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}
