#![cfg(unix)]

mod common;

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use limora_core::{
    attach::Replica,
    coordinator::{
        self,
        wire::{self, Cursor, Packet, Request},
    },
    session::Session,
    terminal::{Event, Size},
    worker::protocol::{self, Request as WorkerRequest},
};
use serde_json::{Value, json};

struct Harness {
    root: tempfile::TempDir,
    core: Child,
}

impl Harness {
    fn new() -> Result<Self> {
        Self::with_config(None)
    }
    /// A coordinator whose root holds `core.json` with `config`.
    fn with_config(config: Option<&str>) -> Result<Self> {
        let root = tempfile::tempdir()?;
        std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700))?;
        if let Some(config) = config {
            std::fs::write(root.path().join("core.json"), config)?;
        }
        let core = spawn_core(root.path())?;
        let harness = Self { root, core };
        wait(|| Ok(coordinator::request(harness.root.path(), Request::List).is_ok()))?;
        Ok(harness)
    }
    fn start(&self, id: &str, script: &str) -> Result<Value> {
        coordinator::request(
            self.root.path(),
            Request::Start {
                request_id: id.into(),
                cwd: self.root.path().to_str().unwrap().into(),
                size: Size::new(30, 6)?,
                command: vec!["/bin/sh".into(), "-c".into(), script.into()],
                typed: None,
            },
        )
    }
    fn restart(&mut self) -> Result<()> {
        self.core.kill()?;
        self.core.wait()?;
        self.core = spawn_core(self.root.path())?;
        wait(|| Ok(coordinator::request(self.root.path(), Request::List).is_ok()))
    }
    fn attach(
        &self,
        session: &str,
        cursor: Option<Cursor>,
        control: bool,
        previous_token: Option<String>,
    ) -> Result<UnixStream> {
        coordinator::connect(
            self.root.path(),
            Request::Attach {
                session: session.into(),
                cursor,
                control,
                previous_token,
            },
        )
    }
    fn control(&self, id: &str, token: Option<&str>, request: WorkerRequest) -> Result<Value> {
        coordinator::request(
            self.root.path(),
            Request::Control {
                session: id.into(),
                token: token.map(str::to_owned),
                request,
            },
        )
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        terminate_workers(self.root.path());
        let _ = self.core.kill();
        let _ = self.core.wait();
    }
}

/// End every session's worker in `root`. Workers outlive their core by
/// design, so a test that only stops the core leaves them running.
fn terminate_workers(root: &Path) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        // A killed worker leaves its socket behind and never answers.
        if path.join("worker.sock").exists()
            && protocol::request(&path, WorkerRequest::Terminate).is_ok()
        {
            let _ = wait(|| Ok(!path.join("worker.sock").exists()));
        }
    }
}

fn spawn_core(root: &Path) -> Result<Child> {
    Ok(Command::new(env!("CARGO_BIN_EXE_lc"))
        .args(["serve", "--root"])
        .arg(root)
        .stdout(Stdio::null())
        .stderr(Stdio::inherit())
        .spawn()?)
}

fn wait(mut condition: impl FnMut() -> Result<bool>) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !condition()? {
        ensure!(Instant::now() < deadline, "coordinator test timed out");
        std::thread::sleep(Duration::from_millis(15));
    }
    Ok(())
}

fn until(
    stream: &mut UnixStream,
    replica: &mut Replica,
    mut condition: impl FnMut(&Replica) -> bool,
) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !condition(replica) {
        ensure!(Instant::now() < deadline, "attachment test timed out");
        replica.apply(wire::read(stream, false)?)?;
    }
    Ok(())
}

fn ready(stream: &mut UnixStream, replica: &mut Replica) -> Result<Option<String>> {
    let mut token = None;
    loop {
        let packet = wire::read(stream, false)?;
        if let Packet::Begin { token: value, .. } = &packet {
            token = value.clone();
        }
        let ready = matches!(packet, Packet::Ready);
        replica.apply(packet)?;
        if ready {
            return Ok(token);
        }
    }
}

fn send(harness: &Harness, id: &str, token: &str, bytes: &[u8]) -> Result<()> {
    let receipt = harness.control(
        id,
        Some(token),
        WorkerRequest::Input {
            id: uuid::Uuid::new_v4().to_string(),
            bytes: bytes.into(),
        },
    )?;
    ensure!(
        receipt["delivery"] == "written",
        "input was not fully written"
    );
    Ok(())
}

#[test]
fn discovery_and_retry_do_not_duplicate_workers_across_core_restarts() -> Result<()> {
    let mut harness = Harness::new()?;
    let request_id = uuid::Uuid::new_v4().to_string();
    let script = "stty -echo; printf 'ready\\n'; IFS= read -r stop";
    let first = harness.start(&request_id, script)?;
    let repeated = harness.start(&request_id, script)?;
    assert_eq!(first["session_id"], repeated["session_id"]);
    assert_eq!(repeated["reused"], true);
    let concurrent_id = uuid::Uuid::new_v4().to_string();
    let (left, right) = std::thread::scope(|scope| {
        let left = scope.spawn(|| harness.start(&concurrent_id, script));
        let right = scope.spawn(|| harness.start(&concurrent_id, script));
        (left.join().unwrap(), right.join().unwrap())
    });
    assert_eq!(left?["session_id"], right?["session_id"]);
    let directory = PathBuf::from(first["directory"].as_str().unwrap());
    let original = protocol::request(&directory, WorkerRequest::Status)?;
    harness.restart()?;
    let discovered = coordinator::request(harness.root.path(), Request::List)?;
    assert_eq!(discovered.as_array().unwrap().len(), 2);
    assert!(
        discovered
            .as_array()
            .unwrap()
            .iter()
            .any(|session| session["session_id"] == first["session_id"])
    );
    assert_eq!(
        protocol::request(&directory, WorkerRequest::Status)?["process"]["child_pid"],
        original["process"]["child_pid"]
    );
    let second_core = Command::new(env!("CARGO_BIN_EXE_lc"))
        .args(["serve", "--root"])
        .arg(harness.root.path())
        .output()?;
    assert!(!second_core.status.success());
    assert!(coordinator::request(harness.root.path(), Request::List).is_ok());
    Ok(())
}

#[test]
fn many_attached_panes_leave_room_for_requests() -> Result<()> {
    let harness = Harness::new()?;
    let id = harness.start(
        &uuid::Uuid::new_v4().to_string(),
        "stty -echo; IFS= read -r stop",
    )?["session_id"]
        .as_str()
        .context("session id")?
        .to_owned();
    // More attachments than the core serves short requests at once.
    let mut panes = Vec::new();
    for _ in 0..24 {
        let mut stream = harness.attach(&id, None, false, None)?;
        ready(&mut stream, &mut Replica::default())?;
        panes.push(stream);
    }
    assert!(coordinator::request(harness.root.path(), Request::List).is_ok());
    let mut late = harness.attach(&id, None, false, None)?;
    ready(&mut late, &mut Replica::default())?;
    Ok(())
}

/// A session that stores exactly `count` raw input bytes in `out`.
fn store_script(out: &Path, count: usize) -> String {
    format!(
        "stty raw -echo; printf 'ready\\n'; head -c {count} > {}; printf 'stored\\n'; sleep 30",
        out.display()
    )
}

fn controller(harness: &Harness, id: &str) -> Result<(UnixStream, String)> {
    let mut stream = harness.attach(id, None, true, None)?;
    let token = ready(&mut stream, &mut Replica::default())?.context("token")?;
    Ok((stream, token))
}

#[test]
fn a_large_paste_through_the_coordinator_arrives_byte_exact() -> Result<()> {
    let harness = Harness::new()?;
    let out = tempfile::tempdir()?;
    let file = out.path().join("pasted.bin");
    const SIZE: usize = 200 * 1024;
    let id = harness.start(
        &uuid::Uuid::new_v4().to_string(),
        &store_script(&file, SIZE),
    )?["session_id"]
        .as_str()
        .context("session id")?
        .to_owned();
    let (_stream, token) = controller(&harness, &id)?;
    let bytes: Vec<u8> = (0..SIZE).map(|i| (i * 31 % 251) as u8).collect();
    send(&harness, &id, &token, &bytes)?;
    wait(|| Ok(std::fs::read(&file).is_ok_and(|stored| stored.len() == SIZE)))?;
    assert!(std::fs::read(&file)? == bytes, "stored input differs");
    Ok(())
}

#[test]
fn a_request_of_two_megabytes_is_read_whole() -> Result<()> {
    let harness = Harness::new()?;
    let out = tempfile::tempdir()?;
    let file = out.path().join("big.bin");
    // 0xFF is `255,` in JSON: 600 KiB makes a frame of about 2.4 MB.
    const SIZE: usize = 600 * 1024;
    let id = harness.start(
        &uuid::Uuid::new_v4().to_string(),
        &store_script(&file, SIZE),
    )?["session_id"]
        .as_str()
        .context("session id")?
        .to_owned();
    let (_stream, token) = controller(&harness, &id)?;
    send(&harness, &id, &token, &vec![0xFF; SIZE])?;
    wait(|| Ok(std::fs::read(&file).is_ok_and(|stored| stored.len() == SIZE)))?;
    Ok(())
}

