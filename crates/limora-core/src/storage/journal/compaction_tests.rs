use super::*;
use crate::session::Session;
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;

struct Process(Child);

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn killed_compaction_and_schema_upgrade_are_atomic() -> Result<()> {
    for version in [1, 2, 3] {
        for boundary in [
            CompactBoundary::Archived,
            CompactBoundary::Deleted,
            CompactBoundary::Pruned,
            CompactBoundary::Committed,
        ] {
            let directory = tempfile::tempdir()?;
            let path = directory.path().join("session.db");
            let mut session = Session::create(&path, Size::new(30, 5)?)?;
            for index in 0..4 {
                session.append(Event::Output(format!("durable {index}\r\n").into_bytes()))?;
                session.checkpoint()?;
            }
            let before = session.view()?;
            drop(session);
            if version == 1 {
                Connection::open(&path)?
                    .execute_batch("DROP TABLE event_archives; PRAGMA user_version = 1;")?;
            }
            Connection::open(&path)?.pragma_update(None, "user_version", version)?;
            let mut process = Process(
                Command::new(std::env::current_exe()?)
                    .args([
                        "--ignored",
                        "--exact",
                        "storage::journal::compaction_tests::crash_fixture",
                        "--nocapture",
                    ])
                    .env("LIMORA_COMPACTION_DATABASE", &path)
                    .env("LIMORA_COMPACTION_BOUNDARY", format!("{boundary:?}"))
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::inherit())
                    .spawn()?,
            );
            let stdout = process
                .0
                .stdout
                .take()
                .context("missing crash-fixture stdout")?;
            let (sender, receiver) = mpsc::channel();
            std::thread::spawn(move || {
                let reached = BufReader::new(stdout)
                    .lines()
                    .map_while(std::result::Result::ok)
                    .any(|line| line == "COMPACTION_BOUNDARY");
                let _ = sender.send(reached);
            });
            ensure!(
                receiver.recv_timeout(Duration::from_secs(20))?,
                "fixture exited before crash boundary"
            );
            process.0.kill()?;
            process.0.wait()?;

            let mut recovered = Session::open_read_only(&path)?;
            assert_eq!(recovered.view()?, before);
            recovered.verify()?;
            let connection = Connection::open(&path)?;
            let events: i64 =
                connection.query_row("SELECT count(*) FROM events", [], |row| row.get(0))?;
            let snapshots: i64 =
                connection.query_row("SELECT count(*) FROM snapshots", [], |row| row.get(0))?;
            let schema: i64 =
                connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
            if boundary == CompactBoundary::Committed {
                assert_eq!((events, snapshots, schema), (1, 3, version.max(2)));
                let archived: i64 = connection.query_row(
                    "SELECT sum(event_count) FROM event_archives",
                    [],
                    |row| row.get(0),
                )?;
                assert_eq!(archived, 3);
            } else {
                assert_eq!((events, snapshots, schema), (4, 5, version));
                if version >= 2 {
                    let archives: i64 =
                        connection.query_row("SELECT count(*) FROM event_archives", [], |row| {
                            row.get(0)
                        })?;
                    assert_eq!(archives, 0);
                }
            }
        }
    }
    Ok(())
}

#[test]
#[ignore = "subprocess fixture, exercised by killed_compaction_and_schema_upgrade_are_atomic"]
fn crash_fixture() -> Result<()> {
    let path =
        std::env::var_os("LIMORA_COMPACTION_DATABASE").context("fixture requires a database")?;
    let target = std::env::var("LIMORA_COMPACTION_BOUNDARY")?;
    let mut store = Store::open(Path::new(&path), true)?;
    store.connection.pragma_update(None, "cache_size", 1)?;
    store.compact_with(4, |boundary| {
        if format!("{boundary:?}") == target {
            println!("COMPACTION_BOUNDARY");
            std::io::stdout().flush()?;
            std::io::stdin().read_exact(&mut [0])?;
            bail!("fixture should have been killed");
        }
        Ok(())
    })?;
    bail!("fixture did not encounter the requested crash boundary")
}
