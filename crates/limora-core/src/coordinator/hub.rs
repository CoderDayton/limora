//! One tailer per watched recording, fanned out to every viewer.
//!
//! Each attach used to poll the journal itself and rebuild its own terminal
//! engine. Now the first viewer of a recording starts a tailer task that reads
//! the journal once and publishes what it finds on a bounded broadcast queue;
//! viewers share it. The tailer stops when the last viewer leaves.
//!
//! Each event is encoded to its wire frame once, by the tailer, and the ring
//! holds only that frame; every viewer writes the same buffer.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

use anyhow::{Result, ensure};
use serde_json::Value;
use tokio::sync::{Notify, Semaphore, broadcast};

use super::STATUS_PROBE_BUDGET;
use super::wire::{self, EventRef};
use crate::limits::limits;
use crate::session::DATABASE;
use crate::storage::{JournalEvent, Store};
use crate::terminal::marks::Mark;
use crate::worker::protocol;

/// Journal poll interval for a recording whose worker sends no commit hints.
const POLL: Duration = Duration::from_millis(25);
/// Least time between hinted reads while events keep coming.
const BURST_GAP: Duration = Duration::from_millis(4);
const HEARTBEAT: Duration = Duration::from_millis(500);
/// How long a rebuilt snapshot serves new viewers before it is rebuilt.
const SNAPSHOT_TTL: Duration = Duration::from_secs(2);

/// Payload bytes all queues and cached snapshots retain right now.
static RETAINED: AtomicUsize = AtomicUsize::new(0);

/// The budget for [`RETAINED`], resolved once.
fn budget() -> usize {
    static BUDGET: OnceLock<usize> = OnceLock::new();
    *BUDGET.get_or_init(|| limits().memory_budget_bytes())
}

/// What one recording's broadcast ring retains. The ring keeps its last
/// `capacity` messages whatever their size, so payload is bounded here
/// instead: a message that would push this recording past `per_recording`
/// bytes, or all recordings past `budget`, is published without payload.
pub(super) struct Retained {
    /// Payload bytes of each message the ring still holds, oldest first.
    window: VecDeque<usize>,
    capacity: usize,
    bytes: usize,
    per_recording: usize,
    budget: usize,
}

impl Retained {
    pub(super) fn new(capacity: usize, per_recording: usize, budget: usize) -> Self {
        Self {
            window: VecDeque::with_capacity(capacity.min(4096)),
            capacity,
            bytes: 0,
            per_recording,
            budget,
        }
    }

    /// Account for the next message, carrying `size` payload bytes against
    /// the process-wide `total`; false means publish it without payload
    /// (counted as 0 bytes). Every message takes a ring slot, payload or not.
    pub(super) fn admit(&mut self, size: usize, total: &AtomicUsize) -> bool {
        if self.window.len() == self.capacity
            && let Some(old) = self.window.pop_front()
        {
            self.bytes -= old;
            total.fetch_sub(old, Ordering::Relaxed);
        }
        // Tailers check and add separately, so concurrent ones may overshoot
        // the budget by a message each.
        let fits = self.bytes + size <= self.per_recording
            && total.load(Ordering::Relaxed) + size <= self.budget;
        let kept = if fits { size } else { 0 };
        self.window.push_back(kept);
        self.bytes += kept;
        total.fetch_add(kept, Ordering::Relaxed);
        fits
    }

    /// Give back everything this recording counted.
    pub(super) fn release(&mut self, total: &AtomicUsize) {
        total.fetch_sub(self.bytes, Ordering::Relaxed);
        self.window.clear();
        self.bytes = 0;
    }
}

/// Gives a stopped tailer's bytes back on every exit path.
struct Accounted(Retained);

impl Drop for Accounted {
    fn drop(&mut self) {
        self.0.release(&RETAINED);
    }
}

