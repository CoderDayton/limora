#![cfg(unix)]

mod common;

use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use limora_core::{
    session::Session,
    terminal::Size,
    worker::{
        self,
        protocol::{self, Request},
    },
};
use serde_json::Value;

/// A core of its own in a private temporary root, stopped on drop.
struct Core {
    root: tempfile::TempDir,
    process: Child,
}

impl Core {
    fn start() -> Result<Self> {
        let root = tempfile::tempdir()?;
        std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700))?;
        let process = Command::new(env!("CARGO_BIN_EXE_lc"))
            .args(["serve", "--root"])
            .arg(root.path())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()?;
        let socket = root.path().join("core.sock");
        wait(|| Ok(std::os::unix::net::UnixStream::connect(&socket).is_ok()))?;
        Ok(Self { root, process })
    }

    /// `lc --root ROOT ARGS`. The data folder also points inside the temporary
    /// root, so a misplaced `--root` cannot reach the user's own core.
    fn lc(&self, args: &[&str]) -> Result<Output> {
        Ok(Command::new(env!("CARGO_BIN_EXE_lc"))
            .arg("--root")
            .arg(self.root.path())
            .args(args)
            .env("XDG_DATA_HOME", self.root.path())
            .output()?)
    }
}

impl Drop for Core {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

struct Live {
    directory: PathBuf,
    core: Core,
}

impl Live {
    fn start(script: &str) -> Result<Self> {
        let core = Core::start()?;
        let here = core.root.path().to_str().unwrap().to_owned();
        let output = core.lc(&["new", &here, "--", "/bin/sh", "-c", script])?;
        ensure!(
            output.status.success(),
            "new failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let receipt: Value = serde_json::from_slice(&output.stdout)?;
        ensure!(
            receipt["worker_pid"].as_u64().is_some(),
            "missing readiness receipt"
        );
        let directory = PathBuf::from(receipt["directory"].as_str().context("no directory")?);
        Ok(Self { directory, core })
    }

    fn view(&self) -> Result<limora_core::session::SessionView> {
        Session::open_read_only(&self.directory.join("session.db"))?.view()
    }

    fn wait_text(&self, text: &str) -> Result<()> {
        wait(|| Ok(self.view()?.terminal.text.contains(text)))
    }

    fn wait_exit(&self) -> Result<()> {
        wait(|| {
            Ok(self
                .view()?
                .last_process
                .as_ref()
                .is_some_and(|runtime| runtime["phase"] == "exited"))
        })
    }

    fn send(&self, id: &str, bytes: &[u8]) -> Result<Value> {
        protocol::request(
            &self.directory,
            Request::Input {
                id: id.into(),
                bytes: bytes.into(),
            },
        )
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        let _ = protocol::request(&self.directory, Request::Terminate);
        let _ = wait(|| Ok(protocol::request(&self.directory, Request::Status).is_err()));
    }
}

fn wait(mut condition: impl FnMut() -> Result<bool>) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if condition()? {
            return Ok(());
        }
        ensure!(
            Instant::now() < deadline,
            "worker did not reach expected state before deadline"
        );
        std::thread::sleep(Duration::from_millis(15));
    }
}

#[test]
fn detached_worker_records_after_launcher_exits_and_saves_exit_status() -> Result<()> {
    let live = Live::start(
        "test -t 0 && test -t 1 || exit 99; printf 'before\\n'; sleep 0.15; pwd; printf 'after\\n'; exit 7",
    )?;
    live.wait_text("before")?;
    assert!(
        worker::status(&live.directory)?["connected"]
            .as_bool()
            .unwrap()
    );
    live.wait_exit()?;
    let view = live.view()?;
    assert!(view.terminal.text.contains("after"));
    assert!(
        view.terminal
            .text
            .contains(live.core.root.path().to_str().unwrap())
    );
    assert_eq!(view.last_process.as_ref().unwrap()["exit_code"], 7);
    assert!(
        !worker::status(&live.directory)?["connected"]
            .as_bool()
            .unwrap()
    );
    Session::open_read_only(&live.directory.join("session.db"))?.verify()?;
    Ok(())
}

