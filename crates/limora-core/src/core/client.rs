//! Nonblocking attachment driver shared by native views. The worker remains the writer.

use super::{
    attach::{self, Delivery, Replica, Update, Wake},
    worker::protocol::Request as WorkerRequest,
};
use crate::terminal::{Engine, Size};
use anyhow::{Result, bail, ensure};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    time::{Duration, Instant},
};

struct Job {
    generation: u64,
    token: String,
    request: WorkerRequest,
    label: String,
}

/// Pending control requests; sized so fast typing never fills it between round trips.
const QUEUE: usize = 256;

/// Folds input already waiting behind `job` into one request, up to the input limit.
/// Returns the first job that could not be folded.
fn merge(job: &mut Job, receiver: &Receiver<Job>) -> Option<Job> {
    let WorkerRequest::Input { bytes, .. } = &mut job.request else {
        return None;
    };
    let max = crate::limits::limits().max_input;
    while let Ok(next) = receiver.try_recv() {
        match &next.request {
            WorkerRequest::Input { bytes: more, .. }
                if next.generation == job.generation && bytes.len() + more.len() <= max =>
            {
                bytes.extend_from_slice(more);
            }
            _ => return Some(next),
        }
    }
    None
}

/// Where the attachment stands, for views that must not imply a dead program runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Connecting,
    Live,
    Reconnecting,
    /// The program exited; the saved recording is shown.
    Ended,
    /// The worker is gone; the recovered recording is shown.
    Offline,
    Failed,
}

/// UI-owned passive replica with bounded background control requests.
/// No socket I/O runs in `poll`, `input`, or `resize`.
pub struct Client {
    root: PathBuf,
    selector: String,
    replica: Replica,
    subscription: Option<Receiver<Delivery>>,
    jobs: Option<SyncSender<Job>>,
    results: Receiver<(u64, String)>,
    generation: Arc<AtomicU64>,
    connected: bool,
    phase: Phase,
    notice: String,
}

impl Client {
    pub fn connect(root: &Path, selector: &str) -> Self {
        Self::connect_with_wake(root, selector, Arc::new(|| {}))
    }

    /// `wake` runs on a transport thread whenever `poll` has new work.
    pub fn connect_with_wake(
        root: &Path,
        selector: &str,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        let wake: Wake = wake;
        let job_wake = Arc::clone(&wake);
        let (jobs, receiver) = mpsc::sync_channel::<Job>(QUEUE);
        let (results, completed) = mpsc::channel();
        let generation = Arc::new(AtomicU64::new(0));
        let current = Arc::clone(&generation);
        let request_root = root.to_owned();
        let request_selector = selector.to_owned();
        std::thread::spawn(move || {
            let mut carried = None;
            while let Some(mut job) = carried.take().or_else(|| receiver.recv().ok()) {
                carried = merge(&mut job, &receiver);
                if job.generation != current.load(Ordering::SeqCst) {
                    // Accepted, then the attachment changed: report it, never resend.
                    let notice = format!("{} dropped by reconnect; not sent", job.label);
                    if results
                        .send((current.load(Ordering::SeqCst), notice))
                        .is_err()
                    {
                        break;
                    }
                    job_wake();
                    continue;
                }
                // A worker from an older build refuses the cell size; it
                // only means no images there, so it goes unannounced.
                let quiet = matches!(job.request, WorkerRequest::CellSize { .. });
                let result = attach::control(
                    &request_root,
                    &request_selector,
                    Some(job.token),
                    job.request,
                );
                if let Some(notice) = attach::control_notice(&job.label, result).filter(|_| !quiet)
                {
                    if results.send((job.generation, notice)).is_err() {
                        break;
                    }
                    job_wake();
                }
            }
        });
        Self {
            root: root.into(),
            selector: selector.into(),
            replica: Replica::watching(),
            subscription: Some(attach::subscribe(root, selector, true, wake)),
            jobs: Some(jobs),
            results: completed,
            generation,
            connected: false,
            phase: Phase::Connecting,
            notice: "Connecting…".into(),
        }
    }