/// Payload bytes a message pins in the ring: an event's encoded frame, the
/// only form of it the ring keeps.
fn payload(tail: &Tail) -> usize {
    match tail {
        Tail::Event(frame) => frame.bytes.len(),
        _ => 0,
    }
}

/// One event as the wire carries it, encoded once for every viewer.
pub(super) struct Frame {
    pub(super) sequence: i64,
    /// Length prefix and JSON body, exactly as written to a client.
    pub(super) bytes: Box<[u8]>,
}

impl Frame {
    fn new(event: &JournalEvent) -> Result<Self> {
        Ok(Self {
            sequence: event.sequence,
            // Boxing drops the growth slack, so the ring pins what it counts.
            bytes: wire::encode_frame(&EventRef::Event { event })?.into_boxed_slice(),
        })
    }
}

/// The message to publish: `tail`, or for an event over the limits its
/// payload-free `Advance`.
fn account(retained: &mut Accounted, tail: Tail) -> Tail {
    let fits = retained.0.admit(payload(&tail), &RETAINED);
    match tail {
        Tail::Event(event) if !fits => Tail::Advance {
            sequence: event.sequence,
        },
        tail => tail,
    }
}

/// What a tailer publishes.
#[derive(Clone)]
pub(super) enum Tail {
    Event(Arc<Frame>),
    /// An event held back to bound memory; viewers read it from the journal.
    Advance {
        sequence: i64,
    },
    Heartbeat {
        sequence: i64,
        process: Option<Value>,
    },
    End {
        process: Option<Value>,
    },
    Offline {
        process: Option<Value>,
    },
    Failed(Arc<str>),
}

/// A recording's terminal state at `sequence`.
#[derive(Clone)]
pub(super) struct State {
    pub(super) sequence: i64,
    pub(super) bytes: Arc<Vec<u8>>,
    pub(super) marks: Vec<Mark>,
}

struct Cached {
    at: Instant,
    state: State,
}

impl Drop for Cached {
    fn drop(&mut self) {
        RETAINED.fetch_sub(self.state.bytes.len(), Ordering::Relaxed);
    }
}

/// Count `size` bytes against `total` if that stays within `budget`.
fn charge(total: &AtomicUsize, size: usize, budget: usize) -> bool {
    if total.load(Ordering::Relaxed) + size > budget {
        return false;
    }
    total.fetch_add(size, Ordering::Relaxed);
    true
}

pub(super) struct Hub {
    pub(super) path: PathBuf,
    pub(super) id: String,
    tx: broadcast::Sender<Tail>,
    snapshot: tokio::sync::Mutex<Option<Cached>>,
    /// Set by a worker's commit hint; see [`Hubs::hint`].
    wake: Notify,
}

impl Hub {
    /// A hub with no tailer, for driving a viewer by hand.
    #[cfg(test)]
    pub(super) fn standalone(id: &str, path: &Path) -> (Arc<Self>, broadcast::Receiver<Tail>) {
        let (tx, receiver) = broadcast::channel(16);
        let hub = Arc::new(Self {
            path: path.to_owned(),
            id: id.to_owned(),
            tx,
            snapshot: tokio::sync::Mutex::new(None),
            wake: Notify::new(),
        });
        (hub, receiver)
    }

    #[cfg(test)]
    pub(super) fn publish(&self, tail: Tail) {
        let _ = self.tx.send(tail);
    }

