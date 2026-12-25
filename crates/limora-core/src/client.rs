//! Attachment driver for native views. The worker remains the writer.
//!
//! Each attachment has a mirror thread that owns the terminal engine: it
//! applies the stream, encodes input, captures frames and compresses cold
//! scrollback. The view's thread only swaps in the newest published [`View`]
//! and sends closures to run on the mirror, so it never parses, decodes or
//! waits on the engine.

mod older;
mod past;

use crate::{
    attach::{self, Delivery, Replica, Update, Wake},
    storage::Past,
    terminal::{
        Effect, Engine, Ground, Size,
        find::{Finder, Found, Search},
        status::Records,
        surface::{Cell, Colors, Frame, Placement, Surface},
    },
    worker::protocol::Request as WorkerRequest,
};
use anyhow::{Result, bail, ensure};
use ghostty_vt::mouse;
use older::{Older, Walk};
use past::{Ask, Pages};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, Receiver, Sender, SyncSender},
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
/// While output streams, frames are captured at most this often.
const FRAME_INTERVAL: Duration = Duration::from_millis(8);
/// How long the mirror sleeps with nothing to do before it rechecks.
const IDLE: Duration = Duration::from_millis(500);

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

/// What the mirror last published: everything a view reads, as plain data.
#[derive(Clone)]
pub struct View {
    /// Grows with every publication.
    pub version: u64,
    /// The captured screen; `None` until an engine exists.
    pub frame: Option<Arc<Frame>>,
    /// Changes whenever the attachment is replaced, reconnects, or ends.
    pub generation: u64,
    /// Changes when the rows come from another engine, such as a page of
    /// older history: row ids do not carry over.
    pub source: u64,
    pub connected: bool,
    pub phase: Phase,
    pub notice: String,
    /// What programs in the session report, as of the last heartbeat.
    pub status: Records,
    pub sequence: Option<i64>,
    pub size: Option<Size>,
    pub title: Option<String>,
    pub directory: Option<PathBuf>,
    pub mouse_tracking: bool,
    /// The wheel stands for the arrow keys.
    pub alternate_scroll: bool,
    /// Whether the view can scroll up, and down.
    pub scroll: (bool, bool),
    pub scrollbar: Option<ghostty_vt::terminal::Scrollbar>,
    /// How far down the screen is drawn, as a part of a row (0 to 1), and
    /// the line that shows above it then.
    pub lean: f64,
    pub above: Option<Arc<Vec<Cell>>>,
    /// Kitty images on screen, each with its pixels; empty unless asked for.
    pub placements: Arc<Vec<Placement>>,
    /// The last error of work run on the mirror.
    pub fault: Option<String>,
    pub find: Option<Arc<Found>>,
}

impl Default for View {
    fn default() -> Self {
        Self {
            version: 0,
            frame: None,
            generation: 0,
            source: 0,
            connected: false,
            phase: Phase::Connecting,
            notice: "Connecting…".into(),
            status: Records::default(),
            sequence: None,
            size: None,
            title: None,
            directory: None,
            mouse_tracking: false,
            alternate_scroll: false,
            scroll: (false, false),
            scrollbar: None,
            lean: 0.,
            above: None,
            placements: Arc::default(),
            fault: None,
            find: None,
        }
    }
}

/// Where a view `lean` above row `offset` is after moving `rows` down, held
/// to the scrollback, whose last top row is `last`.
fn glide_to(offset: u64, lean: f64, rows: f64, last: u64) -> (u64, f64) {
    let at = (offset as f64 - lean + rows).clamp(0., last as f64);
    let whole = at.round();
    if (at - whole).abs() < 1e-3 {
        return (whole as u64, 0.);
    }
    (at.ceil() as u64, at.ceil() - at)
}

#[derive(Default)]
struct Shared {
    view: Mutex<Arc<View>>,
    effects: Mutex<Vec<Effect>>,
}

type Task = Box<dyn FnOnce(&mut Mirror) + Send>;
type Setup = Box<dyn FnMut(&mut Mirror) + Send>;