#[test]
fn a_claimed_16_mib_request_that_never_arrives_is_dropped_at_the_deadline() -> Result<()> {
    let harness = Harness::new()?;
    let mut stalled = UnixStream::connect(harness.root.path().join("core.sock"))?;
    stalled.write_all(&(16_u32 << 20).to_be_bytes())?;
    stalled.set_read_timeout(Some(Duration::from_secs(10)))?;
    let started = Instant::now();
    // The coordinator keeps answering while the claim stalls.
    coordinator::request(harness.root.path(), Request::List)?;
    ensure!(
        started.elapsed() < Duration::from_secs(1),
        "stalled behind a claim"
    );
    match wire::read::<Packet>(&mut stalled, false)? {
        Packet::Error { message } => ensure!(message.contains("deadline"), "{message}"),
        other => anyhow::bail!("unexpected {other:?}"),
    }
    // 250 ms plus 125 ms per MiB claimed.
    let elapsed = started.elapsed();
    ensure!(
        elapsed >= Duration::from_secs(2) && elapsed < Duration::from_secs(4),
        "dropped after {elapsed:?}"
    );
    coordinator::request(harness.root.path(), Request::List)?;
    Ok(())
}

#[test]
fn a_burst_under_small_queue_limits_reaches_every_viewer_complete_and_in_order() -> Result<()> {
    const LINES: usize = 400_000;
    let harness = Harness::with_config(Some(
        r#"{ "viewer_queue_bytes": 1048576, "memory_budget": 67108864 }"#,
    ))?;
    let id = harness.start(
        &uuid::Uuid::new_v4().to_string(),
        &format!(
            "stty -echo; printf 'ready\\n'; IFS= read -r go; seq 1 {LINES}; printf 'END-MARK\\n'; sleep 30"
        ),
    )?["session_id"]
        .as_str()
        .context("session id")?
        .to_owned();
    let (lead, token) = controller(&harness, &id)?;
    let mut viewers = vec![];
    for _ in 0..3 {
        let mut stream = harness.attach(&id, None, false, None)?;
        ready(&mut stream, &mut Replica::default())?;
        viewers.push(stream);
    }
    viewers.push(lead);
    let mut expected = String::new();
    for line in 1..=LINES {
        expected.push_str(&format!("{line}\r\n"));
    }
    expected.push_str("END-MARK\r\n");
    std::thread::scope(|scope| -> Result<()> {
        let handles: Vec<_> = viewers
            .into_iter()
            .map(|mut stream| {
                let expected = &expected;
                scope.spawn(move || -> Result<()> {
                    let (mut bytes, mut last) = (Vec::new(), None);
                    let deadline = Instant::now() + Duration::from_secs(60);
                    while !bytes.ends_with(b"END-MARK\r\n") {
                        ensure!(Instant::now() < deadline, "burst did not arrive");
                        if let Packet::Event { event } = wire::read::<Packet>(&mut stream, false)? {
                            if let Some(last) = last {
                                ensure!(event.sequence == last + 1, "sequence gap");
                            }
                            last = Some(event.sequence);
                            if let Event::Output(chunk) = event.event {
                                bytes.extend(chunk);
                            }
                        }
                    }
                    // A snapshot taken before the prompt commits streams it too.
                    let body = bytes.strip_prefix(b"ready\r\n").unwrap_or(&bytes);
                    common::same_output(body, expected.as_bytes())
                })
            })
            .collect();
        send(&harness, &id, &token, b"go\n")?;
        for handle in handles {
            handle.join().unwrap()?;
        }
        Ok(())
    })
}

#[test]
fn a_closed_controller_does_not_block_the_next_one() -> Result<()> {
    let harness = Harness::new()?;
    let id = harness.start(
        &uuid::Uuid::new_v4().to_string(),
        "stty -echo; IFS= read -r stop",
    )?["session_id"]
        .as_str()
        .context("session id")?
        .to_owned();
    for _ in 0..3 {
        let mut first = harness.attach(&id, None, true, None)?;
        let token = ready(&mut first, &mut Replica::default())?;
        ensure!(token.is_some(), "no token");
        // A window closes or a pane remounts: the old connection goes, and
        // the new one asks before the core has noticed.
        drop(first);
        let mut next = harness.attach(&id, None, true, None)?;
        let token = ready(&mut next, &mut Replica::default())?;
        ensure!(token.is_some(), "no token");
    }
    Ok(())
}

#[test]
fn damaged_recordings_do_not_hide_healthy_sessions() -> Result<()> {
    let harness = Harness::new()?;
    let started = harness.start(&uuid::Uuid::new_v4().to_string(), "IFS= read -r stop")?;
    let broken = harness.root.path().join("broken");
    std::fs::create_dir(&broken)?;
    std::fs::write(broken.join("session.db"), b"damaged database")?;
    let sessions = coordinator::request(harness.root.path(), Request::List)?;
    assert_eq!(sessions.as_array().unwrap().len(), 2);
    assert!(
        sessions
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["name"] == "broken" && entry["error"].is_string())
    );
    let mut stream = harness.attach(started["session_id"].as_str().unwrap(), None, false, None)?;
    ready(&mut stream, &mut Replica::default())?;
    Ok(())
}

#[test]
fn a_core_whose_socket_is_removed_stops_so_a_new_one_can_start() -> Result<()> {
    let mut harness = Harness::new()?;
    std::fs::remove_file(harness.root.path().join("core.sock"))?;
    wait(|| Ok(harness.core.try_wait()?.is_some()))?;
    harness.core = spawn_core(harness.root.path())?;
    wait(|| Ok(coordinator::request(harness.root.path(), Request::List).is_ok()))
}

#[test]
fn coordinator_rejects_shared_roots_and_preserves_existing_files() -> Result<()> {
    let root = tempfile::tempdir()?;
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o755))?;
    let rejected = Command::new(env!("CARGO_BIN_EXE_lc"))
        .args(["serve", "--root"])
        .arg(root.path())
        .output()?;
    assert!(!rejected.status.success());
    assert!(!root.path().join("core.sock").exists());
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700))?;
    let socket = root.path().join("core.sock");
    std::fs::write(&socket, b"preserve")?;
    let rejected = Command::new(env!("CARGO_BIN_EXE_lc"))
        .args(["serve", "--root"])
        .arg(root.path())
        .output()?;
    assert!(!rejected.status.success());
    assert_eq!(std::fs::read(socket)?, b"preserve");
    Ok(())
}

struct PausedWorkers(Vec<nix::unistd::Pid>);

impl PausedWorkers {
    fn pause(&mut self, pid: u32) -> Result<()> {
        let pid = nix::unistd::Pid::from_raw(pid.try_into()?);
        nix::sys::signal::kill(pid, nix::sys::signal::Signal::SIGSTOP)?;
        self.0.push(pid);
        Ok(())
    }
}

impl Drop for PausedWorkers {
    fn drop(&mut self) {
        for &pid in &self.0 {
            let _ = nix::sys::signal::kill(pid, nix::sys::signal::Signal::SIGCONT);
        }
    }
}

#[test]
fn stopped_workers_do_not_exhaust_listing_or_heartbeat_deadlines() -> Result<()> {
    let harness = Harness::new()?;
    // Resume workers before the harness tries to terminate them, including on failure.
    let mut paused = PausedWorkers(Vec::new());
    let mut sessions = Vec::new();
    for _ in 0..8 {
        let started = harness.start(&uuid::Uuid::new_v4().to_string(), "IFS= read -r stop")?;
        paused.pause(started["worker_pid"].as_u64().unwrap().try_into()?)?;
        sessions.push(started);
    }
    let start = Instant::now();
    let listed = coordinator::request(harness.root.path(), Request::List)?;
    assert!(start.elapsed() < Duration::from_secs(2));
    assert_eq!(listed.as_array().unwrap().len(), sessions.len());
    for entry in listed.as_array().unwrap() {
        assert!(entry["session_id"].is_string());
        assert!(entry["committed_sequence"].is_i64());
        assert!(
            entry["error"].is_null(),
            "a healthy database must remain inspectable"
        );
        assert_eq!(entry["connected"], false);
    }
    let id = sessions[0]["session_id"].as_str().unwrap();
    let mut stream = harness.attach(id, None, false, None)?;
    let mut replica = Replica::default();
    ready(&mut stream, &mut replica)?;
    let start = Instant::now();
    let mut heartbeats = 0;
    // Read continuously with the real three-second client deadline. Delaying
    // reads until after a stalled probe would conceal reconnection failures.
    while start.elapsed() < Duration::from_secs(4) {
        let packet = wire::read::<Packet>(&mut stream, false)?;
        assert!(matches!(packet, Packet::Heartbeat { .. }));
        assert!(!replica.apply(packet)?);
        heartbeats += 1;
    }
    assert!(heartbeats >= 5);
    Ok(())
}