    /// The recording's terminal state, rebuilt at most once per
    /// [`SNAPSHOT_TTL`] however many viewers ask, and only while one of the
    /// coordinator's parser slots is free.
    pub(super) async fn snapshot(&self, parsers: &Semaphore) -> Result<State> {
        let mut cached = self.snapshot.lock().await;
        if let Some(cached) = cached
            .as_ref()
            .filter(|cached| cached.at.elapsed() < SNAPSHOT_TTL)
        {
            return Ok(cached.state.clone());
        }
        // Give the expired snapshot's bytes back before building the next.
        *cached = None;
        let _slot = parsers.acquire().await?;
        let path = self.path.clone();
        let id = self.id.clone();
        let state = tokio::task::spawn_blocking(move || -> Result<_> {
            let mut store = Store::open(&path.join(DATABASE), false)?;
            ensure!(
                store.id == id,
                "recording identity changed during attachment"
            );
            let recovered = store.recover()?;
            Ok(State {
                sequence: recovered.sequence,
                bytes: Arc::new(recovered.engine.attachment_snapshot()?),
                marks: recovered.engine.marks(),
            })
        })
        .await??;
        // Over the budget the requester still gets it, uncached.
        if charge(&RETAINED, state.bytes.len(), budget()) {
            *cached = Some(Cached {
                at: Instant::now(),
                state: state.clone(),
            });
        }
        Ok(state)
    }
}

#[derive(Default)]
pub(super) struct Hubs {
    map: Mutex<HashMap<PathBuf, Weak<Hub>>>,
}

impl Hubs {
    /// The hub for the recording at `path` (identified by `id`) and a receiver
    /// subscribed to it, starting its tailer if none runs. Keyed by path, as
    /// ids may repeat across directories. Subscribing under the lock that the
    /// tailer takes to stop, which it does before publishing its final
    /// message, means a viewer either receives that message or gets a new hub.
    pub(super) fn watch(
        self: &Arc<Self>,
        id: &str,
        path: &Path,
    ) -> (Arc<Hub>, broadcast::Receiver<Tail>) {
        let mut map = self.map.lock().unwrap();
        if let Some(hub) = map.get(path).and_then(Weak::upgrade) {
            let receiver = hub.tx.subscribe();
            return (hub, receiver);
        }
        let (tx, receiver) = broadcast::channel(limits().viewer_queue_events);
        let hub = Arc::new(Hub {
            path: path.to_owned(),
            id: id.to_owned(),
            tx,
            snapshot: tokio::sync::Mutex::new(None),
            wake: Notify::new(),
        });
        map.insert(path.to_owned(), Arc::downgrade(&hub));
        tokio::spawn(tail(Arc::clone(self), Arc::clone(&hub)));
        (hub, receiver)
    }

    /// A worker says the recording at `path` committed. Only a hint: it wakes
    /// that recording's tailer if one runs, and the journal stays the truth.
    pub(super) fn hint(&self, path: &Path) {
        let hub = self.map.lock().unwrap().get(path).and_then(Weak::upgrade);
        if let Some(hub) = hub {
            hub.wake.notify_one();
        }
    }

    /// Forget `hub`; with `only_if_unwatched`, only when nobody listens.
    fn release(&self, hub: &Arc<Hub>, only_if_unwatched: bool) -> bool {
        let mut map = self.map.lock().unwrap();
        if only_if_unwatched && hub.tx.receiver_count() > 0 {
            return false;
        }
        if map
            .get(&hub.path)
            .is_some_and(|current| std::ptr::eq(current.as_ptr(), Arc::as_ptr(hub)))
        {
            map.remove(&hub.path);
        }
        true
    }
}

fn finished(process: &Option<Value>) -> bool {
    process.as_ref().is_some_and(|process| {
        matches!(
            process["phase"].as_str(),
            Some("exited" | "failed" | "replaced")
        )
    })
}