enum Message {
    Run(Task),
    /// A delivery is about to be handed over.
    Stream,
    /// A control result is waiting.
    Notice,
    /// A page of older rows that was asked for.
    Past(Ask, Result<Past>),
    /// News from the search of older rows with this id.
    Walk(u64, Walk),
    Stop,
}

/// The engine's side of an attachment; lives on the mirror thread only.
pub struct Mirror {
    root: PathBuf,
    selector: String,
    replica: Replica,
    surface: Surface,
    mouse: mouse::Encoder,
    subscription: Option<Receiver<Delivery>>,
    jobs: Option<SyncSender<Job>>,
    results: Receiver<(u64, String)>,
    generation: Arc<AtomicU64>,
    connected: bool,
    phase: Phase,
    notice: String,
    fault: Option<String>,
    /// Something a view shows changed since the last publication.
    dirty: bool,
    /// Only the lean changed: the captured screen still holds.
    leaned: bool,
    /// See [`View::lean`].
    lean: f64,
    above: Option<Arc<Vec<Cell>>>,
    /// The attachment changed: the surface and the view's settings start over.
    fresh: bool,
    images: bool,
    pixels: HashMap<u32, (u64, Arc<[u8]>)>,
    setup: Option<Setup>,
    frame: Option<Arc<Frame>>,
    search: Option<Search>,
    older: Option<Older>,
    /// Searches of older rows begun so far.
    walks: u64,
    /// Where the next one looks for the match to select first.
    aim: Option<u64>,
    pages: Pages,
    colors: Option<Colors>,
    /// A cell's size in pixels, once known.
    cell: (u32, u32),
    inbox: Sender<Message>,
    version: u64,
    shared: Arc<Shared>,
    wake: Wake,
}

impl Mirror {
    pub fn engine(&self) -> Option<&Engine> {
        self.replica.engine.as_ref()
    }

    /// The engine, for a change the next frame must show. The view goes
    /// back to whole rows.
    pub fn engine_mut(&mut self) -> Option<&mut Engine> {
        self.dirty = true;
        self.lean = 0.;
        self.replica.engine.as_mut()
    }

    /// Default colors for the rows shown, older ones included.
    pub fn set_colors(&mut self, colors: &Colors) -> Result<()> {
        self.dirty = true;
        self.colors = Some(*colors);
        for engine in self.replica.engine.iter_mut().chain(self.pages.engines()) {
            engine.set_default_colors(colors)?;
        }
        Ok(())
    }

    /// Scroll the view by whole rows.
    pub fn scroll(&mut self, rows: isize) {
        self.dirty |= self.lean != 0.;
        self.lean = 0.;
        self.glide(rows as f64);
    }

    /// Scroll the view by a number of rows that need not be whole.
    pub fn glide(&mut self, rows: f64) {
        let rows = self.cross(rows);
        self.move_by(rows);
        self.prefetch();
    }

    fn move_by(&mut self, rows: f64) {
        let lean = self.lean;
        let Some(engine) = self.shown_mut() else {
            return;
        };
        let Some(bar) = engine.scrollbar() else {
            return;
        };
        let last = bar.total.saturating_sub(bar.len);
        let (offset, lean) = glide_to(bar.offset, lean, rows, last);
        if offset != bar.offset {
            engine.scroll_view(offset as isize - bar.offset as isize);
            self.dirty = true;
        }
        if lean != self.lean {
            self.lean = lean;
            self.leaned = true;
            self.dirty |= self.above.is_none();
        }
    }

    /// The engine with the mouse encoder that reports against it.
    pub fn pointer(&mut self) -> Option<(&Engine, &mut mouse::Encoder)> {
        Some((self.replica.engine.as_ref()?, &mut self.mouse))
    }

    pub fn mouse(&mut self) -> &mut mouse::Encoder {
        &mut self.mouse
    }

    pub fn surface(&mut self) -> &mut Surface {
        self.dirty = true;
        &mut self.surface
    }