#[test]
fn input_receipts_prevent_duplicate_delivery_and_survive_exit() -> Result<()> {
    let live = Live::start(
        "stty -echo; printf 'ready\\n'; IFS= read -r first; printf 'got:%s\\n' \"$first\"; IFS= read -r second; printf 'next:%s\\n' \"$second\"",
    )?;
    live.wait_text("ready")?;
    let snapshot = Session::open_read_only(&live.directory.join("session.db"))?;
    let snapshot_before = snapshot.view()?;
    assert!(Session::open(&live.directory.join("session.db")).is_err());
    let id = uuid::Uuid::new_v4().to_string();
    let receipt = live.send(&id, b"hello\n")?;
    assert_eq!(receipt["delivery"], "written");
    assert_eq!(live.send(&id, b"hello\n")?, receipt);
    live.wait_text("got:hello")?;
    live.send(&uuid::Uuid::new_v4().to_string(), b"world\n")?;
    live.wait_exit()?;
    assert!(live.view()?.terminal.text.contains("next:world"));
    let output = live
        .core
        .lc(&["receipt", live.directory.to_str().unwrap(), &id])?;
    assert!(output.status.success());
    assert_eq!(serde_json::from_slice::<Value>(&output.stdout)?, receipt);
    assert_eq!(snapshot.view()?, snapshot_before);
    Ok(())
}

#[test]
fn live_resize_changes_kernel_and_recorded_dimensions() -> Result<()> {
    let live = Live::start("stty -echo; printf 'ready\\n'; IFS= read -r go; stty size")?;
    live.wait_text("ready")?;
    let response = protocol::request(
        &live.directory,
        Request::Resize {
            size: Size::new(100, 40)?,
        },
    )?;
    assert_eq!(response["applied"], true);
    live.send(&uuid::Uuid::new_v4().to_string(), b"go\n")?;
    live.wait_exit()?;
    let view = live.view()?;
    assert!(view.terminal.text.contains("40 100"));
    assert_eq!(view.terminal.size, Size::new(100, 40)?);
    Ok(())
}

#[test]
fn terminal_query_replies_are_sent_only_during_live_execution() -> Result<()> {
    // Read the cursor report without line buffering or echo. The reply must
    // originate from the committed live output, not from later inspection.
    let live = Live::start(
        "stty raw -echo min 1 time 0; printf '\\033[6n'; reply=$(dd bs=1 count=6 2>/dev/null); printf '\\r\\nreply:%s\\r\\n' \"$reply\"",
    )?;
    live.wait_exit()?;
    assert!(live.view()?.terminal.text.contains("reply:"));
    let before = live.view()?;
    for _ in 0..2 {
        let mut session = Session::open_read_only(&live.directory.join("session.db"))?;
        session.verify()?;
        assert_eq!(session.view()?, before);
    }
    Ok(())
}

#[test]
fn malformed_clients_and_storage_failures_do_not_end_the_worker() -> Result<()> {
    let live = Live::start(
        "stty -echo; printf 'ready\\n'; IFS= read -r go; printf 'saved-after-pause\\n'; IFS= read -r stop",
    )?;
    live.wait_text("ready")?;
    let mut bad = std::os::unix::net::UnixStream::connect(live.directory.join("worker.sock"))?;
    bad.write_all(&u32::MAX.to_be_bytes())?;
    drop(bad);
    let database = live.directory.join("session.db");
    let connection = rusqlite::Connection::open(&database)?;
    connection.execute_batch("CREATE TRIGGER reject_output BEFORE INSERT ON events BEGIN SELECT RAISE(ABORT, 'test storage failure'); END;")?;
    live.send(&uuid::Uuid::new_v4().to_string(), b"go\n")?;
    wait(|| Ok(!protocol::request(&live.directory, Request::Status)?["paused_error"].is_null()))?;
    assert!(!live.view()?.terminal.text.contains("saved-after-pause"));
    connection.execute_batch("DROP TRIGGER reject_output")?;
    live.wait_text("saved-after-pause")?;
    assert_eq!(
        live.view()?
            .terminal
            .text
            .matches("saved-after-pause")
            .count(),
        1
    );
    protocol::request(&live.directory, Request::Terminate)?;
    live.wait_exit()?;
    assert!(live.view()?.last_process.as_ref().unwrap()["signal"].is_string());
    Ok(())
}