    /// Drain only a bounded amount of transport work per UI tick.
    pub fn poll(&mut self) -> bool {
        let until = Instant::now() + Duration::from_millis(4);
        let mut changed = false;
        for index in 0..64 {
            let Some(receiver) = &self.subscription else {
                break;
            };
            // Deliveries are rendezvous handoffs and the wake fires just before
            // one; a short first wait covers that gap. After that a stream with
            // gaps under 1 ms drains in one batch within the budget, and an
            // idle one releases the UI thread: the next delivery fires its own
            // wake.
            let wait = if index == 0 {
                Duration::from_millis(1)
            } else {
                until
                    .saturating_duration_since(Instant::now())
                    .min(Duration::from_millis(1))
            };
            let received = receiver.recv_timeout(wait);
            let delivery = match received {
                Ok(delivery) => delivery,
                Err(mpsc::RecvTimeoutError::Timeout) => break,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    self.fail(Phase::Failed, "Attachment stream ended unexpectedly".into());
                    return true;
                }
            };
            match delivery.receive(&mut self.replica) {
                Ok(Update::Pending) => {}
                Ok(Update::Changed) => changed = true,
                Ok(Update::Ready) => {
                    self.generation.fetch_add(1, Ordering::SeqCst);
                    self.connected = true;
                    self.phase = Phase::Live;
                    self.notice = "Connected".into();
                    changed = true;
                }
                Ok(Update::Reconnecting(error)) => {
                    self.generation.fetch_add(1, Ordering::SeqCst);
                    self.connected = false;
                    self.phase = Phase::Reconnecting;
                    self.notice = format!("Reconnecting; input disabled · {error}");
                    changed = true;
                }
                Ok(Update::Ended { offline }) => {
                    let (phase, notice) = if offline {
                        (Phase::Offline, "Worker offline · recovered recording")
                    } else {
                        (Phase::Ended, "Session ended · saved recording")
                    };
                    self.fail(phase, notice.into());
                    return true;
                }
                Err(error) => {
                    self.fail(Phase::Failed, format!("Attachment failed: {error:#}"));
                    return true;
                }
            }
            if Instant::now() >= until {
                break;
            }
        }
        while let Ok((generation, notice)) = self.results.try_recv() {
            // An ended attachment keeps its final notice.
            if generation == self.generation.load(Ordering::SeqCst) && self.subscription.is_some() {
                self.notice = notice;
                changed = true;
            }
        }
        changed
    }

    fn fail(&mut self, phase: Phase, notice: String) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        self.subscription = None;
        self.replica.disconnected();
        self.connected = false;
        self.phase = phase;
        self.notice = notice;
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }

    /// What programs in the session report, as of the last heartbeat.
    pub fn status(&self) -> &crate::terminal::status::Records {
        &self.replica.status
    }

    pub fn engine(&self) -> Option<&Engine> {
        self.replica.engine.as_ref()
    }
    pub fn engine_mut(&mut self) -> Option<&mut Engine> {
        self.replica.engine.as_mut()
    }
    /// Changes whenever the attachment is replaced, reconnects, or ends.
    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::SeqCst)
    }
    pub fn connected(&self) -> bool {
        self.connected
    }
    pub fn notice(&self) -> &str {
        &self.notice
    }
    pub fn sequence(&self) -> Option<i64> {
        self.replica.cursor().map(|cursor| cursor.sequence)
    }

    fn submit(&self, request: WorkerRequest, label: String) -> Result<()> {
        ensure!(self.connected, "input disabled while disconnected");
        let Some(token) = self.replica.controller_token() else {
            bail!("attachment has no controller")
        };
        self.jobs
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("client is closed"))?
            .try_send(Job {
                generation: self.generation.load(Ordering::SeqCst),
                token,
                request,
                label,
            })
            .map_err(|_| anyhow::anyhow!("control queue is full; nothing sent"))
    }

    pub fn input(&self, bytes: Vec<u8>) -> Result<()> {
        match attach::input_request(bytes)? {
            Some((request, label)) => self.submit(request, label),
            None => Ok(()),
        }
    }

    pub fn resize(&self, size: Size) -> Result<()> {
        size.validate()?;
        self.submit(WorkerRequest::Resize { size }, "Resize".into())
    }

    /// Tell the worker a cell's size in pixels, and size this window's own
    /// replica the same way, so Kitty images place alike on both.
    pub fn cell_size(&mut self, width: u16, height: u16) -> Result<()> {
        if let Some(engine) = self.replica.engine.as_mut() {
            engine.set_cell_pixels(u32::from(width), u32::from(height))?;
        }
        self.submit(
            WorkerRequest::CellSize { width, height },
            "Cell size".into(),
        )
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        self.subscription = None;
        self.jobs = None;
        if let Some(token) = self.replica.controller_token() {
            attach::detach(&self.root, &self.selector, token);
        }
    }
}