    /// Whether Kitty images are read out for the view.
    pub fn set_images(&mut self, on: bool) {
        self.images = on;
        self.dirty = true;
    }

    pub fn find(&mut self, finder: Option<Finder>, generation: u64) {
        self.start_find(finder, generation);
    }

    pub fn find_step(&mut self, older: bool) {
        self.step_find(older);
    }

    /// Show `error` to the view; `None` clears it.
    pub fn report(&mut self, error: Option<String>) {
        self.fault = error;
        self.dirty = true;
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

    pub fn input(&mut self, bytes: Vec<u8>) -> Result<()> {
        match attach::input_request(bytes)? {
            Some((request, label)) => self.submit(request, label),
            None => Ok(()),
        }
    }

    /// Send typed bytes and show the live screen again. Nothing is sent
    /// for no bytes.
    pub fn send(&mut self, bytes: Vec<u8>) -> Result<()> {
        if bytes.is_empty() {
            return Ok(());
        }
        self.input(bytes)?;
        self.follow();
        Ok(())
    }

    pub fn resize(&mut self, size: Size) -> Result<()> {
        size.validate()?;
        self.submit(WorkerRequest::Resize { size }, "Resize".into())
    }

    /// Tell the worker a cell's size in pixels, and size this replica the
    /// same way, so Kitty images place alike on both.
    pub fn cell_size(&mut self, width: u16, height: u16) -> Result<()> {
        self.cell = (u32::from(width), u32::from(height));
        if let Some(engine) = self.engine_mut() {
            engine.set_cell_pixels(u32::from(width), u32::from(height))?;
        }
        self.submit(
            WorkerRequest::CellSize { width, height },
            "Cell size".into(),
        )
    }

    /// Tell the worker the window's text and background colours, for
    /// programs that ask.
    pub fn ground(&mut self, ground: Ground) -> Result<()> {
        self.submit(WorkerRequest::Ground { ground }, "Colours".into())
    }

    fn bump(&mut self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        self.fresh = true;
        self.dirty = true;
        self.lean = 0.;
        self.touch_search();
    }

    fn search_wait(&self) -> Option<Duration> {
        self.replica.engine.as_ref()?;
        self.search.as_ref().and_then(Search::wait)
    }

    fn touch_search(&mut self) {
        if let Some(search) = &mut self.search {
            search.touch();
        }
    }

    fn fail(&mut self, phase: Phase, notice: String) {
        self.bump();
        self.subscription = None;
        self.replica.disconnected();
        self.connected = false;
        self.phase = phase;
        self.notice = notice;
    }

    /// Take one delivery, waiting `wait` for it. False when none came.
    fn deliver(&mut self, wait: Duration) -> bool {
        let Some(receiver) = &self.subscription else {
            return false;
        };
        let delivery = match receiver.recv_timeout(wait) {
            Ok(delivery) => delivery,
            Err(mpsc::RecvTimeoutError::Timeout) => return false,
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                self.fail(Phase::Failed, "Attachment stream ended unexpectedly".into());
                return false;
            }
        };
        match delivery.receive(&mut self.replica) {
            Ok(Update::Pending) => {}
            Ok(Update::Changed) => {
                self.dirty = true;
                self.touch_search();
            }
            Ok(Update::Ready) => {
                self.bump();
                self.connected = true;
                self.phase = Phase::Live;
                self.notice = "Connected".into();
            }
            Ok(Update::Reconnecting(error)) => {
                self.bump();
                self.connected = false;
                self.phase = Phase::Reconnecting;
                self.notice = format!("Reconnecting; input disabled · {error}");
            }
            Ok(Update::Ended { offline }) => {
                let (phase, notice) = if offline {
                    (Phase::Offline, "Worker offline · recovered recording")
                } else {
                    (Phase::Ended, "Session ended · saved recording")
                };
                self.fail(phase, notice.into());
            }
            Err(error) => self.fail(Phase::Failed, format!("Attachment failed: {error:#}")),
        }
        true
    }

