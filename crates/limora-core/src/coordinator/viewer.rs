//! One attached pane: its snapshot or cursor, then the recording's events.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Result, bail, ensure};
use tokio::net::UnixStream;
use tokio::sync::{Semaphore, broadcast};

use super::Controller;
use super::hub::{Hub, Tail};
use super::wire::{self, Cursor, EventRef, Packet, VERSION};
use crate::session::DATABASE;
use crate::storage::{self, Store, Updates};
use crate::terminal::codec_id;
use crate::terminal::marks::Mark;

/// How often a viewer rechecks that its controller token is still current.
const CONTROL_CHECK: Duration = Duration::from_millis(100);
/// Snapshot bytes per frame.
const CHUNK: usize = 16 * 1024;

/// A viewer's own read-only handle on the journal, opened on first use and
/// moved in and out of blocking tasks so SQLite never runs on the reactor.
struct Journal {
    path: PathBuf,
    store: Option<Store>,
}

impl Journal {
    async fn updates(&mut self, after: i64) -> Result<Updates> {
        self.run(move |store| store.updates(after)).await
    }

    /// Reject a cursor beyond the committed head without loading events.
    async fn check_cursor(&mut self, after: i64) -> Result<()> {
        self.run(move |store| {
            ensure!(after >= 0, "invalid attachment sequence");
            let (head, _) = store.head()?;
            ensure!(after <= head, "attachment cursor is ahead of the recording");
            Ok(())
        })
        .await
    }

    async fn run<T: Send + 'static>(
        &mut self,
        work: impl FnOnce(&mut Store) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let path = self.path.join(DATABASE);
        let held = self.store.take();
        let (store, result) = tokio::task::spawn_blocking(move || {
            let mut store = match held {
                Some(store) => store,
                None => match Store::open(&path, false) {
                    Ok(store) => store,
                    Err(error) => return (None, Err(error)),
                },
            };
            let result = work(&mut store);
            (Some(store), result)
        })
        .await?;
        self.store = store;
        result
    }
}

/// Send every committed event after `sequence`, returning the new sequence.
async fn catch_up(
    stream: &mut UnixStream,
    journal: &mut Journal,
    mut sequence: i64,
) -> Result<i64> {
    loop {
        let updates = journal.updates(sequence).await?;
        for event in &updates.events {
            sequence = event.sequence;
            wire::write_async(stream, &EventRef::Event { event }).await?;
        }
        if sequence == updates.committed_sequence {
            return Ok(sequence);
        }
    }
}

async fn write_state(stream: &mut UnixStream, begin: &Packet, snapshot: &[u8]) -> Result<()> {
    wire::write_async(stream, begin).await?;
    for chunk in snapshot.chunks(CHUNK) {
        let bytes = chunk.to_vec();
        wire::write_async(stream, &Packet::Snapshot { bytes }).await?;
    }
    wire::write_async(stream, &Packet::Ready).await
}

/// Answer a [`wire::Request::Past`] for the session in the folder `path`.
pub(super) async fn send_past(
    stream: &mut UnixStream,
    path: PathBuf,
    recording: String,
    mark: Mark,
    line: Option<u64>,
    parsers: &Semaphore,
) -> Result<()> {
    let slot = parsers.acquire().await?;
    let page = tokio::task::spawn_blocking(move || {
        storage::past(&path.join(DATABASE), &recording, mark, line)
    })
    .await??;
    drop(slot);
    let begin = Packet::Begin {
        version: VERSION,
        session_id: page.recording,
        codec: codec_id(),
        sequence: page.marks.last().map_or(0, |mark| mark.sequence),
        snapshot: true,
        token: None,
        marks: Some(page.marks),
    };
    write_state(stream, &begin, &page.snapshot).await
}

