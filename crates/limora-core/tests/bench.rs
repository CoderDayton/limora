//! Throughput, latency and memory of the worker/coordinator pipeline.
//!
//! Run: `cargo test --release -p limora-core --test bench -- --ignored --nocapture`
//! Everything lives in a private tempdir; one line per metric goes to stdout.

#![cfg(target_os = "linux")]

use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, mpsc};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use limora_core::core::{
    coordinator::{
        self,
        wire::{self, Packet, Request},
    },
    worker::protocol::{self, Request as WorkerRequest},
};
use limora_core::terminal::{Event, Size};
use serde_json::Value;

const IDLE_SESSIONS: usize = 32;
const VIEWERS_PER_SESSION: usize = 2;
const STALLED_VIEWERS: usize = 16;
const BURST_BYTES: usize = 32 * 1024 * 1024;
const MARKER: &[u8] = b"BURST-END";
const DEADLINE: Duration = Duration::from_secs(300);
const ECHO_SAMPLES: usize = 200;

/// The benches measure latency, so they must not run side by side.
static SERIAL: Mutex<()> = Mutex::new(());

struct Harness {
    root: tempfile::TempDir,
    core: Child,
}

impl Harness {
    fn new() -> Result<Self> {
        let root = tempfile::tempdir()?;
        std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700))?;
        let mut command = Command::new(env!("CARGO_BIN_EXE_lc"));
        command
            .args(["serve", "--root"])
            .arg(root.path())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit());
        // Bench-only: run the coordinator (and so its workers) with fewer glibc arenas.
        if let Ok(arenas) = std::env::var("BENCH_MALLOC_ARENA_MAX") {
            command.env("MALLOC_ARENA_MAX", arenas);
        }
        let core = command.spawn()?;
        let harness = Self { root, core };
        let deadline = Instant::now() + Duration::from_secs(10);
        while coordinator::request(harness.root.path(), Request::List).is_err() {
            ensure!(Instant::now() < deadline, "coordinator did not start");
            std::thread::sleep(Duration::from_millis(15));
        }
        Ok(harness)
    }

    fn start(&self, script: &str) -> Result<Value> {
        coordinator::request(
            self.root.path(),
            Request::Start {
                request_id: uuid::Uuid::new_v4().to_string(),
                cwd: self.root.path().to_str().unwrap().into(),
                size: Size::new(120, 30)?,
                command: vec!["/bin/sh".into(), "-c".into(), script.into()],
                typed: None,
            },
        )
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        if let Ok(entries) = std::fs::read_dir(self.root.path()) {
            for entry in entries.flatten() {
                if entry.path().is_dir() {
                    let _ = protocol::request(&entry.path(), WorkerRequest::Terminate);
                }
            }
        }
        let deadline = Instant::now() + Duration::from_secs(20);
        if let Ok(entries) = std::fs::read_dir(self.root.path()) {
            for entry in entries.flatten() {
                while entry.path().join("worker.sock").exists() && Instant::now() < deadline {
                    std::thread::sleep(Duration::from_millis(15));
                }
            }
        }
        let _ = self.core.kill();
        let _ = self.core.wait();
    }
}

fn attach(root: &Path, session: &str, control: bool) -> Result<UnixStream> {
    coordinator::connect(
        root,
        Request::Attach {
            session: session.into(),
            cursor: None,
            control,
            previous_token: None,
        },
    )
}

/// Read until `Ready`; the controller token, if the stream carries one.
fn until_ready(stream: &mut UnixStream) -> Result<Option<String>> {
    let mut token = None;
    loop {
        match wire::read::<Packet>(stream, false)? {
            Packet::Begin { token: value, .. } => token = value,
            Packet::Ready => return Ok(token),
            Packet::Error { message } => anyhow::bail!("attach failed: {message}"),
            _ => {}
        }
    }
}

fn status_kib(pid: u32, field: &str) -> Result<u64> {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status"))?;
    status
        .lines()
        .find_map(|line| line.strip_prefix(field))
        .and_then(|rest| rest.split_whitespace().next())
        .and_then(|kib| kib.parse().ok())
        .context("status field")
}

fn rss_kib(pid: u32) -> Result<u64> {
    status_kib(pid, "VmRSS:")
}

fn median_max(samples: &mut [Duration]) -> (Duration, Duration) {
    samples.sort();
    (
        samples.get(samples.len() / 2).copied().unwrap_or_default(),
        samples.last().copied().unwrap_or_default(),
    )
}

fn ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