#[test]
fn killed_worker_leaves_history_and_releases_writer_without_respawning() -> Result<()> {
    let live = Live::start("stty -echo; printf 'durable-ready\\n'; IFS= read -r stop")?;
    live.wait_text("durable-ready")?;
    let status = protocol::request(&live.directory, Request::Status)?;
    let pid = status["process"]["worker_pid"]
        .as_u64()
        .context("worker pid")?;
    let before = live.view()?;
    nix::sys::signal::kill(
        nix::unistd::Pid::from_raw(pid as i32),
        nix::sys::signal::Signal::SIGKILL,
    )?;
    wait(|| Ok(Session::open(&live.directory.join("session.db")).is_ok()))?;
    assert_eq!(live.view()?, before);
    let status = worker::status(&live.directory)?;
    assert_eq!(status["connected"], false);
    assert_eq!(status["process_liveness"], "unknown");
    Session::open_read_only(&live.directory.join("session.db"))?.verify()?;
    Ok(())
}

fn gone(pid: u64) -> bool {
    match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        Ok(stat) => stat
            .rsplit_once(") ")
            .is_some_and(|(_, rest)| rest.starts_with('Z')),
        Err(_) => true,
    }
}

#[test]
fn deleting_a_live_sessions_folder_ends_its_program_and_worker() -> Result<()> {
    let live = Live::start("printf 'orphan-ready\\n'; exec sleep 600")?;
    live.wait_text("orphan-ready")?;
    let process = &protocol::request(&live.directory, Request::Status)?["process"];
    let worker = process["worker_pid"].as_u64().context("worker pid")?;
    let program = process["child_pid"].as_u64().context("child pid")?;
    std::fs::remove_dir_all(&live.directory)?;
    wait(|| Ok(gone(worker) && gone(program)))
}

#[test]
fn failed_spawn_is_recorded_and_existing_sessions_are_never_overwritten() -> Result<()> {
    let core = Core::start()?;
    let id = uuid::Uuid::new_v4().to_string();
    let directory = core.root.path().join(&id);
    let output = core.lc(&[
        "new",
        "--request-id",
        &id,
        "--",
        "/limora/command/does-not-exist",
    ])?;
    assert!(!output.status.success());
    let before = Session::open_read_only(&directory.join("session.db"))?.view()?;
    assert_eq!(before.last_process.as_ref().unwrap()["phase"], "failed");
    // The same request again names the failed session; nothing runs.
    let repeated = core.lc(&[
        "new",
        "--request-id",
        &id,
        "--",
        "/bin/sh",
        "-c",
        "echo must-not-run",
    ])?;
    let repeated: Value = serde_json::from_slice(&repeated.stdout)?;
    assert_eq!(repeated["reused"], true);
    assert_eq!(
        Session::open_read_only(&directory.join("session.db"))?.view()?,
        before
    );
    Ok(())
}

#[test]
fn uncertain_input_receipt_does_not_cause_redelivery() -> Result<()> {
    let live = Live::start(
        "stty -echo; printf 'ready\\n'; IFS= read -r first; printf 'got:%s\\n' \"$first\"; IFS= read -r second; printf 'next:%s\\n' \"$second\"",
    )?;
    live.wait_text("ready")?;
    let connection = rusqlite::Connection::open(live.directory.join("session.db"))?;
    connection.execute_batch("CREATE TRIGGER fail_receipt BEFORE UPDATE ON input_receipts BEGIN SELECT RAISE(ABORT, 'test receipt failure'); END;")?;
    let id = uuid::Uuid::new_v4().to_string();
    assert!(live.send(&id, b"first\n").is_err());
    let receipt = protocol::request(&live.directory, Request::Receipt { id: id.clone() })?;
    assert_eq!(receipt["delivery"], "uncertain");
    connection.execute_batch("DROP TRIGGER fail_receipt")?;
    live.wait_text("got:first")?;
    assert_eq!(live.send(&id, b"first\n")?["delivery"], "written");
    live.send(&uuid::Uuid::new_v4().to_string(), b"second\n")?;
    live.wait_exit()?;
    assert!(live.view()?.terminal.text.contains("next:second"));
    Ok(())
}