    fn notices(&mut self) {
        while let Ok((generation, notice)) = self.results.try_recv() {
            // An ended attachment keeps its final notice.
            if generation == self.generation.load(Ordering::SeqCst) && self.subscription.is_some() {
                self.notice = notice;
                self.dirty = true;
            }
        }
    }

    /// The Kitty images on screen, each carrying its pixels: a view that
    /// skips a publication still finds them in the next.
    fn placements(&mut self) -> Arc<Vec<Placement>> {
        let shown = match self.pages.page() {
            Some(page) => Some(&page.engine),
            None => self.replica.engine.as_ref(),
        };
        let Some(engine) = shown.filter(|_| self.images) else {
            self.pixels.clear();
            return Arc::default();
        };
        let cache = &self.pixels;
        let known = |id, generation| cache.get(&id).is_some_and(|(have, _)| *have == generation);
        let rows = self
            .frame
            .as_ref()
            .map_or(&[][..], |frame| &frame.cells[..]);
        let mut placements = engine.kitty_placements(rows, &known).unwrap_or_default();
        for placement in &mut placements {
            match &placement.pixels {
                Some(pixels) => {
                    self.pixels
                        .insert(placement.id, (placement.generation, Arc::clone(pixels)));
                }
                None => {
                    placement.pixels = self
                        .pixels
                        .get(&placement.id)
                        .map(|(_, pixels)| Arc::clone(pixels));
                }
            }
        }
        self.pixels
            .retain(|id, _| placements.iter().any(|placement| placement.id == *id));
        Arc::new(placements)
    }

    /// Capture and publish what changed, then wake the view.
    fn publish(&mut self) {
        if self.fresh {
            self.fresh = false;
            // A new attachment may carry a new engine; row ids do not carry over.
            if let Err(error) = self.surface.reset() {
                self.fault = Some(format!("Render failed: {error:#}"));
            }
            if let Some(mut setup) = self.setup.take() {
                setup(self);
                self.setup.get_or_insert(setup);
            }
        }
        self.check_pages();
        if let Some(engine) = self.replica.engine.as_mut() {
            if let Some(search) = &mut self.search {
                search.refresh(engine);
            }
            let effects = engine.take_effects();
            if !effects.is_empty() {
                self.shared.effects.lock().unwrap().extend(effects);
            }
        }
        self.find_older();
        let paged = self.pages.page().is_some();
        // Not `shown_mut`: the surface is borrowed too.
        let shown = match self.pages.page_mut() {
            Some(page) => Some(&mut page.engine),
            None => self.replica.engine.as_mut(),
        };
        if let Some(engine) = shown {
            // A program may have taken over the screen, with no scrollback.
            if !engine.can_scroll(-1) {
                self.lean = 0.;
            }
            self.above = None;
            let above = match self.lean > 0. {
                true => self.surface.capture_above(engine),
                false => Ok(None),
            };
            let captured = above.and_then(|above| Ok((above, self.surface.capture(engine)?)));
            match captured {
                Ok((above, mut frame)) => {
                    if paged {
                        frame.cursor = None;
                    }
                    self.above = above;
                    self.frame = Some(Arc::new(frame));
                }
                Err(error) => self.fault = Some(format!("Render failed: {error:#}")),
            }
        }
        let placements = self.placements();
        let find = self.found().map(Arc::new);
        let scroll = self.can_scroll();
        let engine = self.replica.engine.as_ref();
        self.version += 1;
        let view = View {
            version: self.version,
            frame: self.frame.clone(),
            generation: self.generation.load(Ordering::SeqCst),
            source: self.pages.source,
            connected: self.connected,
            phase: self.phase,
            notice: self.notice.clone(),
            status: self.replica.status.clone(),
            sequence: self.replica.cursor().map(|cursor| cursor.sequence),
            size: engine.and_then(|engine| engine.size().ok()),
            title: engine.and_then(Engine::title),
            directory: engine.and_then(Engine::reported_directory),
            mouse_tracking: engine.is_some_and(|engine| engine.mouse_tracking().unwrap_or(false)),
            alternate_scroll: engine
                .is_some_and(|engine| engine.alternate_scroll().unwrap_or(false)),
            scroll,
            scrollbar: self.whole_scrollbar(),
            lean: self.lean,
            above: self.above.clone(),
            placements,
            fault: self.fault.clone(),
            find,
        };
        *self.shared.view.lock().unwrap() = Arc::new(view);
        self.dirty = false;
        self.leaned = false;
        (self.wake)();
    }