/// Read what the journal gained since `sequence`, and every half second
/// probe the worker. Returns what to publish and whether the recording is
/// over (ended, or without a reachable owner).
fn step(
    store: &mut Store,
    path: &Path,
    sequence: &mut i64,
    last_status: &mut Instant,
) -> Result<(Vec<Tail>, bool)> {
    let mut out = Vec::new();
    let updates = store.updates(*sequence)?;
    for event in updates.events {
        *sequence = event.sequence;
        out.push(Tail::Event(Arc::new(Frame::new(&event)?)));
    }
    if *sequence != updates.committed_sequence {
        return Ok((out, false));
    }
    if finished(&updates.runtime) {
        out.push(Tail::End {
            process: updates.runtime,
        });
        return Ok((out, true));
    }
    if last_status.elapsed() < HEARTBEAT {
        return Ok((out, false));
    }
    let status = protocol::sample_status(path, Instant::now() + STATUS_PROBE_BUDGET);
    // A busy worker can miss the RPC deadline while SQLite retries storage.
    // Only a missing or refused socket establishes that no owner is
    // reachable; timeouts must stay reconnectable.
    let unavailable = status.as_ref().err().is_some_and(|error| {
        error.chain().any(|cause| {
            cause.downcast_ref::<std::io::Error>().is_some_and(|error| {
                matches!(
                    error.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
                )
            })
        })
    });
    let (head, process) = store.head()?;
    // A worker may have committed its last output between the read above and
    // disconnecting. Drain that tail before ending.
    if head != *sequence {
        return Ok((out, false));
    }
    if unavailable {
        if finished(&process) {
            return Ok((out, false));
        }
        out.push(Tail::Offline { process });
        return Ok((out, true));
    }
    out.push(Tail::Heartbeat {
        sequence: *sequence,
        process,
    });
    *last_status = Instant::now();
    Ok((out, false))
}

async fn tail(hubs: Arc<Hubs>, hub: Arc<Hub>) {
    run_tail(&hubs, &hub).await;
    // A stopped tailer is the coordinator going idle: return freed heap.
    schedule_trim();
}

/// Give freed heap back to the OS once, a second after the latest tailer
/// stopped, however many stop together. glibc otherwise keeps a burst's
/// high-water mark in its per-thread arenas.
fn schedule_trim() {
    static PENDING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if PENDING.swap(true, Ordering::AcqRel) {
        return;
    }
    tokio::spawn(async {
        tokio::time::sleep(Duration::from_secs(1)).await;
        let _ = tokio::task::spawn_blocking(|| {
            #[cfg(all(target_os = "linux", target_env = "gnu"))]
            // SAFETY: malloc_trim takes no pointers and may run on any thread.
            unsafe {
                nix::libc::malloc_trim(0);
            }
        })
        .await;
        PENDING.store(false, Ordering::Release);
    });
}

