//! Passive terminal replica and reconnecting interactive CLI attachment.

use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use crossterm::{
    cursor,
    event::{self, Event as HostEvent, KeyCode, KeyEvent, KeyModifiers},
    execute,
    terminal::{self, DisableLineWrap, EnableLineWrap, EnterAlternateScreen, LeaveAlternateScreen},
};
use serde_json::json;

use crate::{
    coordinator::{
        self,
        wire::{self, Cursor, Packet, Request, VERSION},
    },
    storage::Past,
    terminal::{Engine, Event, Size, codec_id, marks::Mark, presentation, status::Records},
    worker::{
        COMPRESS_BYTES, COMPRESS_IDLE,
        protocol::{self, Request as WorkerRequest},
    },
};
use ghostty_vt::terminal::{CompressionActivity, CompressionResult};

#[derive(Clone, Default)]
struct Bookmark {
    cursor: Option<Cursor>,
    id: Option<String>,
    token: Option<String>,
}

/// Longest one tick spends compressing; passes continue on the next tick.
const RECLAIM_BUDGET: Duration = Duration::from_millis(1);

/// When the replica's cold scrollback was last compressed, and whether it is due.
#[derive(Default)]
struct Reclaim {
    /// Output applied since a pass began.
    applied: usize,
    /// The engine's activity token when the last pass finished.
    settled: Option<CompressionActivity>,
    /// The latest token seen, and when it first showed.
    seen: Option<(CompressionActivity, Instant)>,
    /// A pass has steps left.
    pending: bool,
}

#[derive(Default)]
pub struct Replica {
    pub engine: Option<Engine>,
    reclaim: Reclaim,
    bookmark: Bookmark,
    snapshot: Option<(i64, Vec<u8>)>,
    /// The marks that came with it.
    marks: Option<Vec<Mark>>,
    connected: bool,
    awaiting_ready: bool,
    /// What programs report, as of the last heartbeat or end.
    pub status: Records,
    /// Engines queue bells, clipboard writes and notifications for a
    /// window that drains them; a plain attach never does.
    pub watch: bool,
}

impl Replica {
    /// A replica for a window, which drains its engine's effects.
    pub fn watching() -> Self {
        Self {
            watch: true,
            ..Self::default()
        }
    }

    pub fn cursor(&self) -> Option<Cursor> {
        self.bookmark.cursor.clone()
    }

    /// Compress cold scrollback after enough output, or once the engine has
    /// been quiet (no output, and no history read back by scrolling). Call it
    /// once per tick, not per event or frame. A tick spends at most
    /// `RECLAIM_BUDGET`; storage only, so a failure is not a fault.
    pub fn reclaim(&mut self) {
        self.reclaim_at(Instant::now());
    }

    /// Whether a compression pass stopped at its budget and wants another tick.
    pub fn reclaiming(&self) -> bool {
        self.reclaim.pending
    }

    pub(crate) fn reclaim_at(&mut self, now: Instant) {
        let Some(engine) = self.engine.as_mut() else {
            return;
        };
        let Ok(activity) = engine.compression_activity() else {
            return;
        };
        let state = &mut self.reclaim;
        if state.seen.is_none_or(|(seen, _)| seen != activity) {
            state.seen = Some((activity, now));
        }
        let quiet = state
            .seen
            .is_some_and(|(_, at)| now.saturating_duration_since(at) >= COMPRESS_IDLE);
        if !state.pending {
            if state.settled == Some(activity) || (state.applied < COMPRESS_BYTES && !quiet) {
                return;
            }
            state.applied = 0;
        }
        let begun = Instant::now();
        loop {
            match engine.compress(false) {
                Ok(CompressionResult::Pending) => {
                    state.pending = true;
                    if begun.elapsed() >= RECLAIM_BUDGET {
                        return;
                    }
                }
                _ => {
                    state.pending = false;
                    state.settled = engine.compression_activity().ok();
                    return;
                }
            }
        }
    }
    pub fn view(&self) -> Result<crate::terminal::TerminalView> {
        self.engine
            .as_ref()
            .context("attachment snapshot is incomplete")?
            .view()
    }