#[test]
#[ignore = "benchmark; run explicitly"]
fn pipeline() -> Result<()> {
    let _serial = SERIAL
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let harness = Harness::new()?;
    let root = harness.root.path().to_owned();
    let core_pid = harness.core.id();

    let mut idle = Vec::new();
    for _ in 0..IDLE_SESSIONS {
        idle.push(harness.start("stty -echo; IFS= read -r stop")?);
    }
    std::thread::sleep(Duration::from_millis(500));
    let ids: Vec<String> = idle
        .iter()
        .map(|s| s["session_id"].as_str().unwrap().to_owned())
        .collect();
    println!(
        "coordinator_rss state=idle_{IDLE_SESSIONS}_sessions kib={}",
        rss_kib(core_pid)?
    );
    println!(
        "worker_rss state=idle kib={}",
        rss_kib(idle[0]["worker_pid"].as_u64().unwrap() as u32)?
    );

    // Attach latency: all viewers connect at once.
    let mut jobs = Vec::new();
    for id in &ids {
        for _ in 0..VIEWERS_PER_SESSION {
            jobs.push(id.as_str());
        }
    }
    let barrier = std::sync::Barrier::new(jobs.len());
    let results: Vec<Result<(Duration, UnixStream)>> = std::thread::scope(|scope| {
        let handles: Vec<_> = jobs
            .iter()
            .map(|id| {
                let (root, barrier) = (&root, &barrier);
                scope.spawn(move || {
                    barrier.wait();
                    let begun = Instant::now();
                    let mut stream = attach(root, id, false)?;
                    until_ready(&mut stream)?;
                    Ok((begun.elapsed(), stream))
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    let mut times = Vec::new();
    let mut viewers = Vec::new();
    for result in results {
        let (elapsed, stream) = result?;
        times.push(elapsed);
        viewers.push(stream);
    }
    let (median, max) = median_max(&mut times);
    println!(
        "attach_latency viewers={} median_ms={:.1} max_ms={:.1}",
        viewers.len(),
        ms(median),
        ms(max)
    );
    println!(
        "coordinator_rss state=idle_{IDLE_SESSIONS}_sessions_{}_viewers kib={}",
        viewers.len(),
        rss_kib(core_pid)?
    );

    // Burst session: 32 MiB of 64-byte lines after "go".
    let line = "x".repeat(62);
    let script = format!(
        "stty -echo; printf 'ready\\n'; IFS= read -r go; yes '{line}' | head -c {BURST_BYTES}; \
         printf '\\nBURST-%s\\n' END; IFS= read -r stop"
    );
    let burst = harness.start(&script)?;
    let burst_id = burst["session_id"].as_str().unwrap().to_owned();
    let burst_worker = burst["worker_pid"].as_u64().unwrap() as u32;
    let mut reader = attach(&root, &burst_id, true)?;
    let token = until_ready(&mut reader)?.context("controller token")?;
    let stalled: Vec<UnixStream> = (0..STALLED_VIEWERS)
        .map(|_| attach(&root, &burst_id, false))
        .collect::<Result<_>>()?;
    // Wait for the prompt line so "go" is not lost to startup.
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let status = coordinator::request(
            &root,
            Request::Control {
                session: burst_id.clone(),
                token: None,
                request: WorkerRequest::Status,
            },
        )?;
        if status["committed_sequence"].as_i64().unwrap_or(0) > 0 {
            break;
        }
        ensure!(Instant::now() < deadline, "burst session never started");
        std::thread::sleep(Duration::from_millis(20));
    }
    std::thread::sleep(Duration::from_millis(200));

    let done = AtomicBool::new(false);
    let (latencies, failures, bytes, first_seq, last_seq, elapsed) =
        std::thread::scope(|scope| -> Result<_> {
            let probe = scope.spawn(|| {
                let mut samples = Vec::new();
                let mut failures = 0_u32;
                while !done.load(Ordering::Relaxed) {
                    let begun = Instant::now();
                    let result = coordinator::request(
                        &root,
                        Request::Control {
                            session: burst_id.clone(),
                            token: None,
                            request: WorkerRequest::Status,
                        },
                    );
                    match result {
                        Ok(_) => samples.push(begun.elapsed()),
                        Err(_) => failures += 1,
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
                (samples, failures)
            });
            let outcome = (|| -> Result<_> {
                let begun = Instant::now();
                let receipt = coordinator::request(
                    &root,
                    Request::Control {
                        session: burst_id.clone(),
                        token: Some(token.clone()),
                        request: WorkerRequest::Input {
                            id: uuid::Uuid::new_v4().to_string(),
                            bytes: b"go\n".to_vec(),
                        },
                    },
                )?;
                ensure!(receipt["delivery"] == "written", "go was not written");
                let mut tail: Vec<u8> = Vec::new();
                let (mut bytes, mut first) = (0_usize, None);
                let mut last;
                loop {
                    ensure!(begun.elapsed() < DEADLINE, "burst did not finish");
                    if let Packet::Event { event } = wire::read::<Packet>(&mut reader, false)? {
                        first.get_or_insert(event.sequence);
                        last = event.sequence;
                        if let Event::Output(chunk) = event.event {
                            bytes += chunk.len();
                            tail.extend_from_slice(&chunk);
                            if tail.windows(MARKER.len()).any(|w| w == MARKER) {
                                return Ok((bytes, first.unwrap_or(0), last, begun.elapsed()));
                            }
                            let keep = tail.len().saturating_sub(MARKER.len());
                            tail.drain(..keep);
                        }
                    }
                }
            })();
            done.store(true, Ordering::Relaxed);
            let (samples, failures) = probe.join().unwrap();
            let (bytes, first, last, elapsed) = outcome?;
            Ok((samples, failures, bytes, first, last, elapsed))
        })?;
    let mib = bytes as f64 / (1024.0 * 1024.0);
    println!(
        "burst_throughput mib={mib:.1} secs={:.2} mib_per_s={:.1} committed_events={}",
        elapsed.as_secs_f64(),
        mib / elapsed.as_secs_f64(),
        last_seq - first_seq + 1
    );
    let mut latencies = latencies;
    let samples = latencies.len();
    let (median, max) = median_max(&mut latencies);
    println!(
        "control_latency_under_burst requests={samples} failures={failures} median_ms={:.1} max_ms={:.1}",
        ms(median),
        ms(max)
    );
    println!(
        "coordinator_rss state=after_burst_{STALLED_VIEWERS}_stalled_viewers kib={}",
        rss_kib(core_pid)?
    );
    println!(
        "worker_rss state=after_burst kib={}",
        rss_kib(burst_worker)?
    );
    println!(
        "coordinator_hwm state=after_burst kib={}",
        status_kib(core_pid, "VmHWM:")?
    );
    // Every viewer gone: what the coordinator still holds is retention, not use.
    drop(reader);
    drop(stalled);
    drop(viewers);
    std::thread::sleep(Duration::from_secs(5));
    println!(
        "coordinator_rss state=after_burst_all_viewers_gone_5s kib={}",
        rss_kib(core_pid)?
    );
    Ok(())
}

fn percentile(sorted: &[Duration], fraction: f64) -> Duration {
    let index = ((sorted.len() as f64 * fraction).ceil() as usize).clamp(1, sorted.len());
    sorted[index - 1]
}

fn print_latency(name: &str, samples: &mut [Duration]) {
    samples.sort();
    println!(
        "{name} samples={} median_ms={:.2} p95_ms={:.2} max_ms={:.2}",
        samples.len(),
        ms(samples[samples.len() / 2]),
        ms(percentile(samples, 0.95)),
        ms(samples[samples.len() - 1])
    );
}

/// One keystroke at a time into a raw-mode `cat`, timed from sending the
/// input request to the controlling viewer receiving the event with the echo.
#[test]
#[ignore = "benchmark; run explicitly"]
fn echo_latency() -> Result<()> {
    let _serial = SERIAL
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let harness = Harness::new()?;
    let root = harness.root.path().to_owned();
    let started = harness.start("stty raw -echo; printf 'ready\\n'; exec cat")?;
    let id = started["session_id"].as_str().unwrap().to_owned();
    let mut stream = attach(&root, &id, true)?;
    let token = until_ready(&mut stream)?.context("controller token")?;
    let (sender, events) = mpsc::channel::<(Instant, Vec<u8>)>();
    // Stamps each output event the moment this side reads it.
    std::thread::spawn(move || {
        while let Ok(packet) = wire::read::<Packet>(&mut stream, false) {
            if let Packet::Event { event } = packet
                && let Event::Output(bytes) = event.event
                && sender.send((Instant::now(), bytes)).is_err()
            {
                return;
            }
        }
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut seen = Vec::new();
    while !seen.windows(5).any(|w| w == b"ready") {
        ensure!(Instant::now() < deadline, "session never became ready");
        if let Ok((_, bytes)) = events.recv_timeout(Duration::from_millis(50)) {
            seen.extend(bytes);
        }
    }
    std::thread::sleep(Duration::from_millis(200));
    while events.try_recv().is_ok() {}

    let mut state = Instant::now().elapsed().as_nanos() as u64 | 1;
    let mut random = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let (mut echoes, mut receipts) = (Vec::new(), Vec::new());
    for index in 0..ECHO_SAMPLES {
        // About 30 ms apart, at a random phase against the coordinator's timers.
        std::thread::sleep(Duration::from_micros(25_000 + random() % 10_000));
        while events.try_recv().is_ok() {}
        let byte = b'a' + (index % 26) as u8;
        let begun = Instant::now();
        let receipt = coordinator::request(
            &root,
            Request::Control {
                session: id.clone(),
                token: Some(token.clone()),
                request: WorkerRequest::Input {
                    id: uuid::Uuid::new_v4().to_string(),
                    bytes: vec![byte],
                },
            },
        )?;
        receipts.push(begun.elapsed());
        ensure!(receipt["delivery"] == "written", "input was not written");
        loop {
            let left = Duration::from_secs(5).saturating_sub(begun.elapsed());
            let (at, bytes) = events
                .recv_timeout(left)
                .context("the echo never reached the viewer")?;
            if bytes.contains(&byte) {
                echoes.push(at.saturating_duration_since(begun));
                break;
            }
        }
    }
    print_latency("echo_latency", &mut echoes);
    print_latency("input_receipt_latency", &mut receipts);
    Ok(())
}
