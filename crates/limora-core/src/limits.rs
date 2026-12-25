//! Resource limits of the coordinator, workers and wire protocol.
//!
//! Defaults suit a desktop with dozens of sessions. Override any of them in
//! `ROOT/core.json`; omitted fields keep their default:
//!
//! ```json
//! { "max_recordings": 4096, "response_frame": 33554432 }
//! ```
//!
//! The coordinator reads the file at start and passes its limits to the
//! workers it launches; a client reads the same file, so both ends agree.
//! Limits that change what a recording means (terminal size, image storage,
//! output event size) are fixed in the engine and are not listed here.

use std::path::Path;
use std::sync::OnceLock;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

/// Environment variable carrying the coordinator's limits to its workers.
pub const ENV: &str = "LIMORA_LIMITS";
/// File in the root that overrides the defaults.
pub const FILE: &str = "core.json";

/// Envelope and field bytes around the input in a request frame.
const INPUT_OVERHEAD: usize = 1024;
/// Largest value a frame length can take; the length prefix is 32 bits.
const FRAME_CEILING: usize = 1 << 30;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Limits {
    /// Short coordinator requests handled at once.
    pub max_requests: usize,
    /// Attached panes streaming at once.
    pub max_attached: usize,
    /// Recordings under one root.
    pub max_recordings: usize,
    /// Journal events a recording's viewers may fall behind by before they
    /// resume from the journal instead of the shared queue. Each event is at
    /// most 64 KiB and is shared by every viewer, so the queue holds at most
    /// this many times 64 KiB per watched recording.
    pub viewer_queue_events: usize,
    /// Event payload one recording's shared queue may retain, in bytes. Past
    /// it, events are announced without payload and viewers read the journal.
    pub viewer_queue_bytes: usize,
    /// Payload the queues of all recordings, plus cached snapshots, may retain
    /// together, in bytes. Zero means one eighth of system memory, at least
    /// 256 MiB.
    pub memory_budget: usize,
    /// Terminal state rebuilds (ANSI/VT replay) the coordinator runs at once.
    /// Zero means half the CPUs, at least two.
    pub parser_threads: usize,
    /// Largest client request frame, in bytes.
    pub request_frame: usize,
    /// Largest coordinator response or update frame, in bytes.
    pub response_frame: usize,
    /// Largest terminal snapshot sent to an attaching pane, in bytes.
    pub max_snapshot: usize,
    /// Largest worker control frame, in bytes.
    pub worker_frame: usize,
    /// Largest input or paste one request may carry, in bytes. The worker
    /// queues what the PTY does not accept at once.
    pub max_input: usize,
    /// Serialized command and directory a worker may be started with.
    pub worker_config: usize,
    /// Terminal replies a worker queues for the program, in bytes.
    pub max_replies: usize,
    /// How long a quiet recording's tailer waits for a worker's commit hint
    /// before it reads the journal anyway, in milliseconds. Hints are
    /// optional; this bounds the delay when one is lost or never sent.
    pub tail_fallback_ms: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_requests: 256,
            max_attached: 2048,
            max_recordings: 4096,
            viewer_queue_events: 1024,
            viewer_queue_bytes: 16 << 20,
            memory_budget: 0,
            parser_threads: 0,
            request_frame: 16 << 20,
            response_frame: 16 << 20,
            max_snapshot: 256 << 20,
            worker_frame: 16 << 20,
            max_input: 1 << 20,
            worker_config: 64 << 10,
            max_replies: 1 << 20,
            tail_fallback_ms: 250,
        }
    }
}

