//! Durable terminal sessions, shared by offline tools and live workers.

use std::path::Path;

use anyhow::{Result, ensure};
use serde::Serialize;

use crate::storage::{Compaction, Store};
use crate::terminal::{Engine, Event, Ground, Live, Size, TerminalView};

pub(crate) const DATABASE: &str = "session.db";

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
}

impl Session {
    pub fn create(path: &Path, size: Size) -> Result<Self> {
        Self::recover(Store::create(path, size)?)
    }

    /// A new recording that continues `from`'s history at `size`.
    pub fn create_from(path: &Path, from: &Path, size: Size) -> Result<Self> {
        let previous = Self::open_read_only(from)?;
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

    fn recover(mut store: Store) -> Result<Self> {
        let recovered = store.recover()?;
        Ok(Self {
            store,
            engine: recovered.engine,
            sequence: recovered.sequence,
            healthy: true,
            last_process: recovered.runtime,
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
        // A durable event may exist even if application fails. Block further
        // publication until the owner is reopened and recovery succeeds.
        self.healthy = false;
        let effects = if live {
            self.engine.apply_live(&event)?
        } else {
            self.engine.apply(&event)?;
            Live::default()
        };
        self.sequence = sequence;
        self.healthy = true;
        Ok((sequence, effects))
    }

    pub fn checkpoint(&mut self) -> Result<()> {
        ensure!(self.healthy, "session requires recovery before use");
        let bytes = self.engine.snapshot()?;
        let restored = Engine::restore(&bytes)?;
        ensure!(
            self.engine.view()? == restored.view()?
                && self.engine.comparison_state()? == restored.comparison_state()?,
            "snapshot validation differs from current terminal state"
        );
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