#[test]
fn output_column_mode_resizes_the_live_pty() -> Result<()> {
    let live = Live::start(
        r"stty -echo; printf '\033[?40h\033[?3hmode-ready\n'; IFS= read -r go; stty size",
    )?;
    live.wait_text("mode-ready")?;
    assert_eq!(live.view()?.terminal.size, Size::new(132, 24)?);
    live.send(&uuid::Uuid::new_v4().to_string(), b"go\n")?;
    live.wait_exit()?;
    assert!(live.view()?.terminal.text.contains("24 132"));
    Ok(())
}

#[test]
fn slow_frame_cannot_indefinitely_block_recording() -> Result<()> {
    let live = Live::start("printf 'ready\\n'; sleep 0.15; printf 'continued\\n'; sleep 0.5")?;
    live.wait_text("ready")?;
    let stream = std::os::unix::net::UnixStream::connect(live.directory.join("worker.sock"))?;
    let sender = std::thread::spawn(move || {
        let mut stream = stream;
        for byte in 100_u32.to_be_bytes().into_iter().chain([b' '; 40]) {
            if stream.write_all(&[byte]).is_err() {
                break;
            }
            std::thread::sleep(Duration::from_millis(80));
        }
    });
    let start = Instant::now();
    live.wait_text("continued")?;
    assert!(start.elapsed() < Duration::from_secs(2));
    sender.join().unwrap();
    live.wait_exit()?;
    Ok(())
}

