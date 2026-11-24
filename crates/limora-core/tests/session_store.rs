use anyhow::Result;
use limora_core::session::Session;
use limora_core::terminal::{Event, Size};
use rusqlite::Connection;
use tempfile::tempdir;

#[test]
fn checkpoint_and_journal_tail_restore_a_partial_character() -> Result<()> {
    let directory = tempdir()?;
    let path = directory.path().join("session.db");
    let mut session = Session::create(&path, Size::new(20, 4)?)?;
    session.append(Event::Output(b"\x1b]2;project\x07saved \xf0\x9f".to_vec()))?;
    session.checkpoint()?;
    let id = session.view()?.session_id;
    drop(session);

    let mut recovered = Session::open(&path)?;
    assert_eq!(recovered.sequence(), 1);
    recovered.append(Event::Output(b"\x99\x82\r\nnext".to_vec()))?;
    recovered.append(Event::Resize(Size::new(30, 8)?))?;
    recovered.verify()?;
    let expected = recovered.view()?;
    drop(recovered);

    let recovered = Session::open_read_only(&path)?;
    assert_eq!(recovered.view()?, expected);
    assert_eq!(recovered.view()?.session_id, id);
    assert!(recovered.view()?.terminal.text.contains("saved 🙂"));
    assert_eq!(recovered.view()?.terminal.title, "project");
    Ok(())
}

#[test]
fn failed_writes_do_not_advance_or_publish_state() -> Result<()> {
    let directory = tempdir()?;
    let path = directory.path().join("session.db");
    let mut session = Session::create(&path, Size::new(20, 4)?)?;
    let before = session.view()?;
    let connection = Connection::open(&path)?;
    connection.execute_batch("CREATE TRIGGER reject_event BEFORE INSERT ON events BEGIN SELECT RAISE(ABORT, 'simulated storage failure'); END;")?;
    assert!(
        session
            .append(Event::Output(b"must not appear".to_vec()))
            .is_err()
    );
    assert_eq!(session.view()?, before);
    assert_eq!(Session::open_read_only(&path)?.view()?, before);
    connection.execute_batch("DROP TRIGGER reject_event")?;
    assert_eq!(session.append(Event::Output(b"committed".to_vec()))?, 1);
    Ok(())
}

#[test]
fn exclusive_writers_cannot_diverge_from_durable_state() -> Result<()> {
    let directory = tempdir()?;
    let path = directory.path().join("session.db");
    let mut first = Session::create(&path, Size::new(20, 4)?)?;
    assert!(Session::open(&path).is_err());
    first.append(Event::Output(b"first".to_vec()))?;
    assert_eq!(Session::open_read_only(&path)?.view()?, first.view()?);
    drop(first);
    let mut successor = Session::open(&path)?;
    assert_eq!(successor.append(Event::Output(b" successor".to_vec()))?, 2);
    Ok(())
}

#[test]
fn invalid_dimensions_and_read_only_mutations_are_rejected() -> Result<()> {
    let directory = tempdir()?;
    let path = directory.path().join("session.db");
    assert!(Session::create(&path, Size { cols: 0, rows: 24 }).is_err());
    assert!(!path.exists());
    let session = Session::create(&path, Size::new(20, 4)?)?;
    let expected = session.view()?;
    drop(session);
    let mut read_only = Session::open_read_only(&path)?;
    assert!(read_only.append(Event::Output(b"no".to_vec())).is_err());
    assert!(read_only.checkpoint().is_err());
    assert_eq!(read_only.view()?, expected);
    Ok(())
}

#[test]
fn damaged_events_snapshots_and_unknown_versions_fail_closed() -> Result<()> {
    for damage in [
        "UPDATE events SET payload = x'ff' WHERE sequence = 1",
        "DELETE FROM events WHERE sequence = 1",
        "UPDATE snapshots SET payload = x'00' WHERE sequence = 0",
        "PRAGMA user_version = 999",
        "UPDATE session SET codec = 'future-engine'",
    ] {
        let directory = tempdir()?;
        let path = directory.path().join("session.db");
        let mut session = Session::create(&path, Size::new(20, 4)?)?;
        session.append(Event::Output(b"original".to_vec()))?;
        drop(session);
        Connection::open(&path)?.execute_batch(damage)?;
        assert!(Session::open_read_only(&path).is_err(), "accepted {damage}");
    }
    Ok(())
}

#[test]
fn creating_a_session_never_overwrites_a_file() -> Result<()> {
    let directory = tempdir()?;
    let path = directory.path().join("existing");
    std::fs::write(&path, b"keep this")?;
    assert!(Session::create(&path, Size::new(20, 4)?).is_err());
    assert_eq!(std::fs::read(&path)?, b"keep this");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let private = directory.path().join("private.db");
        drop(Session::create(&private, Size::new(20, 4)?)?);
        assert_eq!(
            std::fs::metadata(private)?.permissions().mode() & 0o777,
            0o600
        );
    }
    Ok(())
}

#[test]
fn dimension_limits_reserve_space_for_output_driven_resizes() -> Result<()> {
    let directory = tempdir()?;
    let path = directory.path().join("session.db");
    // DECCOLM can change any narrow terminal to 132 columns, so checking
    // only the requested width would allow an uninspectable committed state.
    assert!(
        Session::create(
            &path,
            Size {
                cols: 10,
                rows: 10_000
            }
        )
        .is_err()
    );
    assert!(!path.exists());
    assert!(Size::new(10, 7_576).is_err());

    let mut session = Session::create(&path, Size::new(10, 7_575)?)?;
    session.append(Event::Output(b"\x1b[?40h\x1b[?3".to_vec()))?;
    session.checkpoint()?;
    drop(session);

    // Complete the escape sequence after recovery to exercise the parser's
    // own resize path rather than Event::Resize.
    let mut recovered = Session::open(&path)?;
    assert_eq!(recovered.append(Event::Output(b"h".to_vec()))?, 2);
    let expected = recovered.view()?;
    assert_eq!(expected.terminal.size, Size::new(132, 7_575)?);
    recovered.checkpoint()?;
    recovered.verify()?;
    assert_eq!(Session::open_read_only(&path)?.view()?, expected);

    assert!(
        recovered
            .append(Event::Resize(Size {
                cols: 10,
                rows: 10_000
            }))
            .is_err()
    );
    assert_eq!(recovered.view()?, expected);
    assert_eq!(Session::open_read_only(&path)?.view()?, expected);
    recovered.append(Event::Output(b"\x1b[?3l".to_vec()))?;
    assert_eq!(recovered.view()?.terminal.size, Size::new(80, 7_575)?);
    recovered.checkpoint()?;
    recovered.verify()?;
    Ok(())
}
