//! `Engine::compress` leaves terminal state alone, and engine memory attribution.
//!
//! Attribution (ignored): `cargo test --release -p limora-core --test memory -- --ignored --nocapture --test-threads=1`

#![cfg(all(target_os = "linux", target_env = "gnu"))]

use std::time::Instant;

use anyhow::Result;
use limora_core::terminal::{Engine, Event, Size};

const BURST_BYTES: usize = 32 * 1024 * 1024;

fn rss_kib() -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    status
        .lines()
        .find_map(|l| l.strip_prefix("VmRSS:"))
        .and_then(|r| r.split_whitespace().next())
        .and_then(|k| k.parse().ok())
        .unwrap()
}

fn trim() -> u64 {
    // SAFETY: malloc_trim has no preconditions.
    unsafe { nix::libc::malloc_trim(0) };
    rss_kib()
}

/// 64-byte lines as a PTY delivers them (`\r\n`), in events of at most 64 KiB.
fn burst(total: usize) -> Vec<Event> {
    let line = format!("{}\r\n", "x".repeat(62));
    let per = 65_536 / line.len();
    let chunk = line.repeat(per).into_bytes();
    (0..total / chunk.len())
        .map(|_| Event::Output(chunk.clone()))
        .collect()
}

/// SGR, wrapped lines, a resize, scroll region, tab stops, alternate screen.
fn varied(round: usize) -> Vec<Event> {
    let out = |s: String| Event::Output(s.into_bytes());
    let mut events = vec![
        out(format!(
            "\x1b[1;31mred {round}\x1b[0m \x1b[38;2;1;2;3mrgb\x1b[0m \x1b[4mul\x1b[0m\r\n"
        )),
        out("w".repeat(200) + "\r\n"),
        out("\x1b[2;5r\x1b[3g\x1b[1;9H\x1bH\x1b[1;17H\x1bH\x1b[r".into()),
        out("\x1b[?1049h\x1b[2J\x1b[Halt screen\x1b[?1049l".into()),
        out("\x1b]2;title\x07\x1b[?25l\x1b[?25h".into()),
    ];
    events.push(Event::Resize(
        Size::new(40 + (round % 3) as u16 * 7, 6).unwrap(),
    ));
    events.push(out("after resize ".repeat(12) + "\r\n"));
    events
}

fn states(engine: &Engine) -> Result<(String, Vec<u8>)> {
    Ok((format!("{:?}", engine.view()?), engine.comparison_state()?))
}

#[test]
#[ignore = "memory experiment; run explicitly"]
fn attribution() -> Result<()> {
    let events = burst(BURST_BYTES);
    println!("rss state=start kib={}", rss_kib());
    let mut engine = Engine::new(Size::new(30, 6)?)?;
    println!("rss state=engine_new kib={}", rss_kib());
    let begun = Instant::now();
    for event in &events {
        engine.apply(event)?;
    }
    println!("apply secs={:.2}", begun.elapsed().as_secs_f64());
    drop(events);
    let after = rss_kib();
    println!("rss state=after_burst kib={after}");
    println!("rss state=after_burst_trim kib={}", trim());
    let rows = {
        let view = engine.view()?;
        view.text.len()
    };
    println!("view_text_len={rows}");
    let snapshot = engine.snapshot()?;
    println!("snapshot_bytes={}", snapshot.len());
    for full in [false, true] {
        let mut steps = 0;
        let begun = Instant::now();
        loop {
            steps += 1;
            let r = engine.compress(full)?;
            if full || format!("{r:?}") != "Pending" || steps > 1_000_000 {
                println!("compress full={full} result={r:?} steps={steps}");
                break;
            }
        }
        println!("compress ms={:.1}", begun.elapsed().as_secs_f64() * 1e3);
        println!("rss state=after_compress full={full} kib={}", rss_kib());
        println!("rss state=after_compress_trim full={full} kib={}", trim());
    }
    let begun = Instant::now();
    let snapshot2 = engine.snapshot()?;
    println!(
        "snapshot_after_compress ms={:.1} equal={}",
        begun.elapsed().as_secs_f64() * 1e3,
        snapshot2 == snapshot
    );
    println!("rss state=after_snapshot kib={}", rss_kib());
    println!("rss state=after_snapshot_trim kib={}", trim());
    let begun = Instant::now();
    let _ = engine.comparison_state()?;
    println!(
        "comparison_state ms={:.1}",
        begun.elapsed().as_secs_f64() * 1e3
    );
    println!("rss state=after_comparison kib={}", rss_kib());
    println!("rss state=after_comparison_trim kib={}", trim());
    drop(snapshot);
    drop(snapshot2);
    drop(engine);
    println!("rss state=after_drop kib={}", rss_kib());
    println!("rss state=after_drop_trim kib={}", trim());
    Ok(())
}