    /// Returns true only on an explicit terminal/disconnected end of the stream.
    pub fn apply(&mut self, packet: Packet) -> Result<bool> {
        match packet {
            Packet::Begin {
                version,
                session_id,
                codec,
                sequence,
                snapshot,
                token,
                marks,
            } => {
                ensure!(
                    !self.connected && !self.awaiting_ready,
                    "unexpected attachment boundary"
                );
                ensure!(
                    version == VERSION && codec == codec_id(),
                    "incompatible attachment protocol or terminal codec"
                );
                ensure!(sequence >= 0, "invalid attachment sequence");
                ensure!(
                    self.bookmark
                        .cursor
                        .as_ref()
                        .is_none_or(|cursor| sequence >= cursor.sequence),
                    "attachment state regressed"
                );
                ensure!(
                    self.bookmark.id.as_ref().is_none_or(|id| id == &session_id),
                    "attachment session identity changed"
                );
                self.connected = false;
                self.awaiting_ready = true;
                self.bookmark.id = Some(session_id.clone());
                self.bookmark.token = token;
                self.marks = marks;
                if snapshot {
                    self.snapshot = Some((sequence, Vec::new()));
                } else {
                    ensure!(
                        self.engine.is_some()
                            && self.bookmark.cursor
                                == Some(Cursor {
                                    session_id,
                                    sequence
                                }),
                        "invalid attachment resume boundary"
                    );
                    self.snapshot = None;
                }
            }
            Packet::Snapshot { bytes } => {
                let (_, snapshot) = self
                    .snapshot
                    .as_mut()
                    .context("snapshot data without a snapshot boundary")?;
                ensure!(
                    snapshot.len() + bytes.len() <= crate::limits::limits().max_snapshot,
                    "attachment snapshot exceeds limit"
                );
                snapshot.extend(bytes);
            }
            Packet::Ready => {
                ensure!(self.awaiting_ready, "attachment ready without a boundary");
                if let Some((sequence, bytes)) = self.snapshot.take() {
                    let mut engine = match self.marks.take() {
                        Some(marks) => Engine::restore_marked(&bytes, &marks)?,
                        None => Engine::restore(&bytes)?,
                    };
                    // Only output after the snapshot rings or copies.
                    if self.watch {
                        engine.watch();
                    }
                    self.engine = Some(engine);
                    self.reclaim = Reclaim::default();
                    self.bookmark.cursor = Some(Cursor {
                        session_id: self
                            .bookmark
                            .id
                            .clone()
                            .context("missing attachment identity")?,
                        sequence,
                    });
                }
                ensure!(
                    self.engine.is_some(),
                    "attachment ready without terminal state"
                );
                self.connected = true;
                self.awaiting_ready = false;
            }
            Packet::Event { event } => {
                ensure!(self.connected, "event before attachment is ready");
                let cursor = self
                    .bookmark
                    .cursor
                    .as_mut()
                    .context("event without cursor")?;
                ensure!(
                    event.sequence
                        == cursor
                            .sequence
                            .checked_add(1)
                            .context("attachment sequence exhausted")?,
                    "attachment sequence gap"
                );
                self.engine
                    .as_mut()
                    .context("event without terminal")?
                    .replayed(event.sequence, &event.event)?;
                if let Event::Output(bytes) = &event.event {
                    self.reclaim.applied = self.reclaim.applied.saturating_add(bytes.len());
                }
                cursor.sequence = event.sequence;
            }
            Packet::Heartbeat {
                sequence,
                ref process,
            }
            | Packet::End {
                sequence,
                ref process,
            }
            | Packet::Offline {
                sequence,
                ref process,
            } => {
                self.status = process
                    .as_ref()
                    .and_then(|process| serde_json::from_value(process["status"].clone()).ok())
                    .unwrap_or_default();
                // A worker gone offline took its programs with it.
                if matches!(packet, Packet::Offline { .. }) {
                    self.status.program_ended();
                }
                ensure!(
                    self.connected
                        && self
                            .bookmark
                            .cursor
                            .as_ref()
                            .is_some_and(|cursor| cursor.sequence == sequence),
                    "attachment end/heartbeat sequence mismatch"
                );
                return Ok(matches!(
                    packet,
                    Packet::End { .. } | Packet::Offline { .. }
                ));
            }
            Packet::Error { message } => bail!("{message}"),
            Packet::Result { .. } => bail!("unexpected attachment response"),
        }
        Ok(false)
    }