impl Limits {
    /// Reject values that would make the protocol unusable or overflow it.
    pub fn validate(&self) -> Result<()> {
        ensure!(self.max_requests >= 1, "max_requests must be at least 1");
        ensure!(self.max_attached >= 1, "max_attached must be at least 1");
        ensure!(
            self.max_recordings >= 1,
            "max_recordings must be at least 1"
        );
        ensure!(
            (16..=1 << 20).contains(&self.viewer_queue_events),
            "viewer_queue_events must be 16..=1048576"
        );
        ensure!(
            self.viewer_queue_bytes >= 1 << 20,
            "viewer_queue_bytes must be at least 1 MiB"
        );
        ensure!(
            self.memory_budget == 0 || self.memory_budget >= 64 << 20,
            "memory_budget must be 0 (automatic) or at least 64 MiB"
        );
        ensure!(
            (4096..=FRAME_CEILING).contains(&self.request_frame),
            "request_frame must be 4096..={FRAME_CEILING} bytes"
        );
        ensure!(
            (64 << 10..=FRAME_CEILING).contains(&self.response_frame),
            "response_frame must be 65536..={FRAME_CEILING} bytes"
        );
        ensure!(
            self.max_snapshot >= 1 << 20,
            "max_snapshot must be at least 1 MiB"
        );
        ensure!(
            (4096..=FRAME_CEILING).contains(&self.worker_frame),
            "worker_frame must be 4096..={FRAME_CEILING} bytes"
        );
        ensure!(
            self.worker_config >= 1024 && self.worker_config <= self.worker_frame,
            "worker_config must be 1024 bytes up to worker_frame"
        );
        ensure!(
            (4096..=16 << 20).contains(&self.max_input),
            "max_input must be 4096..=16777216 bytes"
        );
        // JSON writes each input byte as up to four characters (`255,`).
        let frame = self.max_input * 4 + INPUT_OVERHEAD;
        ensure!(
            frame <= self.request_frame && frame <= self.worker_frame,
            "max_input of {} bytes needs request_frame and worker_frame of at least {frame} bytes (JSON spends up to 4 bytes per input byte); raise both or lower max_input",
            self.max_input
        );
        ensure!(
            self.max_replies >= 4096,
            "max_replies must be at least 4096 bytes"
        );
        ensure!(
            (25..=60_000).contains(&self.tail_fallback_ms),
            "tail_fallback_ms must be 25..=60000"
        );
        Ok(())
    }

    /// The limits in `ROOT/core.json`, or the defaults when it is absent.
    pub fn load(root: &Path) -> Result<Self> {
        let path = root.join(FILE);
        let limits = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .with_context(|| format!("read {}", path.display()))?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(error) => return Err(error).with_context(|| format!("read {}", path.display())),
        };
        limits
            .validate()
            .with_context(|| path.display().to_string())?;
        Ok(limits)
    }

    /// Save them in `ROOT/core.json`, which holds only what differs from the
    /// defaults. They count once the core and its clients start again.
    pub fn save(&self, root: &Path) -> Result<()> {
        self.validate()?;
        let defaults = serde_json::to_value(Self::default())?;
        let mut changed = serde_json::to_value(self)?;
        if let Some(fields) = changed.as_object_mut() {
            fields.retain(|name, value| *value != defaults[name.as_str()]);
        }
        crate::storage::save_json(root, FILE, &changed)
    }
}

static LIMITS: OnceLock<Limits> = OnceLock::new();

/// The limits in force for this process: those set by [`init`], else those a
/// coordinator passed in [`ENV`], else the defaults.
pub fn limits() -> &'static Limits {
    LIMITS.get_or_init(|| {
        std::env::var(ENV)
            .ok()
            .and_then(|json| serde_json::from_str::<Limits>(&json).ok())
            .filter(|limits| limits.validate().is_ok())
            .unwrap_or_default()
    })
}

/// Set this process's limits from `ROOT/core.json`. Call once, before any
/// session work; a later call with different limits is an error.
pub fn init(root: &Path) -> Result<&'static Limits> {
    let loaded = Limits::load(root)?;
    let current = LIMITS.get_or_init(|| loaded.clone());
    ensure!(
        *current == loaded,
        "limits were already set differently in this process"
    );
    Ok(current)
}

impl Limits {
    /// The payload budget in bytes: the configured value, else an eighth of
    /// system memory (at least 256 MiB).
    pub fn memory_budget_bytes(&self) -> usize {
        if self.memory_budget > 0 {
            return self.memory_budget;
        }
        let total_kib = std::fs::read_to_string("/proc/meminfo")
            .ok()
            .and_then(|text| {
                text.lines()
                    .find_map(|line| line.strip_prefix("MemTotal:"))
                    .and_then(|rest| rest.split_whitespace().next())
                    .and_then(|kib| kib.parse::<usize>().ok())
            })
            .unwrap_or(0);
        (total_kib * 1024 / 8).max(256 << 20)
    }