/// The worker's owner path without threads: SQLite journal plus engine.
#[test]
#[ignore = "memory experiment; run explicitly"]
fn session_attribution() -> Result<()> {
    let events = burst(BURST_BYTES);
    let dir = tempfile::tempdir()?;
    let base = rss_kib();
    let mut session =
        limora_core::session::Session::create(&dir.path().join("s.db"), Size::new(30, 6)?)?;
    let begun = Instant::now();
    for event in &events {
        session.append(event.clone())?;
    }
    println!("session apply secs={:.2}", begun.elapsed().as_secs_f64());
    drop(events);
    println!("rss base_with_events={base} after_burst={}", rss_kib());
    println!("rss after_burst_trim={}", trim());
    drop(session);
    println!("rss after_drop={}", rss_kib());
    println!("rss after_drop_trim={}", trim());
    Ok(())
}

/// Pseudo-random printable 62-column lines: a poorly compressible stream.
fn noisy(total: usize) -> Vec<Event> {
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    let mut out = Vec::new();
    let mut chunk = Vec::new();
    while out.len() * 65_000 < total {
        chunk.clear();
        while chunk.len() + 64 <= 65_536 {
            for _ in 0..62 {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                chunk.push(b'!' + (state % 94) as u8);
            }
            chunk.extend_from_slice(b"\r\n");
        }
        out.push(Event::Output(chunk.clone()));
    }
    out
}

#[test]
#[ignore = "memory experiment; run explicitly"]
fn noisy_attribution() -> Result<()> {
    let events = noisy(BURST_BYTES);
    let base = trim();
    let mut engine = Engine::new(Size::new(30, 6)?)?;
    for event in &events {
        engine.apply(event)?;
    }
    println!(
        "noisy base={base} after_burst={} trim={}",
        rss_kib(),
        trim()
    );
    let begun = Instant::now();
    engine.compress(true)?;
    println!(
        "noisy compress ms={:.1}",
        begun.elapsed().as_secs_f64() * 1e3
    );
    println!("noisy after_compress={} trim={}", rss_kib(), trim());
    Ok(())
}

/// Cost of one `Full` pass over the whole burst, and of periodic passes.
#[test]
#[ignore = "memory experiment; run explicitly"]
fn compress_cost() -> Result<()> {
    let events = burst(BURST_BYTES);
    let mut full = Engine::new(Size::new(30, 6)?)?;
    for event in &events {
        full.apply(event)?;
    }
    let begun = Instant::now();
    let result = full.compress(true)?;
    println!(
        "full_first result={result:?} ms={:.1} rss={}",
        begun.elapsed().as_secs_f64() * 1e3,
        rss_kib()
    );
    let mut periodic = Engine::new(Size::new(30, 6)?)?;
    let mut worst = 0.0_f64;
    let (mut total, mut passes) = (0.0_f64, 0);
    for (i, event) in events.iter().enumerate() {
        periodic.apply(event)?;
        if i % 64 == 63 {
            // 64 events is about 4 MiB.
            let begun = Instant::now();
            periodic.compress(true)?;
            let ms = begun.elapsed().as_secs_f64() * 1e3;
            worst = worst.max(ms);
            total += ms;
            passes += 1;
        }
    }
    println!(
        "periodic_4mib passes={passes} worst_ms={worst:.2} total_ms={total:.1} rss={}",
        rss_kib()
    );
    Ok(())
}