    pub fn disconnected(&mut self) {
        self.connected = false;
        self.snapshot = None;
        self.awaiting_ready = false;
    }
}

pub struct Delivery {
    packet: std::result::Result<Packet, String>,
    ack: SyncSender<Bookmark>,
}

impl Delivery {
    pub fn receive(self, replica: &mut Replica) -> Result<Update> {
        let update = match self.packet {
            Ok(packet) => {
                let update = match &packet {
                    Packet::Ready => Update::Ready,
                    Packet::Event { .. } => Update::Changed,
                    Packet::End { .. } => Update::Ended { offline: false },
                    Packet::Offline { .. } => Update::Ended { offline: true },
                    _ => Update::Pending,
                };
                // Only packets that change nothing else can report a status.
                let status = matches!(update, Update::Pending).then(|| replica.status.clone());
                replica.apply(packet)?;
                match update {
                    Update::Pending if status.as_ref() != Some(&replica.status) => Update::Changed,
                    update => update,
                }
            }
            Err(error) => {
                replica.disconnected();
                Update::Reconnecting(error)
            }
        };
        let _ = self.ack.send(replica.bookmark.clone());
        Ok(update)
    }
}

pub enum Update {
    Pending,
    Ready,
    Changed,
    Ended { offline: bool },
    Reconnecting(String),
}

/// Called from transport threads before a delivery or result is handed over.
pub type Wake = std::sync::Arc<dyn Fn() + Send + Sync>;

/// How long closing a view waits for the coordinator to release its controller.
pub const DETACH_TIMEOUT: Duration = Duration::from_millis(500);

/// How long a page of older rows may take. The first one of a recording made
/// before keyframes were kept replays all of it.
const PAST_TIMEOUT: Duration = Duration::from_secs(120);

pub fn subscribe(root: &Path, session: &str, interactive: bool, wake: Wake) -> Receiver<Delivery> {
    let (sender, receiver) = mpsc::sync_channel(0);
    let root = root.to_owned();
    let session = session.to_owned();
    std::thread::spawn(move || network(root, session, interactive, sender, wake));
    receiver
}

/// A page of rows older than a view of `session` holds, for the mark `mark`
/// of the recording `recording`; see [`crate::storage::past`].
pub fn past(
    root: &Path,
    session: &str,
    recording: String,
    mark: Mark,
    line: Option<u64>,
) -> Result<Past> {
    let request = Request::Past {
        session: session.into(),
        recording,
        mark,
        line,
    };
    let mut stream = coordinator::connect(root, request)?;
    let mut packet: Packet = wire::read_within(&mut stream, false, PAST_TIMEOUT)?;
    let mut page = None;
    loop {
        match (packet, &mut page) {
            (
                Packet::Begin {
                    version,
                    session_id: recording,
                    codec,
                    marks: Some(marks),
                    ..
                },
                None,
            ) => {
                ensure!(
                    version == VERSION && codec == codec_id(),
                    "incompatible attachment protocol or terminal codec"
                );
                page = Some(Past {
                    recording,
                    snapshot: Vec::new(),
                    marks,
                });
            }
            (Packet::Snapshot { bytes }, Some(page)) => {
                ensure!(
                    page.snapshot.len() + bytes.len() <= crate::limits::limits().max_snapshot,
                    "attachment snapshot exceeds limit"
                );
                page.snapshot.extend(bytes);
            }
            (Packet::Ready, _) => return page.context("no page of older rows"),
            (Packet::Error { message }, _) => bail!("{message}"),
            _ => bail!("unexpected coordinator response"),
        }
        packet = wire::read_packet(&mut stream)?;
    }
}

/// Bounded best-effort release of the controller lease.
pub fn detach(root: &Path, session: &str, token: String) {
    let _ = coordinator::request_within(
        root,
        Request::Detach {
            session: session.into(),
            token,
        },
        DETACH_TIMEOUT,
    );
}