pub(super) async fn stream_recording(
    stream: &mut UnixStream,
    hub: &Arc<Hub>,
    mut tails: broadcast::Receiver<Tail>,
    cursor: Option<Cursor>,
    controller: Option<Controller>,
    parsers: &Semaphore,
) -> Result<()> {
    let token = controller.as_ref().map(|lease| lease.token.clone());
    let mut journal = Journal {
        path: hub.path.clone(),
        store: None,
    };
    let (mut sequence, snapshot) = match cursor {
        Some(cursor) => {
            journal.check_cursor(cursor.sequence).await?;
            (cursor.sequence, None)
        }
        None => {
            let state = hub.snapshot(parsers).await?;
            (state.sequence, Some(state))
        }
    };
    let begin = Packet::Begin {
        version: VERSION,
        session_id: hub.id.clone(),
        codec: codec_id(),
        sequence,
        snapshot: snapshot.is_some(),
        token,
        marks: snapshot.as_ref().map(|state| state.marks.clone()),
    };
    let bytes = snapshot.map(|state| state.bytes).unwrap_or_default();
    write_state(stream, &begin, &bytes).await?;
    drop(bytes);
    // Subscribed before this read, so nothing committed after it is missed.
    sequence = catch_up(stream, &mut journal, sequence).await?;
    loop {
        ensure!(
            controller.as_ref().is_none_or(Controller::current),
            "attachment controller was replaced"
        );
        let tail = if controller.is_some() {
            match tokio::time::timeout(CONTROL_CHECK, tails.recv()).await {
                Err(_) => continue,
                Ok(tail) => tail,
            }
        } else {
            tails.recv().await
        };
        match tail {
            Ok(Tail::Event(event)) if event.sequence <= sequence => {}
            Ok(Tail::Event(event)) if event.sequence == sequence + 1 => {
                wire::write_frame_async(stream, &event.bytes).await?;
                sequence = event.sequence;
            }
            // A gap, or this viewer fell behind the shared queue: resume
            // from the journal, which holds everything.
            Ok(Tail::Event(_)) | Err(broadcast::error::RecvError::Lagged(_)) => {
                sequence = catch_up(stream, &mut journal, sequence).await?;
            }
            Ok(Tail::Advance { sequence: at }) if at <= sequence => {}
            // The event was held back to bound memory: read it from the journal.
            Ok(Tail::Advance { .. }) => {
                sequence = catch_up(stream, &mut journal, sequence).await?;
            }
            Ok(Tail::Heartbeat {
                sequence: at,
                process,
            }) => {
                if at == sequence {
                    let heartbeat = Packet::Heartbeat {
                        sequence: at,
                        process,
                    };
                    wire::write_async(stream, &heartbeat).await?;
                }
            }
            Ok(Tail::End { process, .. }) => {
                sequence = catch_up(stream, &mut journal, sequence).await?;
                return wire::write_async(stream, &Packet::End { sequence, process }).await;
            }
            Ok(Tail::Offline { process, .. }) => {
                sequence = catch_up(stream, &mut journal, sequence).await?;
                return wire::write_async(stream, &Packet::Offline { sequence, process }).await;
            }
            Ok(Tail::Failed(message)) => bail!("{message}"),
            Err(broadcast::error::RecvError::Closed) => bail!("recording tailer stopped"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::Session;
    use crate::terminal::{Event, Size};

    async fn next(client: &mut UnixStream) -> Packet {
        use tokio::io::AsyncReadExt;
        let mut header = [0; 4];
        client.read_exact(&mut header).await.unwrap();
        let mut body = vec![0; u32::from_be_bytes(header) as usize];
        client.read_exact(&mut body).await.unwrap();
        serde_json::from_slice(&body).unwrap()
    }

    async fn expect_output(client: &mut UnixStream, sequence: i64, text: &str) {
        match next(client).await {
            Packet::Event { event } => {
                assert_eq!(event.sequence, sequence);
                assert_eq!(event.event, Event::Output(text.as_bytes().to_vec()));
            }
            other => panic!("expected event {sequence}, got {other:?}"),
        }
    }

    #[test]
    fn an_advance_makes_a_viewer_write_the_event_from_the_journal_once_and_in_order() {
        let directory = tempfile::tempdir().unwrap();
        let mut session = Session::create(
            &directory.path().join("session.db"),
            Size::new(20, 4).unwrap(),
        )
        .unwrap();
        for text in ["e1", "e2"] {
            session.append(Event::Output(text.into())).unwrap();
        }
        let (hub, tails) = Hub::standalone(session.id(), directory.path());
        let cursor = Cursor {
            session_id: session.id().to_owned(),
            sequence: 2,
        };
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let (mut client, mut server) = UnixStream::pair().unwrap();
                let parsers = Semaphore::new(1);
                let streaming =
                    stream_recording(&mut server, &hub, tails, Some(cursor), None, &parsers);
                let driving = async {
                    assert!(matches!(
                        next(&mut client).await,
                        Packet::Begin {
                            snapshot: false,
                            ..
                        }
                    ));
                    assert!(matches!(next(&mut client).await, Packet::Ready));
                    // Committed after the viewer's cursor and announced
                    // without payload: it must come from the journal.
                    session.append(Event::Output("e3".into())).unwrap();
                    hub.publish(Tail::Advance { sequence: 3 });
                    expect_output(&mut client, 3, "e3").await;
                    // Announced again: not written again.
                    hub.publish(Tail::Advance { sequence: 3 });
                    session.append(Event::Output("e4".into())).unwrap();
                    session.append(Event::Output("e5".into())).unwrap();
                    hub.publish(Tail::Advance { sequence: 5 });
                    expect_output(&mut client, 4, "e4").await;
                    expect_output(&mut client, 5, "e5").await;
                    hub.publish(Tail::End { process: None });
                    assert!(matches!(
                        next(&mut client).await,
                        Packet::End { sequence: 5, .. }
                    ));
                };
                // Poll both until each is done (tokio's join! needs a feature).
                let (mut streaming, mut driving) = (Box::pin(streaming), Box::pin(driving));
                let (mut streamed, mut driven) = (None, false);
                std::future::poll_fn(|cx| {
                    use std::task::Poll;
                    if streamed.is_none()
                        && let Poll::Ready(result) = streaming.as_mut().poll(cx)
                    {
                        streamed = Some(result);
                    }
                    if !driven && driving.as_mut().poll(cx).is_ready() {
                        driven = true;
                    }
                    if streamed.is_some() && driven {
                        Poll::Ready(())
                    } else {
                        Poll::Pending
                    }
                })
                .await;
                streamed.unwrap().unwrap();
            });
    }
}
