//! Durable terminal sessions, shared by offline tools and live workers.

use std::path::Path;

use anyhow::{Result, ensure};
use serde::Serialize;

use crate::storage::{Compaction, Earlier, FRAME_BYTES, Store};
use crate::terminal::{Engine, Event, Ground, Live, Size, TerminalView};

pub(crate) const DATABASE: &str = "session.db";
/// Output between saves of the state while a session runs; opening it
/// replays at most this much.
const SAVE_BYTES: usize = 16 * 1024 * 1024;

#[cfg(unix)]
pub(crate) fn default_shell() -> String {
    std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into())
}

/// An in-process session owner. Never publishes uncommitted terminal mutations.
pub struct Session {
    store: Store,
    engine: Engine,
    sequence: i64,
    healthy: bool,
    last_process: Option<serde_json::Value>,
    /// Output since the last keyframe and the last save.
    unframed: usize,
    unsaved: usize,
}

impl Session {
    pub fn create(path: &Path, size: Size) -> Result<Self> {
        Self::recover(Store::create(path, size)?)
    }

    /// A new recording that continues `from`'s history at `size`. It begins
    /// with the rows `from` holds in memory and points to it for the rest.
    pub fn create_from(path: &Path, from: &Path, size: Size) -> Result<Self> {
        let mut previous = Self::open_read_only(from)?;
        previous.engine.mark_now(previous.sequence)?;
        if !previous.engine.holds_all() {
            Earlier::save(
                path,
                from,
                &previous.store.id,
                previous.sequence,
                &previous.engine,
            )?;
        }
        let mut session = Self::recover(Store::create_from(path, &previous.engine)?)?;
        if session.engine.size()? != size {
            session.append(Event::Resize(size))?;
        }
        Ok(session)
    }

    pub fn open(path: &Path) -> Result<Self> {
        Self::recover(Store::open(path, true)?)
    }

    pub fn open_read_only(path: &Path) -> Result<Self> {
        Self::recover(Store::open(path, false)?)
    }

    /// [`Session::open_read_only`] with every row since the first in memory.
    pub fn open_whole(path: &Path) -> Result<Self> {
        let mut session = Self::open_read_only(path)?;
        if !session.engine.holds_all() {
            session.engine = session.store.whole()?;
        }
        Ok(session)
    }

    fn recover(mut store: Store) -> Result<Self> {
        let recovered = store.recover()?;
        Ok(Self {
            store,
            engine: recovered.engine,
            sequence: recovered.sequence,
            healthy: true,
            last_process: recovered.runtime,
            unframed: 0,
            unsaved: 0,
        })
    }

    pub fn sequence(&self) -> i64 {
        self.sequence
    }

    pub fn id(&self) -> &str {
        &self.store.id
    }

    #[cfg(unix)]
    pub(crate) fn deleted(&self) -> bool {
        self.store.deleted()
    }

    pub fn append(&mut self, event: Event) -> Result<i64> {
        self.append_inner(event, false)
            .map(|(sequence, _)| sequence)
    }

    pub(crate) fn append_live(&mut self, event: Event) -> Result<(i64, Live)> {
        self.append_inner(event, true)
    }

    fn append_inner(&mut self, event: Event, live: bool) -> Result<(i64, Live)> {
        ensure!(self.healthy, "session requires recovery before use");
        let sequence = self.store.append(self.sequence, &event)?;
        let output = event.output();
        // A durable event may exist even if application fails. Block further
        // publication until the owner is reopened and recovery succeeds.
        self.healthy = false;
        let effects = if live {
            self.engine.apply_live(&event)?
        } else {
            self.engine.apply(&event)?;
            Live::default()
        };
        self.engine.applied(sequence, output)?;
        self.sequence = sequence;
        self.healthy = true;
        self.keep(output);
        Ok((sequence, effects))
    }

    /// Keep what opening the session and reading its older rows start from.
    /// The recording has everything without it, so a failure only costs time.
    fn keep(&mut self, output: usize) {
        self.unframed += output;
        self.unsaved += output;
        if self.unframed >= FRAME_BYTES {
            match self.store.keyframe(self.sequence, &self.engine) {
                Ok(true) => self.unframed = 0,
                // Tried again after the next event.
                Ok(false) => {}
                Err(error) => {
                    eprintln!("keyframe not saved: {error:#}");
                    self.unframed = 0;
                }
            }
        }
        if self.unsaved >= SAVE_BYTES && self.engine.markable().unwrap_or(true) {
            self.unsaved = 0;
            if let Err(error) = self.save() {
                eprintln!("state not saved: {error:#}");
            }
        }
    }

    /// [`Session::checkpoint`], keeping only the newest saves.
    pub(crate) fn save(&mut self) -> Result<()> {
        self.checkpoint()?;
        self.store.prune()
    }

    pub fn checkpoint(&mut self) -> Result<()> {
        ensure!(self.healthy, "session requires recovery before use");
        let bytes = self.engine.snapshot()?;
        let restored = Engine::restore(&bytes)?;
        ensure!(
            self.engine.matches(&restored)?,
            "snapshot validation differs from current terminal state"
        );
        // First, so a saved state always has its marks.
        self.store.save_marks(self.sequence, &self.engine);
        self.store.checkpoint(self.sequence, &bytes)
    }

    /// Release memory held by cold scrollback; the terminal state is unchanged.
    pub(crate) fn compress(&mut self) -> Result<()> {
        self.engine.compress(true).map(drop)
    }

    pub fn verify(&mut self) -> Result<()> {
        self.store.verify()
    }

    /// Checkpoint current state, then atomically archive older journal events.
    pub fn compact(&mut self) -> Result<Compaction> {
        self.checkpoint()?;
        self.store.compact(self.sequence)
    }

    pub fn view(&self) -> Result<SessionView> {
        ensure!(self.healthy, "session requires recovery before use");
        Ok(SessionView {
            session_id: self.store.id.clone(),
            committed_sequence: self.sequence,
            terminal: self.engine.view()?,
            last_process: self.last_process.clone(),
        })
    }

    pub(crate) fn size(&self) -> Result<Size> {
        self.engine.size()
    }

    pub(crate) fn cursor(&self) -> Result<(u16, u16)> {
        self.engine.cursor()
    }

    /// A window's cell size in pixels, for Kitty images and size reports.
    /// Not journaled: it belongs to whoever is watching, not the history.
    pub(crate) fn set_cell_pixels(&mut self, width: u32, height: u32) -> Result<()> {
        self.engine.set_cell_pixels(width, height)
    }

    /// The window's colours, for programs that ask; not journaled either.
    pub(crate) fn set_ground(&mut self, ground: Ground) -> Result<Vec<u8>> {
        self.engine.set_ground(ground)
    }

    pub(crate) fn set_runtime(&mut self, runtime: &impl Serialize) -> Result<()> {
        let runtime = serde_json::to_value(runtime)?;
        self.store.set_runtime(&runtime)?;
        self.last_process = Some(runtime);
        Ok(())
    }

    pub(crate) fn input_receipt(&self, id: &str) -> Result<Option<serde_json::Value>> {
        self.store.input_receipt(id)
    }

    pub(crate) fn set_input_receipt(&mut self, id: &str, receipt: &impl Serialize) -> Result<()> {
        self.store.set_input_receipt(id, receipt)
    }
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct SessionView {
    pub session_id: String,
    pub committed_sequence: i64,
    pub terminal: TerminalView,
    /// Last durably recorded lifecycle, not proof of current process liveness.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_process: Option<serde_json::Value>,
}