async fn run_tail(hubs: &Arc<Hubs>, hub: &Arc<Hub>) {
    let (hubs, hub) = (Arc::clone(hubs), Arc::clone(hub));
    let path = hub.path.clone();
    let opened = tokio::task::spawn_blocking({
        let path = path.clone();
        move || -> Result<(Store, i64)> {
            let mut store = Store::open(&path.join(DATABASE), false)?;
            let (sequence, _) = store.head()?;
            Ok((store, sequence))
        }
    })
    .await;
    let (mut store, mut sequence) = match opened {
        Ok(Ok(opened)) => opened,
        Ok(Err(error)) => return fail(&hubs, &hub, format!("{error:#}")),
        Err(error) => return fail(&hubs, &hub, error.to_string()),
    };
    let mut last_status = Instant::now() - Duration::from_secs(1);
    let mut retained = Accounted(Retained::new(
        limits().viewer_queue_events,
        limits().viewer_queue_bytes,
        budget(),
    ));
    // Whether this recording's worker sends commit hints at all; one from
    // an older build never does, and keeps the fast poll.
    let mut hinted = false;
    loop {
        if hubs.release(&hub, true) {
            return;
        }
        // A hint that came before this read is covered by it.
        discard_hint(&hub.wake).await;
        let read_at = Instant::now();
        let path = path.clone();
        let polled = tokio::task::spawn_blocking(move || {
            let result = step(&mut store, &path, &mut sequence, &mut last_status);
            (store, sequence, last_status, result)
        })
        .await;
        let (returned, at, status, result) = match polled {
            Ok(polled) => polled,
            Err(error) => return fail(&hubs, &hub, error.to_string()),
        };
        store = returned;
        sequence = at;
        last_status = status;
        let had_events = match result {
            Ok((mut tails, done)) => {
                // The terminal tail goes last, after the hub leaves the map.
                let last = if done { tails.pop() } else { None };
                let had_events = tails
                    .iter()
                    .any(|tail| matches!(tail, Tail::Event(_) | Tail::Advance { .. }));
                for tail in tails {
                    // No receivers is fine: the next loop stops the tailer.
                    let _ = hub.tx.send(account(&mut retained, tail));
                }
                if let Some(last) = last {
                    conclude(&hubs, &hub, account(&mut retained, last));
                    return;
                }
                had_events
            }
            Err(error) => return fail(&hubs, &hub, format!("{error:#}")),
        };
        // Drop an expired snapshot rather than hold it for the hub's life.
        if let Ok(mut cached) = hub.snapshot.try_lock()
            && cached
                .as_ref()
                .is_some_and(|cached| cached.at.elapsed() >= SNAPSHOT_TTL)
        {
            // Drop releases the snapshot's bytes.
            *cached = None;
        }
        // Wait for the worker's hint. The timed read is only a fallback for a
        // lost hint, so it is slow once hints are known to arrive, and never
        // later than the next heartbeat is due.
        let fallback = if hinted {
            Duration::from_millis(limits().tail_fallback_ms)
        } else {
            POLL
        };
        let wait = fallback.min(HEARTBEAT.saturating_sub(last_status.elapsed()));
        let woke = tokio::time::timeout(wait, hub.wake.notified())
            .await
            .is_ok();
        hinted |= woke;
        // A lone commit (a keystroke's echo) is read at once; a stream of
        // them is read in batches.
        if woke && had_events {
            tokio::time::sleep_until((read_at + BURST_GAP).into()).await;
        }
    }
}

/// Consume a stored hint without waiting for one.
async fn discard_hint(wake: &Notify) {
    let mut notified = std::pin::pin!(wake.notified());
    let _ = std::future::poll_fn(|cx| std::task::Poll::Ready(notified.as_mut().poll(cx))).await;
}

fn fail(hubs: &Hubs, hub: &Arc<Hub>, message: String) {
    conclude(hubs, hub, Tail::Failed(message.into()));
}

