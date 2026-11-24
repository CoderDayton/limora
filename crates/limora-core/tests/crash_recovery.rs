//! Subprocess tests use forced termination: Drop and normal SQLite shutdown
//! cannot make a broken persistence path appear to work.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use anyhow::{Context, Result};
use limora_core::session::Session;
use limora_core::terminal::{Event, Size};
use rusqlite::{Connection, params};
use tempfile::tempdir;

struct Process(Child);

impl Process {
    fn kill(&mut self) -> Result<()> {
        self.0.kill()?;
        self.0.wait()?;
        Ok(())
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn wait_for_line(process: &mut Process, prefix: &'static str) -> Result<String> {
    let stdout = process.0.stdout.take().context("missing child stdout")?;
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let result = BufReader::new(stdout).lines().find_map(|line| match line {
            Ok(line) if line.starts_with(prefix) => Some(Ok(line)),
            Ok(_) => None,
            Err(error) => Some(Err(error)),
        });
        let _ = sender.send(result);
    });
    receiver
        .recv_timeout(Duration::from_secs(20))?
        .context("child exited before reaching the crash boundary")?
        .map_err(Into::into)
}

#[test]
fn acknowledged_output_survives_kill_without_clean_shutdown() -> Result<()> {
    let directory = tempdir()?;
    let path = directory.path().join("session.db");
    drop(Session::create(&path, Size::new(20, 4)?)?);
    let mut process = Process(
        Command::new(env!("CARGO_BIN_EXE_lc"))
            .args(["recording", "record"])
            .arg(&path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()?,
    );
    process
        .0
        .stdin
        .as_mut()
        .unwrap()
        .write_all(b"durable \xf0\x9f")?;
    process.0.stdin.as_mut().unwrap().flush()?;
    let receipt: serde_json::Value = serde_json::from_str(&wait_for_line(&mut process, "{")?)?;
    process.kill()?;

    let mut recovered = Session::open(&path)?;
    assert_eq!(
        recovered.sequence(),
        receipt["committed_sequence"].as_i64().unwrap()
    );
    recovered.append(Event::Output(b"\x99\x82".to_vec()))?;
    assert!(recovered.view()?.terminal.text.contains("durable 🙂"));
    recovered.verify()?;
    Ok(())
}

#[test]
fn interrupted_event_and_snapshot_transactions_are_not_published() -> Result<()> {
    for boundary in [
        "uncommitted_event",
        "uncommitted_snapshot",
        "committed_snapshot",
    ] {
        let directory = tempdir()?;
        let path = directory.path().join("session.db");
        let mut original = Session::create(&path, Size::new(20, 4)?)?;
        original.append(Event::Output(b"keep this".to_vec()))?;
        let before = original.view()?;
        drop(original);
        let mut process = fixture(&path, boundary)?;
        wait_for_line(&mut process, "CRASH_BOUNDARY")?;
        process.kill()?;

        let mut recovered = Session::open_read_only(&path)?;
        assert_eq!(recovered.view()?, before, "boundary: {boundary}");
        recovered.verify()?;
    }
    Ok(())
}

fn fixture(path: &Path, boundary: &str) -> Result<Process> {
    Ok(Process(
        Command::new(std::env::current_exe()?)
            .args([
                "--ignored",
                "--exact",
                "crash_writer_fixture",
                "--nocapture",
            ])
            .env("LIMORA_TEST_DATABASE", path)
            .env("LIMORA_TEST_BOUNDARY", boundary)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()?,
    ))
}

#[test]
#[ignore = "subprocess fixture, exercised by interrupted_event_and_snapshot_transactions_are_not_published"]
fn crash_writer_fixture() -> Result<()> {
    let path = std::env::var_os("LIMORA_TEST_DATABASE").context("fixture requires a database")?;
    let boundary = std::env::var("LIMORA_TEST_BOUNDARY")?;
    if boundary == "committed_snapshot" {
        let mut session = Session::open(Path::new(&path))?;
        session.checkpoint()?;
        block_at_boundary()?;
    } else {
        let connection = Connection::open(path)?;
        connection.execute_batch("PRAGMA cache_size = 1; BEGIN IMMEDIATE;")?;
        if boundary == "uncommitted_event" {
            connection.execute(
                "INSERT INTO events VALUES (2, 'output', ?1, zeroblob(32))",
                [vec![b'x'; 64 * 1024]],
            )?;
            connection.execute("UPDATE session SET sequence = 2", [])?;
        } else {
            connection.execute(
                "INSERT INTO snapshots VALUES (1, ?1, ?2)",
                params![vec![0_u8; 64 * 1024], vec![0_u8; 32]],
            )?;
        }
        block_at_boundary()?;
    }
    anyhow::bail!("fixture should have been killed")
}

fn block_at_boundary() -> Result<()> {
    println!("CRASH_BOUNDARY");
    std::io::stdout().flush()?;
    let mut byte = [0];
    std::io::stdin().read_exact(&mut byte)?;
    Ok(())
}