pub fn control(
    root: &Path,
    session: &str,
    token: Option<String>,
    request: WorkerRequest,
) -> Result<serde_json::Value> {
    // An input may take up to its 30 s cap in the worker, inside the
    // coordinator's worker exchange.
    let timeout = if matches!(request, WorkerRequest::Input { .. }) {
        protocol::INPUT_CONTROL_TIMEOUT
    } else {
        Duration::from_secs(3)
    };
    coordinator::request_within(
        root,
        Request::Control {
            session: session.into(),
            token,
            request,
        },
        timeout,
    )
}

/// A labelled input request, or `None` for nothing to send.
pub fn input_request(bytes: Vec<u8>) -> Result<Option<(WorkerRequest, String)>> {
    if bytes.is_empty() {
        return Ok(None);
    }
    let max = crate::limits::limits().max_input;
    ensure!(
        bytes.len() <= max,
        "input/paste exceeds {max} bytes; nothing sent"
    );
    let id = uuid::Uuid::new_v4().to_string();
    Ok(Some((
        WorkerRequest::Input {
            id: id.clone(),
            bytes,
        },
        format!("Input {id}"),
    )))
}

/// A notice for any control outcome other than a full write. Never retried.
pub fn control_notice(label: &str, result: Result<serde_json::Value>) -> Option<String> {
    match result {
        Ok(value)
            if value
                .get("delivery")
                .is_some_and(|delivery| delivery != "written") =>
        {
            Some(format!("{label}: {} (not retried)", value["delivery"]))
        }
        Err(error) => Some(format!("{label} uncertain; not retried: {error:#}")),
        _ => None,
    }
}

impl Replica {
    pub fn controller_token(&self) -> Option<String> {
        self.bookmark.token.clone()
    }
}