/// macOS takes the terminal from every program once the first one exits, so
/// the session ends there and then, and what it left behind ends with it.
#[cfg(target_os = "macos")]
#[test]
fn descendants_end_with_the_original_leader() -> Result<()> {
    let live = Live::start(r#"trap '' HUP; sleep 60 & printf 'descendant:%s\n' "$!"; exit 0"#)?;
    live.wait_exit()?;
    let view = live.view()?;
    assert_eq!(view.last_process.as_ref().unwrap()["exit_code"], 0);
    let (_, rest) = view
        .terminal
        .text
        .split_once("descendant:")
        .context("descendant pid")?;
    let pid = rest.split_whitespace().next().context("missing pid")?;
    let descendant = nix::unistd::Pid::from_raw(pid.parse()?);
    wait(|| Ok(nix::sys::signal::kill(descendant, None).is_err()))
}

#[cfg(not(target_os = "macos"))]
#[test]
fn terminate_reaches_descendants_after_the_original_leader_exits() -> Result<()> {
    let live = Live::start(r#"trap '' HUP; sleep 60 & printf 'descendant:%s\n' "$!"; exit 0"#)?;
    live.wait_text("descendant:")?;
    wait(|| {
        Ok(protocol::request(&live.directory, Request::Status)?["process"]["phase"] == "draining")
    })?;
    let text = live.view()?.terminal.text;
    let descendant: i32 = text
        .split("descendant:")
        .nth(1)
        .context("descendant pid")?
        .split_whitespace()
        .next()
        .context("missing pid")?
        .parse()?;
    protocol::request(&live.directory, Request::Terminate)?;
    let result = live.wait_exit();
    if result.is_err() {
        // Clean up the known long-lived test child if the regression returns.
        let _ = nix::sys::signal::kill(
            nix::unistd::Pid::from_raw(descendant),
            nix::sys::signal::Signal::SIGKILL,
        );
        let _ = live.wait_exit();
    }
    result?;
    assert_eq!(live.view()?.last_process.as_ref().unwrap()["exit_code"], 0);
    Ok(())
}

#[test]
fn final_persistence_failures_pause_and_retry_without_losing_normal_exit() -> Result<()> {
    for stage in ["snapshot", "draining", "exited"] {
        let live = Live::start(
            "stty -echo; printf 'ready\\n'; IFS= read -r go; printf 'final-output\\n'; exit 7",
        )?;
        live.wait_text("ready")?;
        let connection = rusqlite::Connection::open(live.directory.join("session.db"))?;
        let trigger = if stage == "snapshot" {
            "CREATE TRIGGER fail_final BEFORE INSERT ON snapshots BEGIN SELECT RAISE(ABORT, 'final snapshot failure'); END;".to_owned()
        } else {
            format!(
                "CREATE TRIGGER fail_final BEFORE UPDATE ON runtime WHEN json_extract(NEW.payload, '$.phase') = '{stage}' BEGIN SELECT RAISE(ABORT, 'final lifecycle failure'); END;"
            )
        };
        connection.execute_batch(&trigger)?;
        live.send(&uuid::Uuid::new_v4().to_string(), b"finish\n")?;
        let paused = wait(|| {
            Ok(!protocol::request(&live.directory, Request::Status)?["paused_error"].is_null())
        });
        if let Err(error) = paused {
            connection.execute_batch("DROP TRIGGER fail_final")?;
            return Err(error)
                .with_context(|| format!("worker disconnected during {stage} persistence"));
        }
        let status = protocol::request(&live.directory, Request::Status)?;
        assert_ne!(status["process"]["phase"], "failed");
        assert_ne!(status["process"]["phase"], "exited");
        assert_eq!(status["process"]["exit_code"], 7);
        if stage == "exited" {
            // The checkpoint already committed. Retrying the lifecycle write
            // must not require another successful checkpoint insertion.
            connection.execute_batch("CREATE TRIGGER block_repeat BEFORE INSERT ON snapshots BEGIN SELECT RAISE(ABORT, 'checkpoint already saved'); END;")?;
        }
        connection.execute_batch("DROP TRIGGER fail_final")?;
        live.wait_exit()?;
        let final_view = live.view()?;
        assert!(final_view.terminal.text.contains("final-output"));
        let runtime = final_view.last_process.as_ref().unwrap();
        assert_eq!(runtime["phase"], "exited");
        assert_eq!(runtime["exit_code"], 7);
        assert!(runtime["error"].is_null());
        Session::open_read_only(&live.directory.join("session.db"))?.verify()?;
    }
    Ok(())
}

#[test]
fn live_size_reports_and_clipboard_denials_reach_the_program() -> Result<()> {
    let initial = b"\x1b[8;24;80t";
    let columns = b"\x1b[8;40;132t";
    let denied = b"\x1b]5522;type=write:status=EPERM:id=blocked\x1b\\";
    let script = format!(
        r#"
        stty raw -echo min 1 time 0
        printf '\033[18t'
        reply=$(dd bs=1 count={} 2>/dev/null | od -An -tx1 | tr -d ' \n')
        printf '\r\ninitial:%s\r\n' "$reply"
        IFS= read -r go
        printf '\033[?40h\033[?3h\033[18t'
        reply=$(dd bs=1 count={} 2>/dev/null | od -An -tx1 | tr -d ' \n')
        printf '\r\ncolumns:%s\r\n' "$reply"
        printf '\033]5522;type=write:id=blocked\033\\\033]5522;type=wdata:mime=dGV4dC9wbGFpbg==;aGk=\033\\\033]5522;type=wdata\033\\'
        reply=$(dd bs=1 count={} 2>/dev/null | od -An -tx1 | tr -d ' \n')
        printf '\r\nclipboard:%s\r\n' "$reply"
    "#,
        initial.len(),
        columns.len(),
        denied.len()
    );
    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }
    let live = Live::start(&script)?;
    live.wait_text(&format!("initial:{}", hex(initial)))?;
    protocol::request(
        &live.directory,
        Request::Resize {
            size: Size::new(100, 40)?,
        },
    )?;
    live.send(&uuid::Uuid::new_v4().to_string(), b"\n")?;
    live.wait_exit()?;
    let view = live.view()?;
    assert!(
        view.terminal
            .text
            .contains(&format!("columns:{}", hex(columns)))
    );
    assert!(
        view.terminal
            .text
            .contains(&format!("clipboard:{}", hex(denied)))
    );
    assert_eq!(view.terminal.size, Size::new(132, 40)?);
    assert_eq!(view.last_process.as_ref().unwrap()["exit_code"], 0);
    Session::open_read_only(&live.directory.join("session.db"))?.verify()?;
    Ok(())
}

fn pattern(len: usize, salt: usize) -> Vec<u8> {
    (0..len).map(|i| ((i + salt) * 31 % 251) as u8).collect()
}

#[test]
fn a_200_kib_paste_arrives_byte_exact_and_reports_written() -> Result<()> {
    const SIZE: usize = 200 * 1024;
    let out = tempfile::tempdir()?;
    let file = out.path().join("pasted.bin");
    let live = Live::start(&format!(
        "stty raw -echo; printf 'ready\\n'; head -c {SIZE} > {}",
        file.display()
    ))?;
    live.wait_text("ready")?;
    let bytes = pattern(SIZE, 0);
    let receipt = live.send(&uuid::Uuid::new_v4().to_string(), &bytes)?;
    assert_eq!(receipt["delivery"], "written");
    assert_eq!(receipt["written_bytes"], SIZE);
    live.wait_exit()?;
    assert!(std::fs::read(&file)? == bytes, "stored input differs");
    Ok(())
}

#[test]
fn a_paste_nobody_reads_is_partial_within_the_deadline_and_status_still_answers() -> Result<()> {
    const SIZE: usize = 200 * 1024;
    let live = Live::start("stty raw -echo; printf 'ready\\n'; sleep 30")?;
    live.wait_text("ready")?;
    let id = uuid::Uuid::new_v4().to_string();
    let started = Instant::now();
    let (receipt, slowest) = std::thread::scope(|scope| -> Result<_> {
        let paste = scope.spawn(|| live.send(&id, &pattern(SIZE, 0)));
        let mut slowest = Duration::ZERO;
        while !paste.is_finished() {
            let begun = Instant::now();
            protocol::request(&live.directory, Request::Status)?;
            slowest = slowest.max(begun.elapsed());
            std::thread::sleep(Duration::from_millis(20));
        }
        Ok((paste.join().unwrap()?, slowest))
    })?;
    assert_eq!(receipt["delivery"], "partial", "{receipt}");
    assert!(receipt["written_bytes"].as_u64().unwrap() < SIZE as u64);
    assert!(started.elapsed() < Duration::from_secs(3));
    assert!(
        slowest < Duration::from_millis(500),
        "status took {slowest:?}"
    );
    let recorded = protocol::request(&live.directory, Request::Receipt { id })?;
    assert_eq!(recorded, receipt);
    Ok(())
}

#[test]
fn a_slow_reader_that_never_idles_for_two_seconds_gets_the_whole_paste() -> Result<()> {
    const SIZE: usize = 300 * 1024;
    let out = tempfile::tempdir()?;
    let file = out.path().join("pasted.bin");
    // 2 KiB every ~50 ms: several seconds in all, never 2 s without a read.
    let live = Live::start(&format!(
        "stty raw -echo; printf 'ready\\n'; n=0; \
         while [ $n -lt {} ]; do dd bs=2048 count=1 iflag=fullblock >> {} 2>/dev/null; \
         sleep 0.05; n=$((n+1)); done",
        SIZE / 2048,
        file.display()
    ))?;
    live.wait_text("ready")?;
    let bytes = pattern(SIZE, 7);
    let started = Instant::now();
    let receipt = live.send(&uuid::Uuid::new_v4().to_string(), &bytes)?;
    assert_eq!(receipt["delivery"], "written", "{receipt}");
    assert_eq!(receipt["written_bytes"], SIZE);
    assert!(
        started.elapsed() > Duration::from_secs(3),
        "the reader was not slow: {:?}",
        started.elapsed()
    );
    live.wait_exit()?;
    assert!(std::fs::read(&file)? == bytes, "stored input differs");
    Ok(())
}

#[test]
fn a_reader_that_stops_leaves_a_partial_paste_two_seconds_later() -> Result<()> {
    const SIZE: usize = 300 * 1024;
    let live =
        Live::start("stty raw -echo; printf 'ready\\n'; head -c 20480 > /dev/null; sleep 30")?;
    live.wait_text("ready")?;
    let started = Instant::now();
    let receipt = live.send(&uuid::Uuid::new_v4().to_string(), &pattern(SIZE, 3))?;
    let took = started.elapsed();
    assert_eq!(receipt["delivery"], "partial", "{receipt}");
    let written = receipt["written_bytes"].as_u64().unwrap();
    assert!((20480..SIZE as u64).contains(&written), "{receipt}");
    assert!(
        took >= Duration::from_millis(1900) && took < Duration::from_secs(5),
        "settled after {took:?}"
    );
    Ok(())
}

#[test]
fn inputs_sent_back_to_back_arrive_in_order() -> Result<()> {
    const FIRST: usize = 200 * 1024;
    const SECOND: usize = 16;
    let out = tempfile::tempdir()?;
    let file = out.path().join("ordered.bin");
    // The reader starts late, so the first input is still pending when the
    // second arrives.
    let live = Live::start(&format!(
        "stty raw -echo; printf 'ready\\n'; sleep 0.6; head -c {} > {}",
        FIRST + SECOND,
        file.display()
    ))?;
    live.wait_text("ready")?;
    let (first, second) = (pattern(FIRST, 0), pattern(SECOND, 7));
    std::thread::scope(|scope| -> Result<()> {
        let one = scope.spawn(|| live.send(&uuid::Uuid::new_v4().to_string(), &first));
        std::thread::sleep(Duration::from_millis(200));
        let two = live.send(&uuid::Uuid::new_v4().to_string(), &second)?;
        assert_eq!(two["delivery"], "written");
        assert_eq!(one.join().unwrap()?["delivery"], "written");
        Ok(())
    })?;
    live.wait_exit()?;
    assert!(
        std::fs::read(&file)? == [first, second].concat(),
        "order broken"
    );
    Ok(())
}

impl Live {
    /// The program's root status record, as the worker saved it.
    fn status(&self) -> Result<Value> {
        let view = self.view()?;
        Ok(view
            .last_process
            .map_or(Value::Null, |runtime| runtime["status"][""].clone()))
    }

    fn wait_state(&self, state: &str) -> Result<Value> {
        wait(|| Ok(self.status()?["state"] == state))
            .with_context(|| format!("status never became {state}"))?;
        self.status()
    }
}

#[test]
fn the_title_a_program_sets_is_saved_with_the_session() -> Result<()> {
    let live = Live::start(r"printf '\033]2;Fix the tests\007'; echo titled; sleep 30")?;
    live.wait_text("titled")?;
    wait(|| {
        Ok(live
            .view()?
            .last_process
            .is_some_and(|runtime| runtime["title"] == "Fix the tests"))
    })
    .context("title never saved")
}

#[test]
fn a_reporting_agent_is_answered_and_its_status_saved() -> Result<()> {
    let agent = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/fake-agent.sh");
    let live = Live::start(&format!("{agent} 0.4"))?;
    live.wait_text("status: supported")?;
    let working = live.wait_state("working")?;
    assert_eq!(working["progress"], 30);
    assert_eq!(working["app"], "fake-agent");
    let blocked = live.wait_state("blocked")?;
    assert_eq!(blocked["kind"], "permission");
    assert_eq!(blocked["msg"], "Run the test suite?");
    // The progress of the earlier report does not carry over.
    assert!(live.wait_state("working")?.get("progress").is_none());
    live.wait_exit()?;
    // Done outlives the program that reported it.
    let done = live.status()?;
    assert_eq!(done["state"], "done");
    assert_eq!(done["msg"], "Wrote 3 files");
    assert!(done["at"].as_u64().is_some());
    Ok(())
}

#[test]
fn a_live_status_ends_with_its_program_without_a_prompt() -> Result<()> {
    // Job control gives the reporting program its own process group, as an
    // interactive shell would. Nothing marks a prompt when it exits.
    let live = Live::start(
        r#"set -m; sh -c "printf '\033]7501;state=working\007'; sleep 0.3"; printf 'back\n'; sleep 5"#,
    )?;
    live.wait_state("working")?;
    live.wait_text("back")?;
    wait(|| Ok(live.status()?.is_null()))?;
    assert_eq!(live.view()?.last_process.unwrap()["phase"], "running");
    Ok(())
}

#[test]
fn one_program_ending_leaves_another_programs_status() -> Result<()> {
    let live = Live::start(concat!(
        "set -m; ",
        r#"sh -c "printf '\033]7501;state=working:id=a\007'; sleep 0.6"; "#,
        r#"sh -c "printf '\033]7501;state=working:id=b\007'; printf 'second\n'; sleep 30""#,
    ))?;
    let record = |id: &str| -> Result<Value> {
        Ok(live
            .view()?
            .last_process
            .map_or(Value::Null, |runtime| runtime["status"][id].clone()))
    };
    live.wait_text("second")?;
    wait(|| Ok(record("a")?.is_null() && record("b")?["state"] == "working"))
        .context("the first program's status should end with it, the second's stay")?;
    // The second program is still running, so its status holds.
    std::thread::sleep(Duration::from_millis(1200));
    assert_eq!(record("b")?["state"], "working");
    Ok(())
}

#[test]
fn a_status_ends_when_its_program_exits_before_the_worker_reads_it() -> Result<()> {
    // The report and the exit can land before the worker looks at the
    // terminal; the program was seen in front earlier, so it is credited.
    let live = Live::start(concat!(
        "set -m; ",
        r#"sh -c "printf 'start\n'; sleep 0.4; printf '\033]7501;state=working\007'"; "#,
        // `read` waits in the shell itself, so the shell stays in front.
        "printf 'back\\n'; read wait",
    ))?;
    live.wait_text("back")?;
    // The report may be saved after `back` shows (saves are paced) or never
    // (when the worker reads it after the exit). Either way it is gone once
    // a reporter check has run.
    std::thread::sleep(Duration::from_millis(1500));
    assert!(
        live.status()?.is_null(),
        "status stayed after its program exited"
    );
    Ok(())
}

#[test]
fn the_last_of_a_burst_of_reports_is_saved() -> Result<()> {
    // Paced saving must still land the final report while the program runs.
    let live = Live::start(
        r#"i=0; while [ $i -le 100 ]; do printf '\033]7501;state=working:progress=%d\007' $i; i=$((i+1)); done; printf 'sent\n'; sleep 5"#,
    )?;
    live.wait_text("sent")?;
    wait(|| Ok(live.status()?["progress"] == 100))?;
    Ok(())
}

#[test]
fn a_silent_control_client_does_not_stop_output_from_being_committed() -> Result<()> {
    let live = Live::start(
        "printf 'ready\\n'; sleep 0.3; printf 'later\\n'; sleep 0.3; printf 'last\\n'; sleep 5",
    )?;
    live.wait_text("ready")?;
    let before = live.view()?.committed_sequence;
    // Connected, nothing sent: held for longer than the 250 ms frame timeout
    // would let a single-threaded worker go on.
    let _silent: Vec<_> = (0..4)
        .map(|_| std::os::unix::net::UnixStream::connect(live.directory.join("worker.sock")))
        .collect::<std::io::Result<_>>()?;
    live.wait_text("last")?;
    assert!(live.view()?.committed_sequence > before);
    // Other clients are answered while the silent ones are still open.
    assert_eq!(
        protocol::request(&live.directory, Request::Status)?["connected"],
        true
    );
    Ok(())
}

#[test]
fn a_burst_is_committed_complete_and_in_order() -> Result<()> {
    use limora_core::storage::Store;
    use limora_core::terminal::Event;
    const LINES: usize = 60_000;
    let live = Live::start(&format!("seq 1 {LINES}; echo end-marker; sleep 5"))?;
    live.wait_text("end-marker")?;
    let mut store = Store::open(&live.directory.join("session.db"), false)?;
    let (mut after, mut bytes) = (0, Vec::new());
    loop {
        let updates = store.updates(after)?;
        if updates.events.is_empty() {
            break;
        }
        for event in updates.events {
            assert_eq!(event.sequence, after + 1, "sequence gap");
            after = event.sequence;
            if let Event::Output(chunk) = event.event {
                bytes.extend(chunk);
            }
        }
    }
    let mut expected = String::new();
    for line in 1..=LINES {
        expected.push_str(&format!("{line}\r\n"));
    }
    expected.push_str("end-marker\r\n");
    common::same_output(&bytes, expected.as_bytes())
}