    /// Whether the view can go up, and down.
    fn can_scroll(&self) -> (bool, bool) {
        self.shown().map_or((false, false), |engine| {
            (
                engine.can_scroll(-1) || self.older().is_some(),
                engine.can_scroll(1) || self.lean > 0. || self.pages.page().is_some(),
            )
        })
    }

    /// Publish the last screen again at a new lean.
    fn publish_lean(&mut self) {
        self.version += 1;
        {
            let mut shared = self.shared.view.lock().unwrap();
            let mut view = View::clone(&shared);
            view.version = self.version;
            view.lean = self.lean;
            view.scroll = self.can_scroll();
            *shared = Arc::new(view);
        }
        self.leaned = false;
        (self.wake)();
    }

    /// Serve the attachment until the client goes. Tasks run before the
    /// stream, so a burst of output delays a keystroke by one event at most.
    fn serve(mut self, inbox: Receiver<Message>) {
        let mut streaming = true;
        // Wakes seen less deliveries taken. Each wake precedes one handoff,
        // so while this is positive a delivery is still on its way.
        let mut owed: i64 = 0;
        let mut published = Instant::now();
        let mut reclaimed = Instant::now();
        loop {
            let mut worked = false;
            loop {
                match inbox.try_recv() {
                    Ok(Message::Run(task)) => {
                        task(&mut self);
                        worked = true;
                    }
                    Ok(Message::Stream) => {
                        streaming = true;
                        owed += 1;
                    }
                    Ok(Message::Notice) => worked = true,
                    Ok(Message::Past(ask, past)) => {
                        self.arrived(ask, past);
                        worked = true;
                    }
                    Ok(Message::Walk(id, walk)) => {
                        self.walked(id, walk);
                        worked = true;
                    }
                    Ok(Message::Stop) | Err(mpsc::TryRecvError::Disconnected) => {
                        return self.close();
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                }
            }
            if streaming {
                // The wake fires just before a delivery; a short wait covers
                // that gap, and a stream with gaps under 1 ms keeps draining.
                if self.deliver(Duration::from_millis(1)) {
                    owed -= 1;
                    worked = true;
                } else if self.subscription.is_none() {
                    owed = 0;
                    streaming = false;
                } else {
                    // A handoff slower than the wait is not stranded.
                    streaming = owed > 0;
                }
            }
            self.notices();
            // Once per frame while streaming, not once per delivery.
            if !streaming || reclaimed.elapsed() >= FRAME_INTERVAL {
                self.replica.reclaim();
                reclaimed = Instant::now();
            }
            let pending = self.replica.reclaiming();
            if !streaming && !self.dirty {
                self.find_older();
            }
            let search = self.search_wait();
            if search == Some(Duration::ZERO) {
                self.dirty = true;
            }
            if self.dirty && (!streaming || published.elapsed() >= FRAME_INTERVAL) {
                self.publish();
                published = Instant::now();
            } else if self.leaned && !self.dirty {
                self.publish_lean();
            }
            if worked || streaming {
                continue;
            }
            let wait = if pending {
                Duration::from_millis(1)
            } else {
                search.map_or(IDLE, |due| due.clamp(Duration::from_millis(1), IDLE))
            };
            match inbox.recv_timeout(wait) {
                Ok(Message::Run(task)) => task(&mut self),
                Ok(Message::Stream) => {
                    streaming = true;
                    owed += 1;
                }
                Ok(Message::Notice) => {}
                Ok(Message::Past(ask, past)) => self.arrived(ask, past),
                Ok(Message::Walk(id, walk)) => self.walked(id, walk),
                Ok(Message::Stop) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return self.close();
                }
                // A missed wake must not strand a delivery.
                Err(mpsc::RecvTimeoutError::Timeout) => streaming = !pending,
            }
        }
    }