#[test]
#[ignore = "memory experiment; run explicitly"]
fn trim_without_compress() -> Result<()> {
    let events = burst(BURST_BYTES);
    let mut engine = Engine::new(Size::new(30, 6)?)?;
    for event in &events {
        engine.apply(event)?;
    }
    drop(events);
    println!("rss state=after_burst kib={}", rss_kib());
    println!("rss state=after_burst_trim kib={}", trim());
    let begun = Instant::now();
    let snapshot = engine.snapshot()?;
    println!(
        "snapshot ms={:.1} bytes={}",
        begun.elapsed().as_secs_f64() * 1e3,
        snapshot.len()
    );
    println!("rss state=after_snapshot kib={}", rss_kib());
    drop(snapshot);
    println!("rss state=after_snapshot_trim kib={}", trim());
    drop(engine);
    println!("rss state=after_drop kib={}", rss_kib());
    println!("rss state=after_drop_trim kib={}", trim());
    Ok(())
}

#[test]
fn compress_keeps_state() -> Result<()> {
    let mut live = Engine::new(Size::new(30, 6)?)?;
    let mut reference = Engine::new(Size::new(30, 6)?)?;
    let mut script = burst(4 * 1024 * 1024);
    for round in 0..6 {
        script.extend(varied(round));
        script.extend(burst(512 * 1024));
    }
    for (i, event) in script.iter().enumerate() {
        live.apply(event)?;
        reference.apply(event)?;
        if i % 7 == 0 {
            live.compress(i % 2 == 0)?;
            assert_eq!(states(&live)?, states(&reference)?, "event {i}");
        }
    }
    live.compress(true)?;
    assert_eq!(states(&live)?, states(&reference)?);
    let mut restored = Engine::restore(&live.snapshot()?)?;
    assert_eq!(states(&restored)?, states(&live)?);
    for round in 10..14 {
        for event in varied(round).iter().chain(&burst(256 * 1024)) {
            live.apply(event)?;
            reference.apply(event)?;
            restored.apply(event)?;
        }
        live.compress(true)?;
        assert_eq!(states(&live)?, states(&reference)?);
        assert_eq!(states(&restored)?, states(&live)?);
    }
    Ok(())
}

/// What the desktop does per frame: capture the viewport, then a link probe
/// and the scrollbar query behind wheel scrolling.
fn frame_reads(
    engine: &Engine,
    surface: &mut limora_core::terminal::surface::Surface,
) -> Result<f64> {
    let begun = Instant::now();
    surface.capture(engine)?;
    let mut buffer = Vec::new();
    for row in 0..engine.size()?.rows {
        let _ = engine.hyperlink_at(3, row, &mut buffer);
    }
    let _ = engine.can_scroll(-1);
    let _ = engine.can_scroll(1);
    let _ = engine.title();
    Ok(begun.elapsed().as_secs_f64() * 1e3)
}

fn replica_run(label: &str, events: &[Event], scrollback: Option<usize>) -> Result<()> {
    use limora_core::terminal::surface::Surface;
    let mut engine = Engine::new(Size::new(130, 40)?)?;
    engine.watch();
    engine.set_scrollback_lines(scrollback)?;
    let mut surface = Surface::new()?;
    // Frames are drawn while output arrives, as the 500 ms heartbeat does.
    for (i, event) in events.iter().enumerate() {
        engine.apply(event)?;
        if i % 32 == 0 {
            frame_reads(&engine, &mut surface)?;
        }
    }
    let after_burst = trim();
    let begun = Instant::now();
    let result = engine.compress(true)?;
    let pass = begun.elapsed().as_secs_f64() * 1e3;
    let compressed = trim();
    let begun = Instant::now();
    engine.compress(true)?;
    let again = begun.elapsed().as_secs_f64() * 1e3;
    println!(
        "{label}: after_burst={after_burst} compress={compressed} KiB ({result:?}, {pass:.1} ms, repeat {again:.2} ms)"
    );

    let mut worst = 0.0_f64;
    for _ in 0..200 {
        worst = worst.max(frame_reads(&engine, &mut surface)?);
    }
    println!(
        "{label}: bottom_200_frames={} KiB (worst frame {worst:.2} ms)",
        trim()
    );

    let mut worst = 0.0_f64;
    for _ in 0..5 {
        engine.scroll_view(-40);
        worst = worst.max(frame_reads(&engine, &mut surface)?);
    }
    println!(
        "{label}: scrolled_up_5_screens={} KiB (worst frame {worst:.2} ms)",
        trim()
    );

    let mut worst = 0.0_f64;
    for _ in 0..100 {
        engine.scroll_view(-40);
        worst = worst.max(frame_reads(&engine, &mut surface)?);
    }
    println!(
        "{label}: scrolled_up_105_screens={} KiB (worst frame {worst:.2} ms)",
        trim()
    );

    engine.scroll_view(isize::MIN / 2);
    let top = frame_reads(&engine, &mut surface)?;
    println!("{label}: scrolled_to_top={} KiB ({top:.2} ms)", trim());
    engine.follow_output();
    frame_reads(&engine, &mut surface)?;

    let begun = Instant::now();
    let hits = engine.view()?.text.matches("needle").count();
    println!(
        "{label}: find_via_view={} KiB (hits {hits}, {:.1} ms)",
        trim(),
        begun.elapsed().as_secs_f64() * 1e3
    );
    let begun = Instant::now();
    engine.compress(true)?;
    println!(
        "{label}: recompress={} KiB ({:.1} ms)",
        trim(),
        begun.elapsed().as_secs_f64() * 1e3
    );
    Ok(())
}

