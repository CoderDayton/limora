use super::*;
use crate::session::Session;
use crate::terminal::Size;
use crate::terminal::surface::Frame;

const SIZE: Size = Size { cols: 80, rows: 24 };

fn lines(from: usize, count: usize) -> Event {
    Event::Output(
        (from..from + count)
            .flat_map(|n| format!("line {n} {}\r\n", "x".repeat(50)).into_bytes())
            .collect(),
    )
}

/// Print `count` numbered lines from `from`, 500 an event.
fn print(session: &mut Session, from: usize, count: usize) -> Result<()> {
    for start in (from..from + count).step_by(500) {
        session.append(lines(start, 500))?;
    }
    Ok(())
}

fn number(engine: &mut Engine, row: usize) -> Result<Option<usize>> {
    engine.view_row(row);
    let frame = Frame::capture(engine)?;
    let text: String = frame.cells[0].iter().map(|cell| &cell.text[..]).collect();
    Ok(text
        .split_whitespace()
        .nth(1)
        .and_then(|number| number.parse().ok()))
}

/// Page from the newest rows to the first line, checking that each page
/// joins the one after it. Returns the line numbers at the marks passed.
fn walk(recording: &Path) -> Result<Vec<usize>> {
    let mut store = Store::open(recording, false)?;
    let mut newer = store.recover()?.engine;
    let mut of = store.id;
    let mut passed = Vec::new();
    for _ in 0..200 {
        let first = newer.marks()[0];
        passed.push(number(&mut newer, first.row)?.unwrap_or(0));
        if first.line == 0 {
            return Ok(passed);
        }
        let page = past(recording, &of, first, None)?;
        let mut older = Engine::restore_marked(&page.snapshot, &page.marks)?;
        let joint = older.marks().last().copied().context("a joint")?;
        for (step, row) in [0, 1, 100, 250].into_iter().enumerate() {
            assert_eq!(
                number(&mut older, joint.row + row)?,
                number(&mut newer, first.row + row)?,
                "row {step} below {first:?}"
            );
        }
        assert!(joint.row > 0, "a page holds older rows");
        newer = older;
        of = page.recording;
    }
    anyhow::bail!("never reached the first line: {passed:?}")
}

/// Ask for pages by line, as scrolling back down does, and check they begin
/// at or above it and go on past it.
fn descend(recording: &Path, lines: &[usize]) -> Result<()> {
    let mut store = Store::open(recording, false)?;
    let live = store.recover()?.engine;
    let first = live.marks()[0];
    for &line in lines {
        let page = past(recording, &store.id, first, Some(line as u64))?;
        let mut engine = Engine::restore_marked(&page.snapshot, &page.marks)?;
        let joint = page.marks.last().context("a joint")?;
        let row = engine.row_at(line as u64);
        assert_eq!(number(&mut engine, row)?, Some(line), "line {line}");
        assert!(
            joint.line >= (line as u64 + PAGE_ROWS).min(first.line),
            "{joint:?} ends too soon after {line}"
        );
        assert_eq!(
            number(&mut engine, joint.row)?,
            Some(joint.line as usize),
            "{joint:?}"
        );
    }
    Ok(())
}

fn snapshots(recording: &Path) -> Result<Vec<i64>> {
    let connection = connect(recording, false)?;
    let mut statement = connection.prepare("SELECT sequence FROM snapshots ORDER BY sequence")?;
    let rows = statement.query_map([], |row| row.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

#[test]
fn every_row_of_a_long_session_can_be_read_back() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("session.db");
    let mut session = Session::create(&path, SIZE)?;
    print(&mut session, 0, 300_000)?;
    // The size changed, and a program had the whole screen, on the way.
    session.append(Event::Resize(Size::new(100, 30)?))?;
    session.append(Event::Output(b"\x1b[?1049h\x1b[Hvim".to_vec()))?;
    session.append(Event::Resize(Size::new(90, 40)?))?;
    session.append(Event::Output(b"\x1b[?1049l".to_vec()))?;
    print(&mut session, 300_000, 300_000)?;

    // Saved while it ran, keeping the first state and the newest two.
    let saved = snapshots(&path)?;
    assert_eq!(saved.len(), 3, "{saved:?}");
    assert_eq!(saved[0], 0);

    let passed = walk(&path)?;
    assert!(passed.len() > 10, "{passed:?}");
    assert!(
        passed.windows(2).all(|pair| pair[1] < pair[0]),
        "{passed:?}"
    );
    assert_eq!(passed.last(), Some(&0));
    descend(&path, &[0, 1, 30_000, 150_000, 299_000])?;

    let recovered = Session::open_read_only(&path)?;
    assert_eq!(
        recovered.view()?.terminal.text,
        session.view()?.terminal.text
    );
    session.verify()?;

    let whole = Session::open_whole(&path)?.view()?.terminal.text;
    let printed = whole.lines().filter(|line| line.starts_with("line "));
    assert_eq!(printed.count(), 600_000);

    // Without the keyframes nothing is lost, and they come back.
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(directory.path().join(format!("session.frames.db{suffix}")));
    }
    drop(session);
    assert_eq!(walk(&path)?.last(), Some(&0));
    let frames: i64 = connect(&directory.path().join("session.frames.db"), false)?.query_row(
        "SELECT count(*) FROM frames",
        [],
        |row| row.get(0),
    )?;
    assert!(frames > 5, "{frames}");
    Ok(())
}

#[test]
fn erased_scrollback_is_the_end_of_history() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("session.db");
    let mut session = Session::create(&path, SIZE)?;
    print(&mut session, 0, 100_000)?;
    session.append(Event::Output(b"\x1b[H\x1b[2J\x1b[3J".to_vec()))?;
    print(&mut session, 100_000, 90_000)?;
    assert_eq!(walk(&path)?.last(), Some(&100_000));
    // Lines count from 0 again after it.
    let mut store = Store::open(&path, false)?;
    let first = store.recover()?.engine.marks()[0];
    let page = past(&path, &store.id, first, Some(500))?;
    let mut engine = Engine::restore_marked(&page.snapshot, &page.marks)?;
    let row = engine.row_at(500);
    assert_eq!(number(&mut engine, row)?, Some(100_500));
    Ok(())
}

#[test]
fn a_revived_session_reads_back_the_ones_it_continues() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = |name: &str| root.path().join(name).join("session.db");
    let mut from = 0;
    let mut last = None;
    for name in ["a", "b", "c"] {
        std::fs::create_dir(root.path().join(name))?;
        let mut session = match last {
            None => Session::create(&path(name), SIZE)?,
            Some(last) => Session::create_from(&path(name), &path(last), SIZE)?,
        };
        // The second one is short: it begins and ends with the first's rows.
        let count = if name == "b" { 10_000 } else { 120_000 };
        print(&mut session, from, count)?;
        from += count;
        last = Some(name);
    }
    let passed = walk(&path("c"))?;
    assert_eq!(passed.last(), Some(&0));
    descend(&path("c"), &[10, 60_000, 119_990, 125_000, 170_000])?;
    let whole = Session::open_whole(&path("c"))?.view()?.terminal.text;
    assert_eq!(
        whole
            .lines()
            .filter(|line| line.starts_with("line "))
            .count(),
        250_000
    );

    // With the first one deleted, the rest still opens.
    std::fs::remove_dir_all(root.path().join("a"))?;
    assert!(walk(&path("c")).is_err());
    let text = Session::open_whole(&path("c"))?.view()?.terminal.text;
    assert!(text.lines().count() > 150_000);
    Ok(())
}
