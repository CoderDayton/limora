#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Result, ensure};
use limora_core::core::{
    coordinator::{self, wire::Request},
    worker::protocol::{self, Request as WorkerRequest},
};
use limora_core::terminal::Size;
use serde_json::Value;

struct Core {
    root: tempfile::TempDir,
    child: Child,
}

impl Core {
    /// A coordinator on a fresh root, with `core.json` when given.
    fn new(config: Option<&str>) -> Result<Self> {
        let root = tempfile::tempdir()?;
        std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700))?;
        if let Some(config) = config {
            std::fs::write(root.path().join("core.json"), config)?;
        }
        let child = Command::new(env!("CARGO_BIN_EXE_lc"))
            .args(["serve", "--root"])
            .arg(root.path())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        let core = Self { root, child };
        let deadline = Instant::now() + Duration::from_secs(10);
        while coordinator::request(core.root.path(), Request::List).is_err() {
            ensure!(Instant::now() < deadline, "coordinator did not start");
            std::thread::sleep(Duration::from_millis(15));
        }
        Ok(core)
    }

    fn start(&self, script: &str) -> Result<Value> {
        coordinator::request(
            self.root.path(),
            Request::Start {
                request_id: uuid::Uuid::new_v4().to_string(),
                cwd: self.root.path().to_str().unwrap().into(),
                size: Size::new(30, 6)?,
                command: vec!["/bin/sh".into(), "-c".into(), script.into()],
                typed: None,
            },
        )
    }
}

impl Drop for Core {
    fn drop(&mut self) {
        stop_workers(self.root.path());
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn stop_workers(root: &Path) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten().filter(|entry| entry.path().is_dir()) {
        let _ = protocol::request(&entry.path(), WorkerRequest::Terminate);
    }
}

#[test]
fn a_command_past_the_old_8_kib_budget_starts() -> Result<()> {
    let core = Core::new(None)?;
    let padding = "x".repeat(20 * 1024);
    let started = core.start(&format!("sleep 30 # {padding}"))?;
    assert!(started["session_id"].is_string(), "{started}");
    Ok(())
}

#[test]
fn the_recording_cap_comes_from_core_json() -> Result<()> {
    let core = Core::new(Some(r#"{ "max_recordings": 1 }"#))?;
    core.start("sleep 30")?;
    let refused = core.start("sleep 30").unwrap_err();
    assert!(
        format!("{refused:#}").contains("recording limit"),
        "{refused:#}"
    );
    Ok(())
}

#[test]
fn a_bad_core_json_stops_the_coordinator_with_its_reason() -> Result<()> {
    let root = tempfile::tempdir()?;
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700))?;
    std::fs::write(root.path().join("core.json"), r#"{ "max_requests": 0 }"#)?;
    let output = Command::new(env!("CARGO_BIN_EXE_lc"))
        .args(["serve", "--root"])
        .arg(root.path())
        .output()?;
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("core.json") && stderr.contains("max_requests"),
        "{stderr}"
    );
    Ok(())
}