#[test]
fn attachment_restores_partial_parser_state_and_resumes_through_archives() -> Result<()> {
    let mut harness = Harness::new()?;
    let started = harness.start(&uuid::Uuid::new_v4().to_string(),
        r"stty -echo; printf 'saved \360\237'; IFS= read -r one; printf '\231\202 first\n'; IFS= read -r two; printf 'second\n'; IFS= read -r stop")?;
    let id = started["session_id"].as_str().unwrap();
    let directory = PathBuf::from(started["directory"].as_str().unwrap());
    let database = directory.join("session.db");
    wait(|| {
        Ok(Session::open_read_only(&database)?
            .view()?
            .terminal
            .text
            .contains("saved"))
    })?;
    let pid = protocol::request(&directory, WorkerRequest::Status)?["process"]["child_pid"].clone();
    let mut replica = Replica::default();
    let mut stream = harness.attach(id, None, true, None)?;
    let token = ready(&mut stream, &mut replica)?.context("controller token")?;
    send(&harness, id, &token, b"one\n")?;
    until(&mut stream, &mut replica, |replica| {
        replica
            .view()
            .is_ok_and(|view| view.text.contains("saved 🙂 first"))
    })?;
    let cursor = replica.cursor().unwrap();
    drop(stream);
    replica.disconnected();
    protocol::request(
        &directory,
        WorkerRequest::Input {
            id: uuid::Uuid::new_v4().to_string(),
            bytes: b"two\n".to_vec(),
        },
    )?;
    harness.restart()?;
    assert_eq!(
        protocol::request(&directory, WorkerRequest::Status)?["process"]["child_pid"],
        pid
    );
    let mut stream = harness.attach(id, Some(cursor), true, Some(token.clone()))?;
    let replacement = ready(&mut stream, &mut replica)?.unwrap();
    assert_ne!(replacement, token);
    until(&mut stream, &mut replica, |replica| {
        replica
            .view()
            .is_ok_and(|view| view.text.contains("second"))
    })?;
    assert_eq!(replica.view()?.text.matches("first").count(), 1);
    assert!(
        harness
            .control(
                id,
                Some(&token),
                WorkerRequest::Resize {
                    size: Size::new(40, 8)?
                }
            )
            .is_err()
    );
    send(&harness, id, &replacement, b"stop\n")?;
    loop {
        if replica.apply(wire::read(&mut stream, false)?)? {
            break;
        }
    }
    assert_eq!(
        replica.view()?,
        Session::open_read_only(&database)?.view()?.terminal
    );
    drop(stream);
    replica.disconnected();
    let mut opened = None;
    wait(|| {
        opened = Session::open(&database).ok();
        Ok(opened.is_some())
    })?;
    let mut recording = opened.context("writer lock")?;
    for index in 0..40 {
        recording.append(Event::Output(format!("archived {index}\r\n").into_bytes()))?;
        if index == 30 {
            recording.checkpoint()?;
        }
    }
    assert!(recording.compact()?.archived_events > 0);
    let expected = recording.view()?.terminal;
    drop(recording);
    let mut stream = harness.attach(id, replica.cursor(), false, None)?;
    ready(&mut stream, &mut replica)?;
    loop {
        if replica.apply(wire::read(&mut stream, false)?)? {
            break;
        }
    }
    assert_eq!(replica.view()?, expected);
    Session::open_read_only(&database)?.verify()?;
    Ok(())
}

#[test]
fn a_slow_controller_does_not_block_recording_or_permit_a_second_controller() -> Result<()> {
    let harness = Harness::new()?;
    let started = harness.start(&uuid::Uuid::new_v4().to_string(),
        r"stty -echo; printf 'ready\n'; IFS= read -r go; dd if=/dev/zero bs=1024 count=256 2>/dev/null | tr '\000' x; printf '\noutput-done\n'; IFS= read -r stop")?;
    let id = started["session_id"].as_str().unwrap();
    let database = PathBuf::from(started["directory"].as_str().unwrap()).join("session.db");
    wait(|| {
        Ok(Session::open_read_only(&database)?
            .view()?
            .terminal
            .text
            .contains("ready"))
    })?;
    let mut frozen = harness.attach(id, None, true, None)?;
    let Packet::Begin {
        token: Some(token), ..
    } = wire::read(&mut frozen, false)?
    else {
        anyhow::bail!("missing stream boundary");
    };
    let mut rejected = harness.attach(id, None, true, None)?;
    assert!(matches!(
        wire::read::<Packet>(&mut rejected, false)?,
        Packet::Error { .. }
    ));
    send(&harness, id, &token, b"go\n")?;
    wait(|| {
        Ok(Session::open_read_only(&database)?
            .view()?
            .terminal
            .text
            .contains("output-done"))
    })?;
    // Recover with the same controller capability. Its old stream cannot retain
    // ownership or send input after the new stream's token is issued.
    let mut current = harness.attach(id, None, true, Some(token.clone()))?;
    let mut replica = Replica::default();
    let current_token = ready(&mut current, &mut replica)?.unwrap();
    assert!(
        harness
            .control(
                id,
                Some(&token),
                WorkerRequest::Input {
                    id: uuid::Uuid::new_v4().to_string(),
                    bytes: b"wrong\n".to_vec()
                }
            )
            .is_err()
    );
    coordinator::request(
        harness.root.path(),
        Request::Detach {
            session: id.into(),
            token: current_token.clone(),
        },
    )?;
    let mut next = harness.attach(id, None, true, None)?;
    let mut next_replica = Replica::default();
    let next_token = ready(&mut next, &mut next_replica)?.unwrap();
    assert!(
        coordinator::request(
            harness.root.path(),
            Request::Detach {
                session: id.into(),
                token: current_token,
            }
        )
        .is_err()
    );
    send(&harness, id, &next_token, b"stop\n")?;
    loop {
        if next_replica.apply(wire::read(&mut next, false)?)? {
            break;
        }
    }
    assert!(next_replica.view()?.text.contains("output-done"));
    Ok(())
}

struct JsonClient {
    child: Child,
    lines: std::sync::mpsc::Receiver<String>,
}

impl JsonClient {
    fn new(root: &Path, id: &str) -> Result<Self> {
        let mut child = Command::new(env!("CARGO_BIN_EXE_lc"))
            .args(["attach", id, "--json", "--root", root.to_str().unwrap()])
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()?;
        let output = child.stdout.take().unwrap();
        let (sender, lines) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(output).lines() {
                let Ok(line) = line else { break };
                if sender.send(line).is_err() {
                    break;
                }
            }
        });
        Ok(Self { child, lines })
    }

    fn until(&self, mut condition: impl FnMut(&Value) -> bool) -> Result<Value> {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let line = self
                .lines
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))?;
            let value = serde_json::from_str(&line)?;
            if condition(&value) {
                return Ok(value);
            }
        }
    }
}

impl Drop for JsonClient {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn directory_selected_json_client_reconnects_despite_duplicate_session_uuids() -> Result<()> {
    let mut harness = Harness::new()?;
    let started = harness.start(
        &uuid::Uuid::new_v4().to_string(),
        r"stty -echo; printf 'before\n'; IFS= read -r one; printf 'after\n'; IFS= read -r stop",
    )?;
    let id = started["session_id"].as_str().unwrap();
    let directory = PathBuf::from(started["directory"].as_str().unwrap());
    wait(|| {
        Ok(Session::open_read_only(&directory.join("session.db"))?
            .view()?
            .terminal
            .text
            .contains("before"))
    })?;
    duplicate_recording(harness.root.path(), id)?;
    let mut ambiguous = harness.attach(id, None, false, None)?;
    assert!(matches!(
        wire::read::<Packet>(&mut ambiguous, false)?,
        Packet::Error { .. }
    ));
    let selector = directory.file_name().unwrap().to_str().unwrap();
    let mut client = JsonClient::new(harness.root.path(), selector)?;
    let initial = client.until(|value| value["state"] == "ready")?;
    let initial_sequence = initial["sequence"].as_i64().unwrap();
    harness.core.kill()?;
    harness.core.wait()?;
    client.until(|value| value["disconnected"] == true)?;
    protocol::request(
        &directory,
        WorkerRequest::Input {
            id: uuid::Uuid::new_v4().to_string(),
            bytes: b"one\n".to_vec(),
        },
    )?;
    harness.core = spawn_core(harness.root.path())?;
    let resumed = client.until(|value| {
        value["terminal"]["text"]
            .as_str()
            .is_some_and(|text| text.contains("after"))
    })?;
    assert_eq!(resumed["session_id"], id);
    assert!(resumed["sequence"].as_i64().unwrap() > initial_sequence);
    assert_eq!(
        resumed["terminal"]["text"]
            .as_str()
            .unwrap()
            .matches("before")
            .count(),
        1
    );
    protocol::request(
        &directory,
        WorkerRequest::Input {
            id: uuid::Uuid::new_v4().to_string(),
            bytes: b"stop\n".to_vec(),
        },
    )?;
    let final_state = client.until(|value| value["ended"] == true)?;
    assert_eq!(final_state["state"], "exited");
    assert_eq!(final_state["process"]["phase"], "exited");
    wait(|| Ok(client.child.try_wait()?.is_some()))?;
    assert!(client.child.wait()?.success());
    Ok(())
}

#[test]
fn recordings_sharing_a_session_id_stream_their_own_content() -> Result<()> {
    let harness = Harness::new()?;
    let started = harness.start(
        &uuid::Uuid::new_v4().to_string(),
        r"stty -echo; printf 'original\n'; IFS= read -r stop",
    )?;
    let id = started["session_id"].as_str().unwrap();
    let directory = PathBuf::from(started["directory"].as_str().unwrap());
    wait(|| {
        Ok(Session::open_read_only(&directory.join("session.db"))?
            .view()?
            .terminal
            .text
            .contains("original"))
    })?;
    duplicate_recording(harness.root.path(), id)?;
    let name = directory.file_name().unwrap().to_str().unwrap();
    // The first stream stays open so its hub is still registered.
    let mut first = harness.attach(name, None, false, None)?;
    let mut replica = Replica::default();
    ready(&mut first, &mut replica)?;
    assert!(replica.view()?.text.contains("original"));
    let mut second = harness.attach("duplicate", None, false, None)?;
    let mut other = Replica::default();
    ready(&mut second, &mut other)?;
    let text = other.view()?.text;
    assert!(text.contains("different recording"), "{text}");
    assert!(!text.contains("original"), "{text}");
    Ok(())
}

fn duplicate_recording(root: &Path, id: &str) -> Result<()> {
    let duplicate = root.join("duplicate");
    std::fs::create_dir(&duplicate)?;
    let mut copy = Session::create(&duplicate.join("session.db"), Size::new(30, 6)?)?;
    copy.append(Event::Output(b"different recording".to_vec()))?;
    drop(copy);
    rusqlite::Connection::open(duplicate.join("session.db"))?
        .execute("UPDATE session SET id = ?1", [id])?;
    Ok(())
}

struct PtyClient {
    child: Box<dyn portable_pty::Child + Send + Sync>,
    input: Box<dyn Write + Send>,
    output: std::sync::mpsc::Receiver<Vec<u8>>,
}

impl PtyClient {
    fn new(root: &Path, selector: &str) -> Result<Self> {
        let pair = portable_pty::native_pty_system().openpty(portable_pty::PtySize {
            rows: 10,
            cols: 40,
            pixel_width: 0,
            pixel_height: 0,
        })?;
        let mut command = portable_pty::CommandBuilder::new(env!("CARGO_BIN_EXE_lc"));
        command.arg("attach");
        command.arg(selector);
        command.arg("--root");
        command.arg(root);
        let child = pair.slave.spawn_command(command)?;
        drop(pair.slave);
        let mut reader = pair.master.try_clone_reader()?;
        let input = pair.master.take_writer()?;
        let (sender, output) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut buffer = [0; 8192];
            while let Ok(count) = reader.read(&mut buffer) {
                if count == 0 || sender.send(buffer[..count].to_vec()).is_err() {
                    break;
                }
            }
        });
        Ok(Self {
            child,
            input,
            output,
        })
    }

    fn notice(&self, text: &[u8]) -> Result<()> {
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut bytes = Vec::new();
        loop {
            bytes.extend(
                self.output
                    .recv_timeout(deadline.saturating_duration_since(Instant::now()))?,
            );
            if bytes.windows(text.len()).any(|part| part == text) {
                return Ok(());
            }
        }
    }

    fn detach(&mut self) -> Result<()> {
        self.input.write_all(b"\x1d")?;
        self.input.flush()?;
        wait(|| Ok(self.child.try_wait()?.is_some()))?;
        ensure!(
            self.child.wait()?.success(),
            "interactive attachment failed"
        );
        Ok(())
    }
}