/// End a hub: leave the map first, then publish the terminal message, so a
/// viewer that receives it and watches again gets a new hub.
fn conclude(hubs: &Hubs, hub: &Arc<Hub>, last: Tail) {
    hubs.release(hub, false);
    let _ = hub.tx.send(last);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }

    #[test]
    fn the_window_slides_and_over_limit_messages_carry_no_payload() {
        let total = AtomicUsize::new(0);
        // A ring of 3 slots, 100 bytes per recording, a budget of 1000.
        let mut retained = Retained::new(3, 100, 1000);
        assert!(retained.admit(60, &total));
        assert!(!retained.admit(60, &total), "120 > 100 in one recording");
        assert_eq!(total.load(Ordering::Relaxed), 60);
        assert!(retained.admit(40, &total));
        // The ring is full: the 60 leaves as the next message enters.
        assert!(retained.admit(60, &total));
        assert_eq!(total.load(Ordering::Relaxed), 100);
        retained.release(&total);
        assert_eq!(total.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn the_global_budget_bounds_recordings_together() {
        let total = AtomicUsize::new(0);
        let (mut a, mut b) = (Retained::new(8, 200, 150), Retained::new(8, 200, 150));
        assert!(a.admit(100, &total));
        assert!(!b.admit(100, &total), "200 > 150 across recordings");
        assert!(b.admit(50, &total));
        a.release(&total);
        assert_eq!(total.load(Ordering::Relaxed), 50);
        assert!(b.admit(100, &total));
        b.release(&total);
        assert_eq!(total.load(Ordering::Relaxed), 0);
        assert!(charge(&total, 100, 150) && !charge(&total, 100, 150));
    }

    #[test]
    fn recordings_sharing_an_id_get_separate_hubs() {
        runtime().block_on(async {
            let hubs = Arc::new(Hubs::default());
            // The tailers cannot run before the first await.
            let (a, _ra) = hubs.watch("same", Path::new("/nonexistent/a"));
            let (b, _rb) = hubs.watch("same", Path::new("/nonexistent/b"));
            let (again, _rc) = hubs.watch("same", Path::new("/nonexistent/a"));
            assert!(!Arc::ptr_eq(&a, &b));
            assert_eq!(b.path, Path::new("/nonexistent/b"));
            assert!(Arc::ptr_eq(&a, &again));
        });
    }

    fn frame(sequence: i64, size: usize) -> Tail {
        Tail::Event(Arc::new(Frame {
            sequence,
            bytes: vec![0; size].into_boxed_slice(),
        }))
    }

    #[test]
    fn an_event_over_the_limit_is_published_as_an_advance_without_payload() {
        // 100 bytes per recording; the global budget is out of the way.
        let mut retained = Accounted(Retained::new(4, 100, usize::MAX / 2));
        assert!(matches!(
            account(&mut retained, frame(1, 60)),
            Tail::Event(kept) if kept.sequence == 1
        ));
        assert!(matches!(
            account(&mut retained, frame(2, 60)),
            Tail::Advance { sequence: 2 }
        ));
        let heartbeat = Tail::Heartbeat {
            sequence: 2,
            process: None,
        };
        assert!(matches!(
            account(&mut retained, heartbeat),
            Tail::Heartbeat { sequence: 2, .. }
        ));
    }

    #[test]
    fn an_event_counts_its_frame_not_its_output() {
        assert_eq!(payload(&frame(1, 230)), 230);
        assert_eq!(payload(&Tail::Advance { sequence: 1 }), 0);
    }

    #[test]
    fn every_terminal_message_follows_the_hub_out_of_the_map() {
        for last in [
            Tail::End { process: None },
            Tail::Offline { process: None },
            Tail::Failed("gone".into()),
        ] {
            runtime().block_on(async {
                let hubs = Arc::new(Hubs::default());
                let path = Path::new("/nonexistent/conclude");
                let (hub, mut rx) = Hub::standalone("x", path);
                hubs.map
                    .lock()
                    .unwrap()
                    .insert(path.to_owned(), Arc::downgrade(&hub));
                // While the map is held, `conclude` cannot have published:
                // it leaves the map first.
                let held = hubs.map.lock().unwrap();
                let concluding = {
                    let (hubs, hub, last) = (Arc::clone(&hubs), Arc::clone(&hub), last.clone());
                    std::thread::spawn(move || conclude(&hubs, &hub, last))
                };
                std::thread::sleep(Duration::from_millis(100));
                assert!(matches!(
                    rx.try_recv(),
                    Err(broadcast::error::TryRecvError::Empty)
                ));
                drop(held);
                concluding.join().unwrap();
                let received = rx.recv().await.unwrap();
                assert_eq!(
                    std::mem::discriminant(&received),
                    std::mem::discriminant(&last)
                );
                assert!(hubs.map.lock().unwrap().get(path).is_none());
                let (fresh, _rx) = hubs.watch("x", path);
                assert!(!Arc::ptr_eq(&hub, &fresh));
            });
        }
    }

    #[test]
    fn the_terminal_message_arrives_only_after_the_hub_is_gone() {
        runtime().block_on(async {
            let hubs = Arc::new(Hubs::default());
            let path = Path::new("/nonexistent/gone");
            let (hub, mut rx) = hubs.watch("x", path);
            assert!(matches!(rx.recv().await, Ok(Tail::Failed(_))));
            assert!(hubs.map.lock().unwrap().get(path).is_none());
            let (fresh, _rx) = hubs.watch("x", path);
            assert!(!Arc::ptr_eq(&hub, &fresh));
        });
    }
}