    fn close(mut self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        self.subscription = None;
        self.jobs = None;
        if let Some(token) = self.replica.controller_token() {
            attach::detach(&self.root, &self.selector, token);
        }
    }
}

/// A view's handle on its attachment. Nothing here touches the engine or
/// does socket I/O: reads come from the last published [`View`], and
/// everything else is queued for the mirror thread.
pub struct Client {
    inbox: Sender<Message>,
    shared: Arc<Shared>,
    view: Arc<View>,
}

impl Client {
    pub fn connect(root: &Path, selector: &str) -> Self {
        Self::connect_with_wake(root, selector, Arc::new(|| {}))
    }

    /// `wake` runs on the mirror thread whenever a new [`View`] is published.
    pub fn connect_with_wake(
        root: &Path,
        selector: &str,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        let (inbox, messages) = mpsc::channel::<Message>();
        let (jobs, receiver) = mpsc::sync_channel::<Job>(QUEUE);
        let (results, completed) = mpsc::channel();
        let generation = Arc::new(AtomicU64::new(0));
        let current = Arc::clone(&generation);
        let request_root = root.to_owned();
        let request_selector = selector.to_owned();
        let noticed = inbox.clone();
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
                    let _ = noticed.send(Message::Notice);
                    continue;
                }
                // A worker from an older build refuses the cell size and the
                // colours; it only means no images and the default colours
                // there, so it goes unannounced.
                let quiet = matches!(
                    job.request,
                    WorkerRequest::CellSize { .. } | WorkerRequest::Ground { .. }
                );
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
                    let _ = noticed.send(Message::Notice);
                }
            }
        });
        let shared = Arc::new(Shared::default());
        let (root, selector) = (root.to_owned(), selector.to_owned());
        let (published, stream) = (Arc::clone(&shared), inbox.clone());
        let returns = inbox.clone();
        std::thread::Builder::new()
            .name("mirror".into())
            .spawn(move || {
                // Engine handles are tied to their thread, so they are made here.
                let made = Surface::new().and_then(|surface| Ok((surface, mouse::Encoder::new()?)));
                let (surface, mouse) = match made {
                    Ok(made) => made,
                    Err(error) => {
                        let view = View {
                            version: 1,
                            phase: Phase::Failed,
                            notice: format!("Render failed: {error:#}"),
                            ..View::default()
                        };
                        *published.view.lock().unwrap() = Arc::new(view);
                        return wake();
                    }
                };
                let stream: Wake = Arc::new(move || {
                    let _ = stream.send(Message::Stream);
                });
                Mirror {
                    subscription: Some(attach::subscribe(&root, &selector, true, stream)),
                    root,
                    selector,
                    replica: Replica::watching(),
                    surface,
                    mouse,
                    jobs: Some(jobs),
                    results: completed,
                    generation,
                    connected: false,
                    phase: Phase::Connecting,
                    notice: "Connecting…".into(),
                    fault: None,
                    dirty: false,
                    leaned: false,
                    lean: 0.,
                    above: None,
                    fresh: false,
                    images: false,
                    pixels: HashMap::new(),
                    setup: None,
                    frame: None,
                    search: None,
                    older: None,
                    walks: 0,
                    aim: None,
                    pages: Pages::default(),
                    colors: None,
                    cell: (0, 0),
                    inbox: returns,
                    version: 0,
                    shared: published,
                    wake,
                }
                .serve(messages);
            })
            .expect("start the mirror thread");
        Self {
            inbox,
            shared,
            view: Arc::default(),
        }
    }

    /// Swap in the newest published view. True when it is a new one.
    pub fn poll(&mut self) -> bool {
        let latest = Arc::clone(&self.shared.view.lock().unwrap());
        let changed = latest.version != self.view.version;
        self.view = latest;
        changed
    }

    /// The view as of the last [`poll`](Self::poll).
    pub fn view(&self) -> &View {
        &self.view
    }

    /// What output asked of the window since the last call.
    pub fn take_effects(&self) -> Vec<Effect> {
        std::mem::take(&mut *self.shared.effects.lock().unwrap())
    }

    /// Run `task` on the mirror thread, after everything queued before it.
    pub fn run(&self, task: impl FnOnce(&mut Mirror) + Send + 'static) {
        let _ = self.inbox.send(Message::Run(Box::new(task)));
    }

    /// Run `task` on the mirror thread and wait for its answer. For tests
    /// and tools; a view must not wait on the engine.
    pub fn ask<T: Send + 'static>(
        &self,
        task: impl FnOnce(&mut Mirror) -> T + Send + 'static,
    ) -> Option<T> {
        let (answer, answered) = mpsc::channel();
        self.run(move |mirror| {
            let _ = answer.send(task(mirror));
        });
        answered.recv_timeout(Duration::from_secs(5)).ok()
    }

    /// Run `setup` now and again for every new attachment, before its first
    /// frame: the view's colors and settings, which live in the engine.
    pub fn setup(&self, mut setup: impl FnMut(&mut Mirror) + Send + 'static) {
        self.run(move |mirror| {
            setup(mirror);
            mirror.setup = Some(Box::new(setup));
            mirror.dirty = true;
        });
    }

    pub fn phase(&self) -> Phase {
        self.view.phase
    }
    pub fn status(&self) -> &Records {
        &self.view.status
    }
    pub fn generation(&self) -> u64 {
        self.view.generation
    }
    pub fn connected(&self) -> bool {
        self.view.connected
    }
    pub fn notice(&self) -> &str {
        &self.view.notice
    }
    pub fn sequence(&self) -> Option<i64> {
        self.view.sequence
    }

    /// Queue work that talks to the session; refused while disconnected.
    /// An error found later, on the mirror, shows as the view's `fault`,
    /// and the next success clears it.
    pub fn attempt(
        &self,
        task: impl FnOnce(&mut Mirror) -> Result<()> + Send + 'static,
    ) -> Result<()> {
        ensure!(self.view.connected, "input disabled while disconnected");
        self.run(move |mirror| match task(mirror) {
            Err(error) => mirror.report(Some(error.to_string())),
            Ok(()) if mirror.fault.is_some() => mirror.report(None),
            Ok(()) => {}
        });
        Ok(())
    }

    pub fn input(&self, bytes: Vec<u8>) -> Result<()> {
        self.attempt(move |mirror| mirror.input(bytes))
    }

    pub fn resize(&self, size: Size) -> Result<()> {
        size.validate()?;
        self.attempt(move |mirror| mirror.resize(size))
    }

    pub fn cell_size(&self, width: u16, height: u16) -> Result<()> {
        self.attempt(move |mirror| mirror.cell_size(width, height))
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        // The mirror detaches on its own thread; nothing waits here.
        let _ = self.inbox.send(Message::Stop);
    }
}

#[cfg(test)]
mod tests {
    use super::glide_to;

    #[test]
    fn gliding_stops_between_rows_and_at_both_ends() {
        assert_eq!(glide_to(10, 0., -0.25, 10), (10, 0.25));
        assert_eq!(glide_to(10, 0.25, -1., 10), (9, 0.25));
        assert_eq!(glide_to(9, 0.25, 0.25, 10), (9, 0.));
        assert_eq!(glide_to(9, 0.25, 9., 10), (10, 0.));
        assert_eq!(glide_to(1, 0.5, -3., 10), (0, 0.));
        assert_eq!(glide_to(0, 0., 2., 0), (0, 0.));
        // Many small steps add up to whole rows.
        let mut at = (10, 0.);
        for _ in 0..30 {
            at = glide_to(at.0, at.1, -0.1, 10);
        }
        assert_eq!(at, (7, 0.));
    }
}