impl Drop for PtyClient {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn directory_selected_interactive_controls_survive_reconnect_and_detach() -> Result<()> {
    let mut harness = Harness::new()?;
    let started = harness.start(&uuid::Uuid::new_v4().to_string(),
        r#"stty -echo; printf 'ready\n'; IFS= read -r value; printf 'received:%s\n' "$value"; IFS= read -r stop"#)?;
    let id = started["session_id"].as_str().unwrap();
    let directory = PathBuf::from(started["directory"].as_str().unwrap());
    let database = directory.join("session.db");
    duplicate_recording(harness.root.path(), id)?;
    let selector = directory.file_name().unwrap().to_str().unwrap();
    let mut client = PtyClient::new(harness.root.path(), selector)?;
    client.notice(b"Connected; Ctrl-] detaches")?;
    wait(|| Ok(Session::open_read_only(&database)?.view()?.terminal.size == Size::new(40, 9)?))?;
    harness.core.kill()?;
    harness.core.wait()?;
    client.notice(b"Disconnected; reconnecting")?;
    harness.core = spawn_core(harness.root.path())?;
    client.notice(b"Connected; Ctrl-] detaches")?;
    client.input.write_all(b"hello\r")?;
    client.input.flush()?;
    wait(|| {
        Ok(Session::open_read_only(&database)?
            .view()?
            .terminal
            .text
            .contains("received:hello"))
    })?;
    client.detach()?;
    // Detach must release the directory-selected controller immediately.
    let mut next = PtyClient::new(harness.root.path(), selector)?;
    next.notice(b"Connected; Ctrl-] detaches")?;
    next.detach()?;
    let copy = Session::open_read_only(&harness.root.path().join("duplicate/session.db"))?
        .view()?
        .terminal;
    assert_eq!(copy.text, "different recording");
    assert_eq!(copy.size, Size::new(30, 6)?);
    Ok(())
}

#[test]
fn a_burst_of_output_never_holds_the_view_thread() -> Result<()> {
    use limora_core::client::Client;
    let harness = Harness::new()?;
    let started = harness.start(
        &uuid::Uuid::new_v4().to_string(),
        r#"IFS= read -r go; i=0; while [ $i -lt 20000 ]; do printf 'line %d of a long burst\n' $i; i=$((i+1)); done; printf 'burst-done\n'; IFS= read -r stop"#,
    )?;
    let mut client = Client::connect(harness.root.path(), started["session_id"].as_str().unwrap());
    wait(|| {
        client.poll();
        Ok(client.connected())
    })?;
    client.input(b"go\n".to_vec())?;
    let mut polls = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let begun = Instant::now();
        let changed = client.poll();
        polls.push(begun.elapsed());
        let done = changed
            && client.view().frame.as_ref().is_some_and(|frame| {
                frame.cells.iter().any(|line| {
                    let text: String = line.iter().map(|cell| cell.text.as_str()).collect();
                    text.contains("burst-done")
                })
            });
        if done {
            break;
        }
        ensure!(
            Instant::now() < deadline,
            "the burst never reached the view"
        );
        std::thread::sleep(Duration::from_micros(500));
    }
    polls.sort();
    let median = polls[polls.len() / 2];
    // The view only swaps a pointer; parsing and capture run on the mirror.
    assert!(
        median < Duration::from_micros(200),
        "poll took {median:?} at the median"
    );
    client.input(b"\n".to_vec())?;
    Ok(())
}

/// The numbers of the "line N" rows on screen, each checked to follow the
/// one above.
fn numbers(client: &limora_core::client::Client) -> Vec<usize> {
    let Some(frame) = &client.view().frame else {
        return Vec::new();
    };
    let lines: Vec<usize> = frame
        .cells
        .iter()
        .filter_map(|line| {
            let text: String = line.iter().map(|cell| cell.text.as_str()).collect();
            let (number, _) = text.strip_prefix("line ")?.split_once('x')?;
            number.parse().ok()
        })
        .collect();
    for pair in lines.windows(2) {
        assert_eq!(pair[1], pair[0] + 1, "{lines:?}");
    }
    lines
}

#[test]
fn a_view_scrolls_and_finds_back_to_the_first_line() -> Result<()> {
    use limora_core::client::Client;
    use limora_core::terminal::find::{Finder, History, Hit};
    const LINES: usize = 200_000;
    let harness = Harness::new()?;
    let started = harness.start(
        &uuid::Uuid::new_v4().to_string(),
        r#"IFS= read -r go; awk 'BEGIN { for (i = 0; i < 200000; i++) printf "line %dxxxxxxxxxxxxxxxx\n", i }'; printf 'all-done'; IFS= read -r stop"#,
    )?;
    let mut client = Client::connect(harness.root.path(), started["session_id"].as_str().unwrap());
    wait(|| {
        client.poll();
        Ok(client.connected())
    })?;
    client.input(b"go\n".to_vec())?;
    // Echoed input is above the numbered lines.
    let shift = 1;
    let newest = |client: &Client| numbers(client).last() == Some(&(LINES - 1));
    let deadline = Instant::now() + Duration::from_secs(60);
    while !newest(&client) {
        ensure!(Instant::now() < deadline, "the output never ended");
        client.poll();
        std::thread::sleep(Duration::from_millis(5));
    }
    let bar = client.view().scrollbar.unwrap();
    assert_eq!(bar.total as usize, LINES + shift + 1);

    // Up to the first line, by steps that cross every page.
    let mut top = numbers(&client)[0];
    while top > 0 {
        client.run(|mirror| mirror.scroll(-6_000));
        wait(|| {
            client.poll();
            // Held at the oldest row until its page is here.
            if numbers(&client).first() == Some(&top) {
                client.run(|mirror| mirror.scroll(-10));
            }
            Ok(numbers(&client).first().is_some_and(|&now| now < top))
        })?;
        top = numbers(&client)[0];
        let bar = client.view().scrollbar.unwrap();
        assert_eq!(bar.offset as usize, if top == 0 { 0 } else { top + shift });
        if top < 6 {
            client.run(|mirror| mirror.scroll(-6));
        }
    }
    assert!(!client.view().scroll.0 && client.view().scroll.1);

    // And down again to the live rows, by parts of a row at first.
    client.run(|mirror| mirror.glide(2.5));
    wait(|| {
        client.poll();
        Ok(client.view().lean == 0.5)
    })?;
    while !newest(&client) {
        let top = numbers(&client)[0];
        client.run(|mirror| mirror.scroll(6_000));
        wait(|| {
            client.poll();
            if numbers(&client).first() == Some(&top) {
                client.run(|mirror| mirror.scroll(10));
            }
            Ok(numbers(&client).first().is_some_and(|&now| now > top))
        })?;
    }
    wait(|| {
        client.poll();
        Ok(client.view().frame.as_ref().unwrap().cursor.is_some())
    })?;

    // Every 10,000th line, oldest first: 0 to 190,000.
    let finder: Finder = Box::new(|history: &History| {
        Ok(history
            .text
            .match_indices("0000x")
            .map(|(at, _)| {
                let row = history.row_of(at);
                let col = at - history.start(row);
                Hit {
                    from: (row, col),
                    to: (row, col + 5),
                }
            })
            .collect())
    });
    client.run(move |mirror| mirror.find(Some(finder), 1));
    let found = |client: &Client| client.view().find.as_deref().cloned().unwrap_or_default();
    wait(|| {
        client.poll();
        let found = found(&client);
        Ok(found.total == 19 && found.current == Some(18))
    })?;
    for index in (0..18).rev() {
        client.run(|mirror| mirror.find_step(true));
        wait(|| {
            client.poll();
            let found = found(&client);
            let here = found.spans.iter().find(|span| span.current);
            Ok(found.current == Some(index)
                && here.is_some_and(|span| {
                    numbers(&client).get(span.row) == Some(&((index + 1) * 10_000))
                }))
        })
        .with_context(|| format!("match {index}: {:?} {:?}", numbers(&client), found(&client)))?;
    }
    // Around the end to the newest, and back.
    for (older, index) in [(true, 18), (false, 0)] {
        client.run(move |mirror| mirror.find_step(older));
        wait(|| {
            client.poll();
            Ok(found(&client).current == Some(index)
                && numbers(&client).contains(&((index + 1) * 10_000)))
        })?;
    }

    // Typing shows the live screen.
    client.attempt(|mirror| mirror.send(b"\n".to_vec()))?;
    wait(|| {
        client.poll();
        Ok(numbers(&client).last() == Some(&(LINES - 1)))
    })
}

/// The client's whole terminal text and grid, read on its mirror thread.
fn screen(client: &limora_core::client::Client) -> Option<(String, Size)> {
    client.ask(|mirror| {
        let view = mirror.engine()?.view().ok()?;
        Some((view.text, view.size))
    })?
}

#[test]
fn native_client_reconnects_without_blocking_or_replaying_input() -> Result<()> {
    use limora_core::client::Client;
    let mut harness = Harness::new()?;
    let started = harness.start(&uuid::Uuid::new_v4().to_string(),
        r#"stty -echo; printf 'ready\n'; while IFS= read -r line; do [ "$line" = stop ] && break; printf 'received:%s\n' "$line"; done"#)?;
    let id = started["session_id"].as_str().unwrap();
    let directory = PathBuf::from(started["directory"].as_str().unwrap());
    let selector = directory.file_name().unwrap().to_str().unwrap();
    duplicate_recording(harness.root.path(), id)?;
    let mut client = Client::connect(harness.root.path(), selector);
    wait(|| {
        client.poll();
        Ok(client.connected())
    })?;
    client.resize(Size::new(40, 8)?)?;
    client.input("native🙂\n".as_bytes().to_vec())?;
    wait(|| {
        client.poll();
        Ok(screen(&client).is_some_and(|(text, size)| {
            text.contains("received:native🙂") && size == Size::new(40, 8).unwrap()
        }))
    })?;
    harness.core.kill()?;
    harness.core.wait()?;
    wait(|| {
        client.poll();
        Ok(!client.connected())
    })?;
    assert!(client.input(b"never-send\n".to_vec()).is_err());
    protocol::request(
        &directory,
        WorkerRequest::Input {
            id: uuid::Uuid::new_v4().to_string(),
            bytes: b"offline\n".to_vec(),
        },
    )?;
    harness.core = spawn_core(harness.root.path())?;
    wait(|| {
        client.poll();
        Ok(client.connected()
            && screen(&client).is_some_and(|(text, _)| text.contains("received:offline")))
    })?;
    let text = screen(&client).unwrap().0;
    assert_eq!(text.matches("received:native🙂").count(), 1);
    assert!(!text.contains("never-send"));
    drop(client);
    let mut reopened = Client::connect(harness.root.path(), selector);
    wait(|| {
        reopened.poll();
        Ok(reopened.connected())
    })?;
    reopened.input(b"stop\n".to_vec())?;
    wait(|| {
        reopened.poll();
        Ok(reopened.notice().starts_with("Session ended"))
    })?;
    assert!(screen(&reopened).unwrap().0.contains("received:offline"));
    Ok(())
}

#[test]
fn native_client_accepts_keystrokes_faster_than_round_trips() -> Result<()> {
    use limora_core::client::Client;
    let harness = Harness::new()?;
    let started = harness.start(
        &uuid::Uuid::new_v4().to_string(),
        r#"stty -echo; IFS= read -r line; printf 'got:%s:end\n' "$line"; IFS= read -r stop"#,
    )?;
    let mut client = Client::connect(harness.root.path(), started["session_id"].as_str().unwrap());
    wait(|| {
        client.poll();
        Ok(client.connected())
    })?;
    let typed: String = (0..200)
        .map(|index| char::from(b'a' + index % 26))
        .collect();
    for byte in typed.bytes().chain(*b"\n") {
        client.input(vec![byte])?;
    }
    let expected = format!("got:{typed}:end");
    wait(|| {
        client.poll();
        Ok(screen(&client).is_some_and(|(text, _)| text.replace('\n', "").contains(&expected)))
    })?;
    client.input(b"\n".to_vec())?;
    Ok(())
}

#[test]
fn bounded_requests_give_up_on_a_stalled_coordinator() -> Result<()> {
    let root = tempfile::tempdir()?;
    // Accepts into the backlog but never answers.
    let _listener = std::os::unix::net::UnixListener::bind(root.path().join("core.sock"))?;
    let started = Instant::now();
    let result = coordinator::request_within(
        root.path(),
        Request::Detach {
            session: "stalled".into(),
            token: "token".into(),
        },
        Duration::from_millis(200),
    );
    assert!(result.is_err());
    assert!(started.elapsed() < Duration::from_secs(2));
    Ok(())
}

#[test]
fn native_client_controls_do_not_block_the_ui_on_a_stopped_worker() -> Result<()> {
    use limora_core::client::Client;
    let harness = Harness::new()?;
    let started = harness.start(&uuid::Uuid::new_v4().to_string(), "IFS= read -r stop")?;
    let mut paused = PausedWorkers(Vec::new());
    let mut client = Client::connect(harness.root.path(), started["session_id"].as_str().unwrap());
    wait(|| {
        client.poll();
        Ok(client.connected())
    })?;
    paused.pause(started["worker_pid"].as_u64().unwrap().try_into()?)?;
    let start = Instant::now();
    client.resize(Size::new(40, 8)?)?;
    client.input(b"queued\n".to_vec())?;
    client.poll();
    assert!(
        start.elapsed() < Duration::from_millis(500),
        "UI calls waited for worker I/O"
    );
    Ok(())
}

#[test]
fn many_viewers_share_one_recording_and_a_stalled_one_costs_nothing() -> Result<()> {
    let harness = Harness::new()?;
    let id = harness.start(
        &uuid::Uuid::new_v4().to_string(),
        "IFS= read -r go; i=0; while [ $i -lt 4000 ]; do echo line-$i-0123456789abcdef0123456789abcdef; i=$((i+1)); done; echo done-marker; IFS= read -r stop",
    )?["session_id"]
        .as_str()
        .context("session id")?
        .to_owned();
    // Viewers that never read their sockets.
    let _stalled: Vec<UnixStream> = (0..16)
        .map(|_| harness.attach(&id, None, false, None))
        .collect::<Result<_>>()?;
    let mut readers = Vec::new();
    for _ in 0..48 {
        readers.push(harness.attach(&id, None, false, None)?);
    }
    let mut controller = harness.attach(&id, None, true, None)?;
    let token = ready(&mut controller, &mut Replica::default())?.context("token")?;
    send(&harness, &id, &token, b"go\n")?;
    // Requests keep answering while the burst streams to 64 viewers.
    let start = Instant::now();
    coordinator::request(harness.root.path(), Request::List)?;
    ensure!(
        start.elapsed() < Duration::from_secs(2),
        "listing stalled under load"
    );
    for mut reader in readers {
        let mut replica = Replica::default();
        until(&mut reader, &mut replica, |replica| {
            replica
                .view()
                .is_ok_and(|view| view.text.contains("done-marker"))
        })?;
    }
    Ok(())
}

/// Type `text` and time how long the viewer takes to show it.
fn echo(
    harness: &Harness,
    id: &str,
    token: &str,
    stream: &mut UnixStream,
    replica: &mut Replica,
    text: &str,
) -> Result<Duration> {
    let start = Instant::now();
    send(harness, id, token, text.as_bytes())?;
    until(stream, replica, |replica| {
        replica.view().is_ok_and(|view| view.text.contains(text))
    })?;
    Ok(start.elapsed())
}

#[test]
fn an_echo_reaches_a_viewer_on_the_workers_hint_not_the_poll() -> Result<()> {
    // With hints the timed read only happens at the 500 ms heartbeat, so an
    // echo that waited for it would take 250 ms on average.
    let harness = Harness::with_config(Some(r#"{"tail_fallback_ms": 10000}"#))?;
    let id = harness.start(&uuid::Uuid::new_v4().to_string(), "IFS= read -r stop")?["session_id"]
        .as_str()
        .context("session id")?
        .to_owned();
    let mut stream = harness.attach(&id, None, true, None)?;
    let mut replica = Replica::default();
    let token = ready(&mut stream, &mut replica)?.context("token")?;
    echo(&harness, &id, &token, &mut stream, &mut replica, "warm")?;
    for (index, pause) in [130, 210, 290, 370, 450].into_iter().enumerate() {
        std::thread::sleep(Duration::from_millis(pause));
        let text = format!("k{index}q");
        let took = echo(&harness, &id, &token, &mut stream, &mut replica, &text)?;
        ensure!(
            took < Duration::from_millis(100),
            "echo {index} took {took:?}; it waited for the fallback read"
        );
    }
    Ok(())
}

#[test]
fn a_recording_without_hints_still_streams() -> Result<()> {
    let harness = Harness::new()?;
    // A worker from before hints existed, or one that cannot reach the socket.
    std::fs::remove_file(harness.root.path().join("notify.sock"))?;
    let id = harness.start(&uuid::Uuid::new_v4().to_string(), "IFS= read -r stop")?["session_id"]
        .as_str()
        .context("session id")?
        .to_owned();
    let mut stream = harness.attach(&id, None, true, None)?;
    let mut replica = Replica::default();
    let token = ready(&mut stream, &mut replica)?.context("token")?;
    for text in ["one", "two", "three"] {
        let took = echo(&harness, &id, &token, &mut stream, &mut replica, text)?;
        ensure!(took < Duration::from_secs(1), "echo took {took:?}");
    }
    Ok(())
}

/// `lc --root ROOT ARGS`, with the data folder inside ROOT too, so a test can
/// never reach the user's own core.
fn lc(root: &Path, args: &[&str]) -> Result<std::process::Output> {
    Ok(Command::new(env!("CARGO_BIN_EXE_lc"))
        .arg("--root")
        .arg(root)
        .args(args)
        .env("XDG_DATA_HOME", root)
        .output()?)
}

fn lc_json(root: &Path, args: &[&str]) -> Result<Value> {
    let output = lc(root, args)?;
    ensure!(
        output.status.success(),
        "lc {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(serde_json::from_slice(&output.stdout)?)
}

/// A private root for tests that drive `lc`. Dropping it, after a failed
/// assertion too, ends its sessions' workers and stops its core.
struct LcRoot(tempfile::TempDir);

impl LcRoot {
    fn new() -> Result<Self> {
        Self::from(tempfile::tempdir()?)
    }
    fn from(dir: tempfile::TempDir) -> Result<Self> {
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700))?;
        Ok(Self(dir))
    }
    fn path(&self) -> &Path {
        self.0.path()
    }
}

impl Drop for LcRoot {
    fn drop(&mut self) {
        terminate_workers(self.path());
        let _ = lc(self.path(), &["stop"]);
    }
}

#[test]
#[cfg(target_os = "linux")]
fn core_lock_is_found_on_the_project_filesystem() -> Result<()> {
    // /tmp is often tmpfs and misses Btrfs subvolume device remapping.
    let root = LcRoot::from(tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR"))?)?;
    let file = std::fs::File::create(root.path().join("core.lock"))?;
    file.lock()?;
    assert_eq!(
        limora_core::cli::service::running(root.path())?,
        Some(std::process::id())
    );
    drop(file);
    assert_eq!(limora_core::cli::service::running(root.path())?, None);
    let first = lc_json(root.path(), &["restart"])?;
    let second = lc_json(root.path(), &["restart"])?;
    assert_eq!(second["restarted"], true);
    assert_ne!(first["pid"], second["pid"]);
    assert_eq!(lc_json(root.path(), &["stop"])?["stopped"], second["pid"]);
    Ok(())
}

#[test]
fn stop_and_restart_keep_sessions_running() -> Result<()> {
    let root = LcRoot::new()?;
    let root = root.path();
    assert_eq!(lc_json(root, &["status"])?["running"], false);
    assert!(!lc(root, &["stop"])?.status.success());

    let first = lc_json(root, &["restart"])?;
    assert_eq!(first["restarted"], false);
    let here = root.to_str().unwrap();
    let started = lc_json(root, &["new", here, "--", "/bin/sh", "-c", "sleep 30"])?;
    let directory = PathBuf::from(started["directory"].as_str().unwrap());
    let name = directory.file_name().unwrap().to_str().unwrap().to_owned();

    let stopped = lc_json(root, &["stop"])?;
    assert_eq!(stopped["stopped"], first["pid"]);
    assert_eq!(lc_json(root, &["status"])?["running"], false);
    // The shell outlived its core.
    assert!(protocol::request(&directory, WorkerRequest::Status).is_ok());

    let second = lc_json(root, &["restart"])?;
    assert_ne!(second["pid"], first["pid"]);
    let status = lc_json(root, &["status"])?;
    assert_eq!(status["running"], true);
    assert_eq!(status["sessions"]["live"], 1);
    // A unique start of the id names the session.
    let info = lc_json(root, &["info", &name[..8]])?;
    assert_eq!(info["connected"], true);

    lc_json(root, &["end", &name[..8]])?;
    wait(|| Ok(!directory.join("worker.sock").exists()))?;
    lc_json(root, &["stop"])?;
    Ok(())
}

/// [`lc`] with `/bin/sh` as the login shell and `bin` first on PATH.
fn lc_in(root: &Path, bin: &Path, args: &[&str]) -> Result<Value> {
    lc_shell(root, bin, Path::new("/bin/sh"), args)
}

fn lc_shell(root: &Path, bin: &Path, shell: &Path, args: &[&str]) -> Result<Value> {
    let path = format!("{}:{}", bin.display(), std::env::var("PATH")?);
    let output = Command::new(env!("CARGO_BIN_EXE_lc"))
        .arg("--root")
        .arg(root)
        .args(args)
        .env("XDG_DATA_HOME", root)
        .env("SHELL", shell)
        .env("PATH", path)
        .output()?;
    ensure!(
        output.status.success(),
        "lc {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(serde_json::from_slice(&output.stdout)?)
}

#[cfg(target_os = "linux")]
fn pids() -> Result<Vec<i32>> {
    let entries = std::fs::read_dir("/proc")?;
    Ok(entries
        .filter_map(|entry| entry.ok()?.file_name().to_str()?.parse().ok())
        .collect())
}

/// Every number macOS gives a process.
#[cfg(target_os = "macos")]
fn pids() -> Result<std::ops::Range<i32>> {
    Ok(1..100_000)
}

/// What a reboot does to a session: its worker and every process in its
/// terminal die at once, with no chance to record an exit.
fn kill_session(directory: &Path) -> Result<()> {
    let info = limora_core::worker::status(directory)?;
    let process = &info["process"];
    let worker = process["worker_pid"].as_i64().context("worker pid")? as i32;
    let leader = process["child_pid"].as_i64().context("child pid")? as i32;
    let leader = nix::unistd::Pid::from_raw(leader);
    // The worker first, so it never sees its program end.
    nix::sys::signal::kill(
        nix::unistd::Pid::from_raw(worker),
        nix::sys::signal::Signal::SIGKILL,
    )?;
    for pid in pids()? {
        let pid = nix::unistd::Pid::from_raw(pid);
        if nix::unistd::getsid(Some(pid)).is_ok_and(|session| session == leader) {
            let _ = nix::sys::signal::kill(pid, nix::sys::signal::Signal::SIGKILL);
        }
    }
    wait(|| Ok(protocol::request(directory, WorkerRequest::Status).is_err()))
}

fn screen_text(root: &Path, session: &str) -> Result<String> {
    Ok(lc_json(root, &["read", session])?["terminal"]["text"]
        .as_str()
        .unwrap_or_default()
        .to_owned())
}

#[test]
fn sessions_lost_together_are_revived_side_by_side() -> Result<()> {
    const PANES: usize = 6;
    let root = LcRoot::new()?;
    let root = root.path();
    let bin = root.join("bin");
    std::fs::create_dir(&bin)?;
    let here = root.to_str().context("utf-8 root")?;
    lc_in(root, &bin, &["restart"])?;
    // Wall-clock times: a busy machine gets a second and third go, a core
    // that revives in a line fails them all.
    let mut times = Vec::new();
    for _ in 0..3 {
        let (alone, together) = revive_times(root, &bin, here, PANES)?;
        // In a line they would take PANES times one; side by side, far less.
        if together < alone * (PANES as u32) / 2 {
            return Ok(());
        }
        times.push((alone, together));
    }
    bail!("{PANES} revives against one alone, each try: {times:?}")
}

/// The power went while a revive was making its recording: what it left does
/// not keep the session from being revived, unless a start may be at work.
#[cfg(target_os = "linux")]
#[test]
fn a_revive_the_power_cut_short_can_be_done_again() -> Result<()> {
    let root = LcRoot::new()?;
    let root = root.path();
    let here = root.to_str().context("utf-8 root")?;
    lc_json(root, &["restart"])?;
    let started = lc_json(root, &["new", here])?;
    let (directory, name) = session_name(&started)?;
    kill_session(&directory)?;

    // The revive's id is made from the old name, in the core's namespace.
    let namespace = uuid::Uuid::from_u128(0x6c1f_0e2a_9d4b_4f61_a3c8_52e7_b1d0_9a44);
    let id = uuid::Uuid::new_v5(&namespace, name.as_bytes()).to_string();
    let left = root.join(&id);
    std::fs::create_dir(&left)?;
    std::fs::write(left.join("session.db"), b"")?;
    let size = Size::new(80, 24)?;
    let error = limora_core::cli::revive_session(root, &name, size).unwrap_err();
    assert!(format!("{error:#}").contains("pending"), "{error:#}");

    std::fs::File::open(&left)?.set_modified(std::time::UNIX_EPOCH)?;
    let revived = limora_core::cli::revive_session(root, &name, size)?;
    assert_eq!(revived["revived_from"], json!(name));
    let (_, new) = session_name(&revived)?;
    assert_ne!(new, id);
    assert_eq!(std::fs::read(left.join("session.db"))?, b"");
    // Asked again, it is the same session.
    let again = limora_core::cli::revive_session(root, &name, size)?;
    assert_eq!(session_name(&again)?.1, new);
    Ok(())
}

/// Lose `panes + 1` sessions with the machine, then time one revive alone
/// and the rest at once.
fn revive_times(root: &Path, bin: &Path, here: &str, panes: usize) -> Result<(Duration, Duration)> {
    let mut lost = Vec::new();
    for _ in 0..=panes {
        let started = lc_in(root, bin, &["new", here])?;
        let directory = PathBuf::from(started["directory"].as_str().context("directory")?);
        let name = directory
            .file_name()
            .and_then(|n| n.to_str())
            .context("name")?;
        // Some history for each new worker to read back.
        lc_json(root, &["send", name, "seq 1 4000"])?;
        lost.push((directory.clone(), name.to_owned()));
    }
    for (_, name) in &lost {
        wait(|| Ok(screen_text(root, name)?.contains("4000")))?;
    }
    lc_json(root, &["stop"])?;
    for (directory, _) in &lost {
        kill_session(directory)?;
    }
    lc_in(root, bin, &["restart"])?;
    let size = Size::new(80, 24)?;

    // One alone, for what a revive costs here.
    let (_, first) = lost.remove(0);
    let alone = Instant::now();
    limora_core::cli::revive_session(root, &first, size)?;
    let alone = alone.elapsed();

    let together = Instant::now();
    std::thread::scope(|scope| {
        let revivals: Vec<_> = lost
            .iter()
            .map(|(_, name)| {
                scope.spawn(move || limora_core::cli::revive_session(root, name, size))
            })
            .collect();
        revivals
            .into_iter()
            .try_for_each(|revival| revival.join().expect("revive thread").map(drop))
    })?;
    Ok((alone, together.elapsed()))
}

/// A `claude` in `root/bin` that prints its arguments, then, once its
/// screen is quiet, reports conversation `conv-1` through the real hook and
/// waits as a process still named `claude`. Returns `root/bin`.
fn fake_claude(root: &Path) -> Result<PathBuf> {
    let bin = root.join("bin");
    std::fs::create_dir(&bin)?;
    let hook = limora_core::agents::agent("claude")
        .context("claude")?
        .hook();
    let wait_dir = root.join("wait");
    std::fs::create_dir(&wait_dir)?;
    std::os::unix::fs::symlink("/bin/sleep", wait_dir.join("claude"))?;
    let fake = format!(
        "#!/bin/sh\necho \"fake-claude args:$*\"\necho ready\nsleep 2\n\
         printf '{{\"session_id\":\"conv-1\",\"cwd\":\"%s\"}}' \"$PWD\" | /bin/sh -c '{}'\n\
         exec {} 60\n",
        hook.replace('\'', "'\\''"),
        wait_dir.join("claude").display()
    );
    std::fs::write(bin.join("claude"), fake)?;
    std::fs::set_permissions(bin.join("claude"), std::fs::Permissions::from_mode(0o755))?;
    Ok(bin)
}

fn session_name(value: &Value) -> Result<(PathBuf, String)> {
    let directory = PathBuf::from(value["directory"].as_str().context("directory")?);
    let name = directory
        .file_name()
        .and_then(|name| name.to_str())
        .context("name")?
        .to_owned();
    Ok((directory, name))
}

#[test]
fn a_new_shell_types_its_command_at_the_first_prompt_and_stays_after_it() -> Result<()> {
    let root = LcRoot::new()?;
    let root = root.path();
    let bin = fake_claude(root)?;
    lc_in(root, &bin, &["restart"])?;
    let started = limora_core::cli::start_typing(
        root,
        Some(root.to_path_buf()),
        Size::new(100, 30)?,
        vec!["/bin/sh".into()],
        "echo typed-$((40 + 2)); exit_code=7\r".into(),
    )?;
    let (directory, name) = session_name(&started)?;
    wait(|| Ok(screen_text(root, &name)?.contains("typed-42")))?;
    lc_json(root, &["send", &name, "echo still-$exit_code"])?;
    wait(|| Ok(screen_text(root, &name)?.contains("still-7")))?;
    let process = &limora_core::worker::status(&directory)?["process"];
    assert_eq!(process["command"], json!(["/bin/sh"]));
    Ok(())
}

#[test]
fn a_resume_waits_for_a_shell_that_asks_something_first() -> Result<()> {
    let root = LcRoot::new()?;
    let root = root.path();
    let bin = fake_claude(root)?;
    // A shell whose startup asks, as an update check would, before its
    // line editor comes up.
    let shell = bin.join("zsh");
    std::fs::write(
        &shell,
        "#!/bin/sh\nprintf 'Update? [Y/n] '\nread answer\necho \"answered:$answer\"\n\
         exec /bin/bash --norc --noprofile -i\n",
    )?;
    std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o755))?;
    let here = root.to_str().context("utf-8 root")?;
    let asked = |name: &str| -> Result<usize> {
        Ok(screen_text(root, name)?.matches("Update? [Y/n]").count())
    };

    lc_shell(root, &bin, &shell, &["restart"])?;
    let (directory, name) = session_name(&lc_shell(root, &bin, &shell, &["new", here])?)?;
    wait(|| Ok(asked(&name)? == 1))?;
    lc_json(root, &["send", &name, "n"])?;
    wait(|| Ok(screen_text(root, &name)?.contains("answered:n")))?;
    lc_json(root, &["send", &name, "claude"])?;
    wait(|| {
        let process = &limora_core::worker::status(&directory)?["process"];
        Ok(process["agent"]["id"] == "conv-1" && process["foreground"] == "claude")
    })?;

    lc_json(root, &["stop"])?;
    kill_session(&directory)?;
    lc_shell(root, &bin, &shell, &["restart"])?;
    let revived = limora_core::cli::revive_session(root, &name, Size::new(100, 30)?)?;
    let (_, revived) = session_name(&revived)?;
    wait(|| Ok(asked(&revived)? == 2))?;
    // Long past the quiet the command would otherwise be typed after.
    std::thread::sleep(Duration::from_millis(1500));
    let text = screen_text(root, &revived)?;
    assert!(!text.contains("answered:claude"), "{text}");
    lc_json(root, &["send", &revived, "n"])?;
    wait(|| Ok(screen_text(root, &revived)?.contains("fake-claude args:--resume conv-1")))?;
    Ok(())
}

#[test]
fn a_session_killed_with_the_machine_comes_back_with_its_history_and_agent() -> Result<()> {
    let root = LcRoot::new()?;
    let root = root.path();
    let bin = fake_claude(root)?;
    let here = root.to_str().context("utf-8 root")?;

    lc_in(root, &bin, &["restart"])?;
    let agent = lc_in(root, &bin, &["new", here])?;
    let shell = lc_in(root, &bin, &["new", here])?;
    let named = session_name;
    let (agent_dir, agent_name) = named(&agent)?;
    let (shell_dir, shell_name) = named(&shell)?;
    lc_json(root, &["send", &agent_name, "claude"])?;
    lc_json(root, &["send", &shell_name, "echo before-restart"])?;
    // The worker confirms the report once it sees claude in front.
    wait(|| {
        let process = &limora_core::worker::status(&agent_dir)?["process"];
        Ok(process["agent"]["id"] == "conv-1" && process["foreground"] == "claude")
    })
    .with_context(|| {
        let status = limora_core::worker::status(&agent_dir);
        let text = screen_text(root, &agent_name).unwrap_or_default();
        format!("agent never confirmed: {status:?}\n{text}")
    })?;
    // The typed line, then what it printed.
    wait(|| {
        Ok(screen_text(root, &shell_name)?
            .matches("before-restart")
            .count()
            >= 2)
    })?;
    // The shell moves to another folder, then dies as a full-screen
    // program would leave it: scrolling held to a few rows, a status line
    // drawn under the cursor.
    lc_json(
        root,
        &[
            "send",
            &shell_name,
            // Spelled in two parts, so only the drawn line reads whole.
            r"cd wait; printf '\033[2;6r\033[20;1HLEFT%sSTATUS\033[8;1H' OVER-",
        ],
    )?;
    let space = limora_core::worker::status(&shell_dir)?["process"]["cwd"].clone();
    wait(|| {
        let process = &limora_core::worker::status(&shell_dir)?["process"];
        Ok(screen_text(root, &shell_name)?.contains("LEFTOVER-STATUS")
            && process["directory"]
                .as_str()
                .is_some_and(|folder| folder.ends_with("/wait")))
    })?;

    lc_json(root, &["stop"])?;
    kill_session(&agent_dir)?;
    kill_session(&shell_dir)?;
    lc_in(root, &bin, &["restart"])?;

    let size = Size::new(100, 30)?;
    let revived = limora_core::cli::revive_session(root, &agent_name, size)?;
    assert_eq!(revived["revived_from"], agent_name);
    let (_, new_agent) = named(&revived)?;
    wait(|| Ok(screen_text(root, &new_agent)?.contains("fake-claude args:--resume conv-1")))?;
    let text = screen_text(root, &new_agent)?;
    let first = text.find("fake-claude args:").context("old history kept")?;
    let banner = text
        .find("restored after restart")
        .context("banner under it")?;
    assert!(first < banner, "{text}");

    // Asking again gives the same session; the old one reads replaced.
    let again = limora_core::cli::revive_session(root, &agent_name, size)?;
    assert_eq!(again["reused"], true);
    assert_eq!(named(&again)?.1, new_agent);
    let listed = lc_json(root, &["ls", "--all"])?;
    let old = listed
        .as_array()
        .into_iter()
        .flatten()
        .find(|entry| entry["name"] == agent_name.as_str())
        .context("old session listed")?;
    assert_eq!(old["last_process"]["phase"], json!("replaced"));
    assert_eq!(old["last_process"]["replaced_by"], json!(new_agent));
    let live = lc_json(root, &["ls"])?;
    assert!(!live.to_string().contains(&agent_name), "{live}");

    // A shell at its prompt comes back as a shell; nothing is typed.
    let revived = limora_core::cli::revive_session(root, &shell_name, size)?;
    let (new_shell_dir, new_shell) = named(&revived)?;
    let process = limora_core::worker::status(&new_shell_dir)?["process"].clone();
    assert_eq!(process["cwd"], space);
    assert!(
        process["directory"]
            .as_str()
            .is_some_and(|folder| folder.ends_with("/wait")),
        "{process}"
    );
    lc_json(root, &["send", &new_shell, "seq 101 140"])?;
    wait(|| Ok(screen_text(root, &new_shell)?.contains("\n140")))?;
    let text = screen_text(root, &new_shell)?;
    assert!(
        text.contains("\n101\n") && !text.contains("LEFTOVER-STATUS"),
        "{text}"
    );
    lc_json(root, &["send", &new_shell, "echo after-restart"])?;
    wait(|| {
        Ok(screen_text(root, &new_shell)?
            .matches("after-restart")
            .count()
            >= 2)
    })?;
    let text = screen_text(root, &new_shell)?;
    assert!(
        text.contains("before-restart") && !text.contains("fake-claude"),
        "{text}"
    );

    assert!(limora_core::cli::revive_session(root, &new_shell, size).is_err());

    for name in [new_agent, new_shell] {
        lc_json(root, &["end", &name])?;
    }
    lc_json(root, &["stop"])?;
    Ok(())
}

/// The session that replaced `name`, once the core brought it back.
fn successor(root: &Path, name: &str) -> Result<String> {
    let deadline = Instant::now() + Duration::from_secs(25);
    loop {
        let listed = lc_json(root, &["ls", "--all"])?;
        let entry = listed
            .as_array()
            .into_iter()
            .flatten()
            .find(|entry| entry["name"] == name);
        if let Some(by) = entry.and_then(|entry| entry["last_process"]["replaced_by"].as_str()) {
            return Ok(by.to_owned());
        }
        ensure!(Instant::now() < deadline, "{name} never came back");
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn only_listed_commands_run_again_after_a_reboot_or_a_crash() -> Result<()> {
    let root = LcRoot::new()?;
    let root = root.path();
    let bin = root.join("bin");
    std::fs::create_dir(&bin)?;
    // Becomes another program soon, as `cargo run` does.
    let serve = "#!/bin/sh\necho \"serving:$PORT:$*\"\nsleep 0.1\nexec sleep 300\n";
    std::fs::write(bin.join("serve"), serve)?;
    std::fs::set_permissions(bin.join("serve"), std::fs::Permissions::from_mode(0o755))?;
    let here = root.to_str().context("utf-8 root")?;

    lc_in(root, &bin, &["restart"])?;
    assert!(
        !lc(root, &["restore", "add", "serve | cat"])?
            .status
            .success()
    );
    lc_json(root, &["restore", "add", "PORT=7 serve web *"])?;
    lc_json(root, &["restore", "add", "vim"])?;
    lc_json(root, &["restore", "rm", "vim"])?;
    let list = json!({ "commands": ["PORT=7 serve web *"] });
    assert_eq!(lc_json(root, &["restore", "ls"])?, list);

    let start = |line: &str| -> Result<(PathBuf, String)> {
        let (directory, name) = session_name(&lc_in(root, &bin, &["new", here])?)?;
        lc_json(root, &["send", &name, line])?;
        wait(|| {
            let process = &limora_core::worker::status(&directory)?["process"];
            let running = process["running"]["args"].as_array();
            Ok(running.is_some_and(|args| args.iter().any(|arg| arg == "300")))
        })
        .with_context(|| format!("{line}: {:?}", limora_core::worker::status(&directory)))?;
        Ok((directory, name))
    };
    let (listed_dir, listed) = start("serve web 'a b'")?;
    let (other_dir, other) = start("serve api")?;
    let (piped_dir, piped) = start("serve web x | cat")?;

    lc_json(root, &["stop"])?;
    for directory in [&listed_dir, &other_dir, &piped_dir] {
        kill_session(directory)?;
    }
    lc_in(root, &bin, &["restart"])?;

    let back = successor(root, &listed)?;
    wait(|| Ok(screen_text(root, &back)?.contains("serving:7:web a b")))?;

    for (name, command) in [(&other, "serve api"), (&piped, "serve web x")] {
        let revived = limora_core::cli::revive_session(root, name, Size::new(100, 30)?)?;
        assert_eq!(revived["reused"], Value::Null, "the core left it alone");
        let (_, new) = session_name(&revived)?;
        lc_json(root, &["send", &new, "echo at-$((40 + 2))"])?;
        wait(|| Ok(screen_text(root, &new)?.contains("at-42")))?;
        let text = screen_text(root, &new)?;
        let note = format!("restored after restart · {command} was running");
        assert!(text.contains(&note), "{text}");
        assert_eq!(text.matches("serving:").count(), 1, "{text}");
    }

    // A worker that dies while the core runs.
    let (crashed_dir, crashed) = start("serve web y")?;
    kill_session(&crashed_dir)?;
    let back = successor(root, &crashed)?;
    wait(|| Ok(screen_text(root, &back)?.contains("serving:7:web y")))?;
    Ok(())
}

/// Tests run debug builds, which leave the control groups alone: what is
/// checked here is whose limit is kept where, and that a pane says when its
/// limit is not in force.
#[cfg(target_os = "linux")]
#[test]
fn a_session_starts_with_the_default_limit_and_a_revived_one_keeps_its_own() -> Result<()> {
    let root = LcRoot::new()?;
    let root = root.path();
    let here = root.to_str().context("utf-8 root")?;
    lc_json(root, &["restart"])?;
    assert_eq!(lc_json(root, &["limit"])?, json!({ "limit": {} }));
    let (_, free) = session_name(&lc_json(root, &["new", here])?)?;
    let unlimited = json!({ "limit": {}, "in_force": true });
    assert_eq!(lc_json(root, &["limit", &free])?, unlimited);

    let default = json!({ "limit": { "memory": 1_u64 << 30, "cpu": 0.5 } });
    let set = lc_json(root, &["limit", "--memory", "1G", "--cpu", "0.5"])?;
    assert_eq!(set, default);
    assert!(!lc(root, &["limit", "--memory", "1M"])?.status.success());
    assert_eq!(lc_json(root, &["limit"])?, default);

    let (limited_dir, limited) = session_name(&lc_json(root, &["new", here])?)?;
    let own = json!({ "limit": default["limit"], "in_force": false });
    assert_eq!(lc_json(root, &["limit", &limited])?, own);
    assert_eq!(lc_json(root, &["limit", &free])?, unlimited);
    wait(|| Ok(screen_text(root, &limited)?.contains("memory and CPU limit not applied")))?;
    // One that cannot be put in force is not saved.
    assert!(!lc(root, &["limit", &free, "--cpu", "1"])?.status.success());
    assert_eq!(lc_json(root, &["limit", &free])?, unlimited);

    lc_json(root, &["limit", "--memory", "none", "--cpu", "none"])?;
    lc_json(root, &["stop"])?;
    kill_session(&limited_dir)?;
    lc_json(root, &["restart"])?;
    let revived = limora_core::cli::revive_session(root, &limited, Size::new(100, 30)?)?;
    let (_, back) = session_name(&revived)?;
    assert_eq!(lc_json(root, &["limit", &back])?, own);
    Ok(())
}
