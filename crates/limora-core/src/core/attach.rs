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

use super::{
    coordinator::{
        self,
        wire::{self, Cursor, Packet, Request, VERSION},
    },
    worker::protocol::{self, Request as WorkerRequest},
};
use crate::terminal::{Engine, Size, codec_id, presentation, status::Records};

#[derive(Clone, Default)]
struct Bookmark {
    cursor: Option<Cursor>,
    id: Option<String>,
    token: Option<String>,
}

#[derive(Default)]
pub struct Replica {
    pub engine: Option<Engine>,
    bookmark: Bookmark,
    snapshot: Option<(i64, Vec<u8>)>,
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
                    let mut engine = Engine::restore(&bytes)?;
                    // Only output after the snapshot rings or copies.
                    if self.watch {
                        engine.watch();
                    }
                    self.engine = Some(engine);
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
                    .apply(&event.event)?;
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
                let status = replica.status.clone();
                replica.apply(packet)?;
                match update {
                    Update::Pending if replica.status != status => Update::Changed,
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

pub fn subscribe(root: &Path, session: &str, interactive: bool, wake: Wake) -> Receiver<Delivery> {
    let (sender, receiver) = mpsc::sync_channel(0);
    let root = root.to_owned();
    let session = session.to_owned();
    std::thread::spawn(move || network(root, session, interactive, sender, wake));
    receiver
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
            match wire::read::<Packet>(&mut stream, false) {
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
                    if let Err(error) = control(
                        root,
                        session,
                        replica.controller_token(),
                        WorkerRequest::Resize {
                            size: Size::new(cols, rows.saturating_sub(1).max(1))?,
                        },
                    ) {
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
                            && let Err(error) = control(
                                root,
                                session,
                                replica.controller_token(),
                                WorkerRequest::Resize {
                                    size: Size::new(cols, rows.saturating_sub(1).max(1))?,
                                },
                            )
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
}