/// `Replica::reclaim` as `Client::poll` calls it: once per tick of 8 events.
#[test]
#[ignore = "memory experiment; run explicitly"]
fn replica_policy() -> Result<()> {
    use limora_core::attach::Replica;
    use limora_core::coordinator::wire::{Packet, VERSION};
    use limora_core::storage::JournalEvent;
    use limora_core::terminal::{codec_id, surface::Surface};
    for reclaim in [false, true] {
        for scrollback in [Some(10_000), Some(50_000)] {
            let events = noisy(BURST_BYTES);
            let mut replica = Replica::watching();
            let begin = Packet::Begin {
                version: VERSION,
                session_id: "w".into(),
                codec: codec_id(),
                sequence: 0,
                snapshot: true,
                token: None,
                marks: None,
            };
            replica.apply(begin)?;
            replica.apply(Packet::Snapshot {
                bytes: Engine::new(Size::new(130, 40)?)?.snapshot()?,
            })?;
            replica.apply(Packet::Ready)?;
            replica
                .engine
                .as_mut()
                .unwrap()
                .set_scrollback_lines(scrollback)?;
            let mut surface = Surface::new()?;
            let (mut worst, mut total) = (0.0_f64, 0.0_f64);
            for (i, event) in events.iter().enumerate() {
                replica.apply(Packet::Event {
                    event: JournalEvent {
                        sequence: i as i64 + 1,
                        event: event.clone(),
                    },
                })?;
                if i % 8 == 7 {
                    let begun = Instant::now();
                    if reclaim {
                        replica.reclaim();
                    }
                    let ms = begun.elapsed().as_secs_f64() * 1e3;
                    worst = worst.max(ms);
                    total += ms;
                    surface.capture(replica.engine.as_ref().unwrap())?;
                }
            }
            drop(events);
            let burst_end = trim();
            std::thread::sleep(std::time::Duration::from_millis(2100));
            // Ticks after the idle delay, until the pass has nothing left.
            let (mut idle_ms, mut idle_worst) = (0.0_f64, 0.0_f64);
            for _ in 0..2000 * usize::from(reclaim) {
                let begun = Instant::now();
                replica.reclaim();
                let ms = begun.elapsed().as_secs_f64() * 1e3;
                idle_worst = idle_worst.max(ms);
                idle_ms += ms;
            }
            println!(
                "replica_policy reclaim={reclaim} scrollback={scrollback:?}: burst_end={burst_end} idle_pass={} KiB (worst tick {worst:.2} ms, total {total:.1} ms, 2000 idle ticks {idle_ms:.2} ms, worst {idle_worst:.2} ms)",
                trim()
            );
        }
    }
    Ok(())
}

/// A desktop-sized replica (130x40, capped scrollback) under a 32 MiB burst.
#[test]
#[ignore = "memory experiment; run explicitly"]
fn replica_reads() -> Result<()> {
    for (name, events) in [
        ("repeated", burst(BURST_BYTES)),
        ("noisy", noisy(BURST_BYTES)),
    ] {
        for scrollback in [Some(10_000), Some(50_000), None] {
            let base = trim();
            replica_run(
                &format!("{name} scrollback={scrollback:?} base={base}"),
                &events,
                scrollback,
            )?;
        }
    }
    Ok(())
}