    /// Concurrent terminal rebuilds: the configured count, else half the
    /// CPUs, never fewer than two.
    pub fn parser_slots(&self) -> usize {
        if self.parser_threads > 0 {
            return self.parser_threads;
        }
        std::thread::available_parallelism()
            .map_or(2, |cpus| cpus.get() / 2)
            .max(2)
    }
}

/// Extra time a request body of `length` bytes gets on top of the 250 ms a
/// request has for its header and first bytes: 125 ms per MiB claimed (a peer
/// must sustain 8 MiB/s), so 250 ms to 2.25 s up to 16 MiB.
pub(crate) fn body_time(length: usize) -> Duration {
    Duration::from_micros((length as u64).saturating_mul(125_000) >> 20)
}

/// Bytes a frame buffer grows by while a body arrives, so a length the peer
/// only claims allocates nothing.
pub(crate) const READ_STEP: usize = 64 << 10;

pub(crate) fn read_growing(
    length: usize,
    mut fill: impl FnMut(&mut [u8]) -> Result<()>,
) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    while bytes.len() < length {
        let at = bytes.len();
        bytes.resize(at + (length - at).min(READ_STEP), 0);
        fill(&mut bytes[at..])?;
    }
    Ok(bytes)
}

/// The limits as JSON for a worker's environment.
pub(crate) fn to_env() -> String {
    serde_json::to_string(limits()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_valid_and_partial_files_keep_the_rest() {
        assert!(Limits::default().validate().is_ok());
        let partial: Limits = serde_json::from_str(r#"{ "max_recordings": 4096 }"#).unwrap();
        assert_eq!(partial.max_recordings, 4096);
        assert_eq!(partial.max_requests, Limits::default().max_requests);
    }

    #[test]
    fn unknown_fields_and_bad_values_are_refused() {
        assert!(serde_json::from_str::<Limits>(r#"{ "max_recordngs": 1 }"#).is_err());
        let small = Limits {
            request_frame: 10,
            ..Limits::default()
        };
        assert!(small.validate().is_err());
        let wide = Limits {
            worker_config: 32 << 20,
            ..Limits::default()
        };
        assert!(wide.validate().is_err());
        let big_paste = Limits {
            max_input: 8 << 20,
            ..Limits::default()
        };
        let error = format!("{:#}", big_paste.validate().unwrap_err());
        assert!(
            error.contains("max_input") && error.contains("request_frame"),
            "{error}"
        );
        assert!(
            Limits {
                viewer_queue_bytes: 1 << 19,
                ..Limits::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            Limits {
                memory_budget: 1 << 20,
                ..Limits::default()
            }
            .validate()
            .is_err()
        );
        assert!(Limits::default().memory_budget_bytes() >= 256 << 20);
    }

    #[test]
    fn a_root_without_a_file_uses_the_defaults_and_a_bad_file_names_itself() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(Limits::load(dir.path()).unwrap(), Limits::default());
        std::fs::write(dir.path().join(FILE), r#"{ "max_requests": 0 }"#).unwrap();
        let error = format!("{:#}", Limits::load(dir.path()).unwrap_err());
        assert!(
            error.contains("core.json") && error.contains("max_requests"),
            "{error}"
        );
        std::fs::write(dir.path().join(FILE), r#"{ "max_requests": 8 }"#).unwrap();
        assert_eq!(Limits::load(dir.path()).unwrap().max_requests, 8);
    }

    #[test]
    fn only_changed_limits_are_saved_and_bad_ones_never() {
        let dir = tempfile::tempdir().unwrap();
        let limits = Limits {
            max_requests: 8,
            ..Limits::default()
        };
        limits.save(dir.path()).unwrap();
        assert_eq!(Limits::load(dir.path()).unwrap(), limits);
        let text = std::fs::read_to_string(dir.path().join(FILE)).unwrap();
        assert_eq!(text, "{\n  \"max_requests\": 8\n}\n");
        let bad = Limits {
            max_requests: 0,
            ..Limits::default()
        };
        assert!(bad.save(dir.path()).is_err());
        assert_eq!(Limits::load(dir.path()).unwrap(), limits);
    }
}
