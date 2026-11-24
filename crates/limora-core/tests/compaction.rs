use anyhow::Result;
use limora_core::session::Session;
use limora_core::terminal::{Event, Size};
use rusqlite::Connection;
use tempfile::tempdir;

#[test]
fn compaction_preserves_complete_history_and_future_parser_behavior() -> Result<()> {
    let directory = tempdir()?;
    let path = directory.path().join("session.db");
    let mut session = Session::create(&path, Size::new(30, 5)?)?;
    for index in 0..50 {
        let event = match index {
            17 => Event::Resize(Size::new(40, 8)?),
            31 => Event::Output(b"\xf0\x9f".to_vec()),
            32 => Event::Output(b"\x99\x82".to_vec()),
            40 => Event::Output(b"\x1b[31".to_vec()),
            41 => Event::Output(b"mred\x1b[0m".to_vec()),
            49 => Event::Output(b"\x1b[?1049halt\x1b[?3".to_vec()),
            _ => Event::Output(format!("line {index}\r\n").into_bytes()),
        };
        session.append(event)?;
        if [16, 32, 48].contains(&session.sequence()) {
            session.checkpoint()?;
        }
    }
    let before = session.view()?;
    let compacted = session.compact()?;
    assert_eq!(compacted.archived_events, 48);
    assert_eq!(compacted.archived_through, 48);
    assert_eq!(session.view()?, before);
    session.verify()?;

    let connection = Connection::open(&path)?;
    let active: i64 = connection.query_row("SELECT count(*) FROM events", [], |row| row.get(0))?;
    assert_eq!(active, 2);
    let checkpoints = connection
        .prepare("SELECT sequence FROM snapshots ORDER BY sequence")?
        .query_map([], |row| row.get::<_, i64>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    assert_eq!(checkpoints, [0, 48, 50]);

    // Prove the archive can reconstruct everything without either recent
    // snapshot, including the inactive screen and unfinished parser input.
    connection.execute("DELETE FROM snapshots WHERE sequence > 0", [])?;
    let mut archived = Session::open_read_only(&path)?;
    assert_eq!(archived.view()?, before);
    for bytes in [b"h".as_slice(), b"\x1b[?1049l\r\nafter"] {
        session.append(Event::Output(bytes.to_vec()))?;
        archived = Session::open_read_only(&path)?;
        assert_eq!(archived.view()?, session.view()?);
    }
    assert!(archived.view()?.terminal.text.contains("line 0"));
    drop(session);
    drop(archived);
    let mut archived = Session::open(&path)?;
    archived.checkpoint()?;
    archived.verify()?;
    let repeated = archived.compact()?;
    assert_eq!(repeated.archived_events, 0);
    assert_eq!(repeated.archived_through, 48);
    Ok(())
}

#[test]
fn interrupted_compaction_statements_roll_back_archives_and_deletions() -> Result<()> {
    for table in ["events", "snapshots"] {
        let directory = tempdir()?;
        let path = directory.path().join("session.db");
        let mut session = Session::create(&path, Size::new(20, 4)?)?;
        for _ in 0..3 {
            session.append(Event::Output(b"keep\r\n".to_vec()))?;
            session.checkpoint()?;
        }
        let before = session.view()?;
        let connection = Connection::open(&path)?;
        connection.execute_batch(&format!(
            "CREATE TRIGGER fail_compaction BEFORE DELETE ON {table} BEGIN SELECT RAISE(ABORT, 'simulated storage failure'); END;"))?;
        assert!(session.compact().is_err());
        let archives: i64 =
            connection.query_row("SELECT count(*) FROM event_archives", [], |row| row.get(0))?;
        let events: i64 =
            connection.query_row("SELECT count(*) FROM events", [], |row| row.get(0))?;
        assert_eq!((archives, events), (0, 3));
        assert_eq!(Session::open_read_only(&path)?.view()?, before);
        session.verify()?;
    }
    Ok(())
}

#[test]
fn archives_are_verified_and_corruption_prevents_further_compaction() -> Result<()> {
    for damage in [
        "UPDATE event_archives SET payload = x'00'",
        "UPDATE event_archives SET event_count = event_count + 1",
        "DELETE FROM event_archives",
    ] {
        let directory = tempdir()?;
        let path = directory.path().join("session.db");
        let mut session = Session::create(&path, Size::new(20, 4)?)?;
        for _ in 0..3 {
            session.append(Event::Output(b"history\r\n".to_vec()))?;
            session.checkpoint()?;
        }
        session.compact()?;
        Connection::open(&path)?.execute_batch(damage)?;
        assert!(session.verify().is_err(), "accepted {damage}");
        assert!(session.compact().is_err(), "compacted {damage}");
    }
    Ok(())
}

#[test]
fn version_one_upgrades_only_on_explicit_compaction() -> Result<()> {
    let directory = tempdir()?;
    let path = directory.path().join("session.db");
    let mut session = Session::create(&path, Size::new(20, 4)?)?;
    session.append(Event::Output(b"legacy".to_vec()))?;
    session.checkpoint()?;
    session.append(Event::Output(b" retained".to_vec()))?;
    let before = session.view()?;
    drop(session);
    let connection = Connection::open(&path)?;
    connection.execute_batch("DROP TABLE event_archives; PRAGMA user_version = 1;")?;
    let mut legacy = Session::open_read_only(&path)?;
    legacy.verify()?;
    assert_eq!(legacy.view()?, before);
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    assert_eq!(version, 1);
    drop(legacy);

    let mut session = Session::open(&path)?;
    assert_eq!(session.compact()?.archived_events, 1);
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    assert_eq!(version, 2);
    assert_eq!(session.view()?, before);
    session.verify()?;
    Ok(())
}

#[test]
fn read_only_and_competing_owners_cannot_compact() -> Result<()> {
    let directory = tempdir()?;
    let path = directory.path().join("session.db");
    let mut session = Session::create(&path, Size::new(20, 4)?)?;
    assert!(Session::open(&path).is_err());
    session.append(Event::Output(b"new state".to_vec()))?;
    assert!(Session::open_read_only(&path)?.compact().is_err());
    assert_eq!(Session::open_read_only(&path)?.view()?, session.view()?);
    Ok(())
}
