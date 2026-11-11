//! Typed replies of the coordinator's `List` and `Start` requests.
//!
//! The JSON on the wire is unchanged; these structs are its shape, shared by
//! the coordinator that writes it and the clients that read it.

use std::path::PathBuf;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// One recording in a listing. A recording whose database cannot be read has
/// `error` and nothing else but its name and directory.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Recording {
    pub name: Option<String>,
    pub directory: Option<PathBuf>,
    pub session_id: Option<String>,
    pub committed_sequence: Option<i64>,
    /// The recorded process: phase, command, cwd, pids, title and status.
    #[serde(default)]
    pub last_process: Value,
    /// Whether the session's worker answered its status probe.
    #[serde(default)]
    pub connected: bool,
    pub connection_error: Option<String>,
    pub error: Option<String>,
}

/// Where a recording stands, from its last process and its worker's answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecordingState {
    /// Running, and its worker answers.
    Live,
    /// Recorded as running, but its worker does not answer.
    Lost,
    Ended,
    /// Continued in another session.
    Replaced,
    /// Its recording cannot be read.
    Broken,
}

impl Recording {
    /// The recording's directory name, which stays unique even if two
    /// recordings share a session id.
    pub fn selector(&self) -> Option<&str> {
        self.name.as_deref()
    }

    pub fn state(&self) -> RecordingState {
        if self.error.is_some() {
            return RecordingState::Broken;
        }
        if self.last_process["phase"] == "replaced" {
            return RecordingState::Replaced;
        }
        match (self.connected, running(&self.last_process)) {
            (true, true) => RecordingState::Live,
            (false, true) => RecordingState::Lost,
            (_, false) => RecordingState::Ended,
        }
    }
}

/// Whether a recorded process was starting or running when last saved.
pub fn running(process: &Value) -> bool {
    matches!(process["phase"].as_str(), Some("starting" | "running"))
}

/// Parse a `List` reply.
pub fn entries(value: Value) -> Result<Vec<Recording>> {
    serde_json::from_value(value).context("coordinator listing has an unexpected shape")
}

/// The reply to starting a session.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Started {
    pub directory: PathBuf,
    pub session_id: Option<String>,
    /// The request id had started a session already; nothing new launched.
    #[serde(default)]
    pub reused: bool,
    /// Worker details (pids, database path, committed sequence) as reported.
    #[serde(flatten)]
    pub details: serde_json::Map<String, Value>,
}

impl Started {
    pub fn parse(value: Value) -> Result<Self> {
        serde_json::from_value(value).context("start response has no session directory")
    }

    /// The session's directory name, which stays unique even if recordings
    /// share a UUID.
    pub fn selector(&self) -> Result<String> {
        Ok(self
            .directory
            .file_name()
            .and_then(|name| name.to_str())
            .context("start response has no session directory")?
            .to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_damaged_recording_parses_with_its_error() {
        let list = entries(json!([
            { "session_id": "a", "committed_sequence": 3, "connected": true,
              "last_process": { "phase": "running" }, "name": "a", "directory": "/r/a" },
            { "error": "bad", "connected": false, "name": "b", "directory": "/r/b" },
        ]))
        .unwrap();
        assert_eq!(list[0].selector(), Some("a"));
        assert!(list[0].connected && list[0].error.is_none());
        assert_eq!(list[1].error.as_deref(), Some("bad"));
        assert!(list[1].last_process.is_null());
    }

    #[test]
    fn started_keeps_worker_details_and_names_its_directory() {
        let started = Started::parse(json!({
            "directory": "/r/abc", "session_id": "s", "worker_pid": 7, "child_pid": 8
        }))
        .unwrap();
        assert_eq!(started.selector().unwrap(), "abc");
        assert!(!started.reused);
        assert_eq!(started.details["worker_pid"], 7);
        let back = serde_json::to_value(&started).unwrap();
        assert_eq!(back["child_pid"], 8);
        assert!(Started::parse(json!({ "session_id": "s" })).is_err());
    }
}