fn network(
    root: PathBuf,
    session: String,
    interactive: bool,
    sender: SyncSender<Delivery>,
    wake: Wake,
) {
    let mut bookmark = Bookmark::default();
    loop {
        let request = Request::Attach {
            // The selector may disambiguate directories with the same UUID.
            // Identity remains pinned independently by the cursor and replica.
            session: session.clone(),
            cursor: bookmark.cursor.clone(),
            control: interactive,
            previous_token: bookmark.token.clone(),
        };
        let result = coordinator::connect(&root, request);
        let mut stream = match result {
            Ok(stream) => stream,
            Err(error) => {
                if !deliver(&sender, &wake, Err(format!("{error:#}")), &mut bookmark) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(250));
                continue;
            }
        };
        loop {
            match wire::read_packet(&mut stream) {
                Ok(packet) => {
                    let ended = matches!(
                        packet,
                        Packet::End { .. } | Packet::Offline { .. } | Packet::Error { .. }
                    );
                    if !deliver(&sender, &wake, Ok(packet), &mut bookmark) || ended {
                        return;
                    }
                }
                Err(error) => {
                    if !deliver(&sender, &wake, Err(format!("{error:#}")), &mut bookmark) {
                        return;
                    }
                    break;
                }
            }
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

fn deliver(
    sender: &SyncSender<Delivery>,
    wake: &Wake,
    packet: std::result::Result<Packet, String>,
    bookmark: &mut Bookmark,
) -> bool {
    let (ack, receiver) = mpsc::sync_channel(0);
    wake();
    if sender.send(Delivery { packet, ack }).is_err() {
        return false;
    }
    match receiver.recv() {
        Ok(updated) => {
            *bookmark = updated;
            true
        }
        Err(_) => false,
    }
}

struct Screen;
impl Screen {
    fn enter() -> Result<Self> {
        ensure!(
            io::stdin().is_terminal() && io::stdout().is_terminal(),
            "interactive attach requires a terminal; use --json for a pipe"
        );
        terminal::enable_raw_mode()?;
        let guard = Self;
        execute!(
            io::stdout(),
            EnterAlternateScreen,
            DisableLineWrap,
            event::EnableBracketedPaste
        )?;
        Ok(guard)
    }
}
impl Drop for Screen {
    fn drop(&mut self) {
        let _ = execute!(
            io::stdout(),
            event::DisableBracketedPaste,
            EnableLineWrap,
            cursor::Show,
            crossterm::style::ResetColor,
            crossterm::style::SetAttribute(crossterm::style::Attribute::Reset),
            LeaveAlternateScreen
        );
        let _ = terminal::disable_raw_mode();
    }
}

pub fn run(root: &Path, session: &str, json_output: bool) -> Result<()> {
    let _screen = if json_output {
        None
    } else {
        Some(Screen::enter()?)
    };
    let receiver = subscribe(root, session, !json_output, std::sync::Arc::new(|| {}));
    run_loop(root, session, receiver, json_output)
}

fn run_loop(
    root: &Path,
    session: &str,
    receiver: Receiver<Delivery>,
    json_output: bool,
) -> Result<()> {
    let mut replica = Replica::default();
    let result = drive_loop(root, session, receiver, json_output, &mut replica);
    if let Some(token) = replica.controller_token() {
        detach(root, session, token);
    }
    result
}

fn drive_loop(
    root: &Path,
    session: &str,
    receiver: Receiver<Delivery>,
    json_output: bool,
    replica: &mut Replica,
) -> Result<()> {
    let mut notice = "Connecting; Ctrl-] detaches".to_owned();
    let mut dirty = true;
    let mut stream_ended = false;
    let mut last_draw = Instant::now() - Duration::from_secs(1);
    loop {
        match receiver.recv_timeout(Duration::from_millis(10)) {
            Ok(delivery) => {
                let mut ended = false;
                let mut ready = false;
                let mut offline = false;
                match delivery.packet {
                    Ok(packet) => {
                        ready = matches!(packet, Packet::Ready);
                        offline = matches!(packet, Packet::Offline { .. });
                        let changed = ready || matches!(packet, Packet::Event { .. });
                        let (state, process) = match &packet {
                            Packet::End {
                                process: Some(process),
                                ..
                            } if process["phase"] == "failed" => ("failed", Some(process.clone())),
                            Packet::End { process, .. } => ("exited", process.clone()),
                            Packet::Offline { process, .. } => ("offline", process.clone()),
                            _ if ready => ("ready", None),
                            _ => ("update", None),
                        };
                        ended = replica.apply(packet)?;
                        if ready {
                            notice = "Connected; Ctrl-] detaches".into();
                        }
                        dirty |= changed;
                        if json_output && (changed || ended) {
                            let value = json!({ "session_id": replica.bookmark.id, "sequence": replica.cursor().map(|cursor| cursor.sequence),
                                "ended": ended, "state": state, "process": process, "terminal": replica.view()? });
                            serde_json::to_writer(io::stdout().lock(), &value)?;
                            println!();
                            io::stdout().flush()?;
                        }
                    }
                    Err(error) => {
                        replica.disconnected();
                        notice = format!("Disconnected; reconnecting (input disabled): {error}");
                        dirty = true;
                        if json_output {
                            println!("{}", json!({ "disconnected": true, "error": error }));
                            io::stdout().flush()?;
                        }
                    }
                }
                let _ = delivery.ack.send(replica.bookmark.clone());
                if ended {
                    if json_output {
                        return Ok(());
                    }
                    replica.disconnected();
                    stream_ended = true;
                    notice = if offline {
                        "Worker offline; recovered recording; Ctrl-] detaches"
                    } else {
                        "Session ended; Ctrl-] detaches"
                    }
                    .into();
                    dirty = true;
                }
                if ready && !json_output {
                    let (cols, rows) = terminal::size()?;
                    if let Some(error) = resize(root, session, replica, cols, rows)? {
                        notice = format!("Resize pending: {error:#}");
                    }
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                ensure!(stream_ended, "attachment stream ended unexpectedly");
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        if !json_output {
            if dirty && last_draw.elapsed() >= Duration::from_millis(16) {
                let (width, height) = terminal::size()?;
                presentation::draw(
                    replica.engine.as_ref(),
                    &mut io::stdout().lock(),
                    width,
                    height,
                    &notice,
                )?;
                last_draw = Instant::now();
                dirty = false;
            }
            if event::poll(Duration::ZERO)? {
                match event::read()? {
                    HostEvent::Key(key) if is_detach(key) => {
                        return Ok(());
                    }
                    HostEvent::Key(key) if replica.connected => {
                        let bytes =
                            presentation::encode_key(replica.engine.as_ref().unwrap(), key)?;
                        send_input(root, session, replica, bytes, &mut notice);
                        dirty = true;
                    }
                    HostEvent::Paste(text) if replica.connected => {
                        let bytes =
                            presentation::encode_paste(replica.engine.as_ref().unwrap(), &text)?;
                        send_input(root, session, replica, bytes, &mut notice);
                        dirty = true;
                    }
                    HostEvent::Resize(cols, rows) => {
                        if replica.connected
                            && let Some(error) = resize(root, session, replica, cols, rows)?
                        {
                            notice = format!("Resize failed: {error:#}");
                        }
                        dirty = true;
                    }
                    _ => {}
                }
            }
        }
    }
}

fn resize(
    root: &Path,
    session: &str,
    replica: &Replica,
    cols: u16,
    rows: u16,
) -> Result<Option<anyhow::Error>> {
    let size = Size::new(cols, rows.saturating_sub(1).max(1))?;
    let request = WorkerRequest::Resize { size };
    Ok(control(root, session, replica.controller_token(), request).err())
}

fn is_detach(key: KeyEvent) -> bool {
    // Crossterm maps the legacy 0x1d byte to Ctrl-5. Enhanced host
    // keyboard protocols can preserve the physical Ctrl-] combination.
    matches!(key.code, KeyCode::Char(']' | '5')) && key.modifiers.contains(KeyModifiers::CONTROL)
}

fn send_input(root: &Path, session: &str, replica: &Replica, bytes: Vec<u8>, notice: &mut String) {
    match input_request(bytes) {
        Ok(Some((request, label))) => {
            let result = control(root, session, replica.controller_token(), request);
            if let Some(message) = control_notice(&label, result) {
                *notice = message;
            }
        }
        Ok(None) => {}
        Err(error) => *notice = format!("{error:#}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{storage::JournalEvent, terminal::Event};

    #[test]
    fn detach_accepts_both_legacy_and_enhanced_control_keys() {
        assert!(is_detach(KeyEvent::new(
            KeyCode::Char('5'),
            KeyModifiers::CONTROL
        )));
        assert!(is_detach(KeyEvent::new(
            KeyCode::Char(']'),
            KeyModifiers::CONTROL
        )));
        assert!(!is_detach(KeyEvent::new(
            KeyCode::Char(']'),
            KeyModifiers::NONE
        )));
    }

    fn begin(id: &str, sequence: i64, snapshot: bool) -> Packet {
        Packet::Begin {
            version: VERSION,
            session_id: id.into(),
            codec: codec_id(),
            sequence,
            snapshot,
            token: None,
            marks: None,
        }
    }

    fn initialized() -> Result<Replica> {
        let mut replica = Replica::default();
        let mut engine = Engine::new(Size::new(20, 4)?)?;
        engine.apply(&Event::Output(b"saved".to_vec()))?;
        replica.apply(begin("original", 5, true))?;
        replica.apply(Packet::Snapshot {
            bytes: engine.attachment_snapshot()?,
        })?;
        replica.apply(Packet::Ready)?;
        Ok(replica)
    }

    #[test]
    fn incomplete_snapshots_never_advance_the_resume_cursor() -> Result<()> {
        let mut replica = initialized()?;
        let saved = replica.cursor();
        replica.disconnected();
        replica.apply(begin("original", 9, true))?;
        replica.apply(Packet::Snapshot {
            bytes: vec![1, 2, 3],
        })?;
        assert_eq!(replica.cursor(), saved);
        replica.disconnected();
        assert_eq!(replica.cursor(), saved);
        assert!(replica.view()?.text.contains("saved"));
        replica.apply(begin("original", 5, false))?;
        replica.apply(Packet::Ready)?;
        replica.apply(Packet::Event {
            event: JournalEvent {
                sequence: 6,
                event: Event::Output(b" tail".to_vec()),
            },
        })?;
        assert!(replica.view()?.text.contains("saved tail"));
        assert_eq!(replica.cursor().unwrap().sequence, 6);
        Ok(())
    }

    #[test]
    fn invalid_stream_boundaries_and_gaps_fail_without_acknowledgement() -> Result<()> {
        let mut replica = initialized()?;
        let saved = replica.cursor();
        for sequence in [5, 7] {
            assert!(
                replica
                    .apply(Packet::Event {
                        event: JournalEvent {
                            sequence,
                            event: Event::Output(b"wrong".to_vec())
                        },
                    })
                    .is_err()
            );
            assert_eq!(replica.cursor(), saved);
        }
        assert!(!replica.view()?.text.contains("wrong"));
        assert!(replica.apply(Packet::Ready).is_err());
        assert!(
            replica
                .apply(Packet::End {
                    sequence: 6,
                    process: None
                })
                .is_err()
        );
        replica.disconnected();
        assert!(replica.apply(begin("replacement", 5, true)).is_err());
        assert!(replica.apply(begin("original", 4, true)).is_err());
        assert!(replica.apply(begin("original", 6, false)).is_err());
        replica.disconnected();
        replica.apply(begin("original", 5, true))?;
        replica.apply(Packet::Snapshot { bytes: vec![0; 4] })?;
        assert!(replica.apply(Packet::Ready).is_err());
        assert_eq!(replica.cursor(), saved);
        Ok(())
    }

    use crate::terminal::surface::{Frame, Position, Selection, Surface};

    fn blank(size: Size) -> Result<Replica> {
        let mut replica = Replica::watching();
        replica.apply(begin("window", 0, true))?;
        replica.apply(Packet::Snapshot {
            bytes: Engine::new(size)?.attachment_snapshot()?,
        })?;
        replica.apply(Packet::Ready)?;
        replica
            .engine
            .as_mut()
            .unwrap()
            .set_scrollback_lines(Some(3000))?;
        Ok(replica)
    }

    fn feed(replica: &mut Replica, event: Event) -> Result<()> {
        let sequence = replica.cursor().unwrap().sequence + 1;
        replica.apply(Packet::Event {
            event: JournalEvent { sequence, event },
        })?;
        Ok(())
    }

    fn lines(bytes: usize, tag: &str) -> Vec<Event> {
        let line = format!("{tag} {}\r\n", "x".repeat(60));
        let chunk = line.repeat(60_000 / line.len()).into_bytes();
        (0..bytes / chunk.len())
            .map(|_| Event::Output(chunk.clone()))
            .collect()
    }

    fn varied(round: usize) -> Vec<Event> {
        let out = |s: String| Event::Output(s.into_bytes());
        vec![
            out(format!(
                "\x1b[1;31mred {round}\x1b[0m \x1b[38;2;1;2;3mrgb\x1b[0m \x1b[4mul\x1b[0m\r\n"
            )),
            out("w".repeat(200) + "\r\n"),
            out("\x1b[2;5r\x1b[3g\x1b[1;9H\x1bH\x1b[r".into()),
            out("\x1b[?1049h\x1b[2J\x1b[Halt screen\x1b[?1049l".into()),
            Event::Resize(Size::new(40 + (round % 3) as u16 * 7, 6).unwrap()),
            out("after resize ".repeat(12) + "\r\n"),
        ]
    }

    /// Everything a window draws or copies from a frame, minus row ids.
    fn drawn(frame: &Frame) -> String {
        format!(
            "{:?}{:?}{:?}{:?}{:?}",
            frame.cells, frame.wraps, frame.background, frame.cursor, frame.cursor_color
        )
    }

    /// The viewport at the bottom and scrolled up, as the window reads it.
    fn screens(replica: &mut Replica, surface: &mut Surface) -> Result<Vec<String>> {
        let engine = replica.engine.as_mut().unwrap();
        let mut seen = Vec::new();
        for rows in [0, -5, -500, 700] {
            engine.scroll_view(rows);
            let frame = surface.capture(engine)?;
            let last = Position {
                row: frame.cells.len() - 1,
                col: 300,
            };
            let all = Selection {
                anchor: Position { row: 0, col: 0 },
                head: last,
            };
            seen.push(drawn(&frame));
            seen.push(frame.selected_text(all));
            seen.push(format!(
                "{} {}",
                engine.can_scroll(-1),
                engine.can_scroll(1)
            ));
        }
        engine.follow_output();
        Ok(seen)
    }

    fn same(a: &mut Replica, b: &mut Replica, sa: &mut Surface, sb: &mut Surface) -> Result<()> {
        assert_eq!(a.view()?, b.view()?);
        let (ea, eb) = (a.engine.as_ref().unwrap(), b.engine.as_ref().unwrap());
        assert_eq!(ea.comparison_state()?, eb.comparison_state()?);
        assert_eq!(screens(a, sa)?, screens(b, sb)?);
        Ok(())
    }

    #[test]
    fn reclaiming_replica_equals_one_that_never_does() -> Result<()> {
        let size = Size::new(30, 6)?;
        let (mut a, mut b) = (blank(size)?, blank(size)?);
        let (mut sa, mut sb) = (Surface::new()?, Surface::new()?);
        let mut clock = Instant::now();
        let mut script = lines(5 << 20, "first");
        for round in 0..4 {
            script.extend(varied(round));
            script.extend(lines(256 << 10, "more"));
        }
        for (i, event) in script.into_iter().enumerate() {
            feed(&mut a, event.clone())?;
            feed(&mut b, event)?;
            a.reclaim_at(clock);
            if i == 90 {
                // Past 4 MiB of output, so a pass ran without any idle time.
                assert!(a.reclaim.settled.is_some() || a.reclaim.pending);
                assert!(b.reclaim.settled.is_none());
            }
            if i % 20 == 19 {
                clock += COMPRESS_IDLE;
                a.reclaim_at(clock);
                a.reclaim_at(clock + COMPRESS_IDLE);
                same(&mut a, &mut b, &mut sa, &mut sb)?;
            }
        }
        // Further output after compression, then a snapshot of the compressed replica.
        for event in varied(9).into_iter().chain(lines(512 << 10, "tail")) {
            feed(&mut a, event.clone())?;
            feed(&mut b, event)?;
        }
        same(&mut a, &mut b, &mut sa, &mut sb)?;
        let restored = Engine::restore(&a.engine.as_ref().unwrap().snapshot()?)?;
        assert_eq!(
            restored.comparison_state()?,
            b.engine.as_ref().unwrap().comparison_state()?
        );
        Ok(())
    }

    #[test]
    fn history_read_back_is_compressed_again_once_quiet() -> Result<()> {
        let mut replica = blank(Size::new(30, 6)?)?;
        let mut surface = Surface::new()?;
        for event in lines(2 << 20, "old") {
            feed(&mut replica, event)?;
        }
        let start = Instant::now();
        replica.reclaim_at(start);
        assert!(replica.reclaim.settled.is_none(), "2 MiB and not quiet");
        replica.reclaim_at(start + COMPRESS_IDLE / 2);
        assert!(replica.reclaim.settled.is_none());
        replica.reclaim_at(start + COMPRESS_IDLE);
        let settled = replica.reclaim.settled;
        assert!(settled.is_some() && !replica.reclaim.pending);
        let token =
            |replica: &Replica| replica.engine.as_ref().unwrap().compression_activity().ok();
        assert_eq!(token(&replica), settled);
        // Reading old pages while scrolling moves the token; quiet settles it again.
        screens(&mut replica, &mut surface)?;
        assert_ne!(token(&replica), settled);
        let again = start + COMPRESS_IDLE * 2;
        replica.reclaim_at(again);
        replica.reclaim_at(again + COMPRESS_IDLE);
        assert_eq!(token(&replica), replica.reclaim.settled);
        // Nothing moved, so nothing runs: the token stays the settled one.
        let settled = replica.reclaim.settled;
        replica.reclaim_at(again + COMPRESS_IDLE * 5);
        assert_eq!(replica.reclaim.settled, settled);
        Ok(())
    }
}
