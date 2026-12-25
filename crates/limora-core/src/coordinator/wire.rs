use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;

use crate::caps::Change;
use crate::limits::limits;
use crate::storage::JournalEvent;
use crate::terminal::Size;
use crate::terminal::marks::Mark;
use crate::worker::protocol::{Request as WorkerRequest, time_limit};

pub const VERSION: u16 = 1;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Cursor {
    pub session_id: String,
    pub sequence: i64,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    List,
    Start {
        request_id: String,
        cwd: String,
        size: Size,
        command: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        typed: Option<String>,
    },
    /// Continue a session whose worker is gone in a new one.
    Revive {
        session: String,
        size: Size,
    },
    /// The commands run again after a reboot or a worker crash.
    RestoreList,
    RestoreAdd {
        command: String,
    },
    RestoreRemove {
        command: String,
    },
    /// What `session`'s programs may use, or the default for new sessions;
    /// answered with a [`crate::caps::Limit`].
    Limit {
        session: Option<String>,
    },
    /// Change it, answered the same way.
    SetLimit {
        session: Option<String>,
        change: Change,
    },
    Control {
        session: String,
        token: Option<String>,
        request: WorkerRequest,
    },
    Detach {
        session: String,
        token: String,
    },
    Attach {
        session: String,
        cursor: Option<Cursor>,
        control: bool,
        previous_token: Option<String>,
    },
    /// A page of rows older than an attached view holds; see
    /// [`crate::storage::past`]. Answered with `Begin`, `Snapshot`s, `Ready`.
    Past {
        session: String,
        recording: String,
        mark: Mark,
        line: Option<u64>,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Envelope {
    pub version: u16,
    pub request: Request,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Packet {
    Result {
        value: Value,
    },
    Error {
        message: String,
    },
    Begin {
        version: u16,
        session_id: String,
        codec: String,
        sequence: i64,
        snapshot: bool,
        token: Option<String>,
        /// The snapshot's marks; None from a core that keeps no older rows.
        #[serde(default)]
        marks: Option<Vec<Mark>>,
    },
    Snapshot {
        bytes: Vec<u8>,
    },
    Ready,
    Event {
        event: JournalEvent,
    },
    Heartbeat {
        sequence: i64,
        process: Option<Value>,
    },
    End {
        sequence: i64,
        process: Option<Value>,
    },
    Offline {
        sequence: i64,
        process: Option<Value>,
    },
}

/// Serializes an event by reference as the same JSON a [`Packet::Event`]
/// carries, so one event can go to many viewers without cloning it.
#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EventRef<'a> {
    Event { event: &'a JournalEvent },
}

/// The two bulk packets, whose fields are read in place. [`Packet`]'s tag makes
/// serde buffer every output byte as a generic value before it reads one.
#[derive(Deserialize)]
struct Bulk {
    kind: BulkKind,
    event: Option<JournalEvent>,
    bytes: Option<Vec<u8>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum BulkKind {
    Event,
    Snapshot,
}

/// The same packet or error as `serde_json::from_slice`, faster for output.
pub fn decode_packet(body: &[u8]) -> Result<Packet> {
    match serde_json::from_slice(body) {
        Ok(Bulk {
            kind: BulkKind::Event,
            event: Some(event),
            ..
        }) => Ok(Packet::Event { event }),
        Ok(Bulk {
            kind: BulkKind::Snapshot,
            bytes: Some(bytes),
            ..
        }) => Ok(Packet::Snapshot { bytes }),
        _ => Ok(serde_json::from_slice(body)?),
    }
}

/// The async twin of [`write()`], for the coordinator's tokio tasks. A frame
/// that cannot be written within three seconds fails, so a stalled peer never
/// holds a task or memory.
pub async fn write_async(
    stream: &mut tokio::net::UnixStream,
    value: &impl Serialize,
) -> Result<()> {
    write_frame_async(stream, &encode_frame(value)?).await
}

/// A frame ready to write: the 4-byte big-endian length, then the JSON body.
pub fn encode_frame(value: &impl Serialize) -> Result<Vec<u8>> {
    let mut frame = vec![0; 4];
    serde_json::to_writer(&mut frame, value)?;
    let length = frame.len() - 4;
    let limit = limits().request_frame.max(limits().response_frame);
    ensure!(
        length <= limit,
        "coordinator frame of {length} bytes exceeds the {limit}-byte limit"
    );
    frame[..4].copy_from_slice(&(length as u32).to_be_bytes());
    Ok(frame)
}

/// Writes a frame from [`encode_frame`] under [`write_async`]'s deadline, so
/// one encoding can go to many peers.
pub async fn write_frame_async(stream: &mut tokio::net::UnixStream, frame: &[u8]) -> Result<()> {
    use tokio::io::AsyncWriteExt;
    tokio::time::timeout(Duration::from_secs(3), stream.write_all(frame))
        .await
        .context("coordinator write deadline")??;
    Ok(())
}

/// Reads one client request frame. The deadline is 250 ms for the header
/// and first bytes plus 125 ms per MiB of claimed body (8 MiB/s), and the
/// buffer grows 64 KiB at a time as bytes arrive.
pub async fn read_request_async<T: DeserializeOwned>(
    stream: &mut tokio::net::UnixStream,
) -> Result<T> {
    use tokio::io::AsyncReadExt;
    let limit = limits().request_frame;
    let started = tokio::time::Instant::now();
    let base = Duration::from_millis(250);
    let mut header = [0; 4];
    tokio::time::timeout(base, stream.read_exact(&mut header))
        .await
        .context("coordinator read deadline")??;
    let length = u32::from_be_bytes(header) as usize;
    ensure!(
        length > 0 && length <= limit,
        "coordinator frame length {length} is outside 1..={limit}"
    );
    let deadline = started + base + crate::limits::body_time(length);
    let bytes = tokio::time::timeout_at(deadline, async {
        let mut bytes = Vec::new();
        while bytes.len() < length {
            let at = bytes.len();
            bytes.resize(at + (length - at).min(crate::limits::READ_STEP), 0);
            stream.read_exact(&mut bytes[at..]).await?;
        }
        Ok::<_, std::io::Error>(bytes)
    })
    .await
    .context("coordinator read deadline")??;
    Ok(serde_json::from_slice(&bytes)?)
}

pub fn write(stream: &mut UnixStream, value: &impl Serialize) -> Result<()> {
    let frame = encode_frame(value)?;
    write_before(stream, &frame, Instant::now() + Duration::from_secs(3))
}

pub fn read<T: DeserializeOwned>(stream: &mut UnixStream, request: bool) -> Result<T> {
    read_within(
        stream,
        request,
        if request {
            Duration::from_millis(250)
        } else {
            Duration::from_secs(3)
        },
    )
}

/// [`read`] for an attachment's packets.
pub fn read_packet(stream: &mut UnixStream) -> Result<Packet> {
    decode_packet(&read_body(stream, false, Duration::from_secs(3))?)
}

pub fn read_within<T: DeserializeOwned>(
    stream: &mut UnixStream,
    request: bool,
    timeout: Duration,
) -> Result<T> {
    Ok(serde_json::from_slice(&read_body(
        stream, request, timeout,
    )?)?)
}

fn read_body(stream: &mut UnixStream, request: bool, timeout: Duration) -> Result<Vec<u8>> {
    let deadline = Instant::now() + timeout;
    let mut header = [0; 4];
    read_before(stream, &mut header, deadline)?;
    let length = u32::from_be_bytes(header) as usize;
    let limit = if request {
        limits().request_frame
    } else {
        limits().response_frame
    };
    ensure!(
        length > 0 && length <= limit,
        "coordinator frame length {length} is outside 1..={limit}"
    );
    // A request's body gets 125 ms per MiB on top of its 250 ms.
    let deadline = if request {
        deadline + crate::limits::body_time(length)
    } else {
        deadline
    };
    crate::limits::read_growing(length, |part| read_before(stream, part, deadline))
}

fn read_before(stream: &mut UnixStream, mut bytes: &mut [u8], deadline: Instant) -> Result<()> {
    while !bytes.is_empty() {
        let left = deadline
            .checked_duration_since(Instant::now())
            .context("coordinator read deadline")?
            .max(Duration::from_millis(1));
        time_limit(stream.set_read_timeout(Some(left)))?;
        match stream.read(bytes) {
            Ok(0) => bail!("coordinator disconnected"),
            Ok(count) => bytes = &mut bytes[count..],
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

fn write_before(stream: &mut UnixStream, mut bytes: &[u8], deadline: Instant) -> Result<()> {
    while !bytes.is_empty() {
        let left = deadline
            .checked_duration_since(Instant::now())
            .context("coordinator write deadline")?
            .max(Duration::from_millis(1));
        time_limit(stream.set_write_timeout(Some(left)))?;
        match stream.write(bytes) {
            Ok(0) => bail!("coordinator stream closed"),
            Ok(count) => bytes = &bytes[count..],
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::Event;

    #[test]
    fn a_shared_event_frame_is_byte_identical_to_a_serialized_packet() -> Result<()> {
        let output: Vec<u8> = (0..=255).collect();
        let event = JournalEvent {
            sequence: 7,
            event: Event::Output(output.clone()),
        };
        let body = serde_json::to_vec(&Packet::Event {
            event: JournalEvent {
                sequence: 7,
                event: Event::Output(output),
            },
        })?;
        let frame = encode_frame(&EventRef::Event { event: &event })?;
        assert_eq!(frame[..4], (body.len() as u32).to_be_bytes());
        assert_eq!(frame[4..], body[..]);
        Ok(())
    }

    #[test]
    fn a_packet_decodes_as_its_tagged_form_does() {
        for body in [
            r#"{"kind":"event","event":{"sequence":7,"event":{"Output":[0,27,255]}}}"#,
            r#"{"event":{"event":{"Resize":{"cols":80,"rows":24}},"sequence":7},"kind":"event"}"#,
            r#"{"kind":"snapshot","bytes":[1,2,3],"event":4}"#,
            r#"{"kind":"ready"}"#,
            r#"{"kind":"heartbeat","sequence":7,"process":{"pid":1}}"#,
            r#"{"kind":"error","message":"gone"}"#,
            r#"{"kind":"event"}"#,
            r#"{"kind":"event","event":null}"#,
            r#"{"kind":"event","event":{"sequence":7,"event":{"Output":[256]}}}"#,
            r#"{"kind":"snapshot","bytes":[1,2"#,
            r#"{"kind":"other"}"#,
        ] {
            let tagged = serde_json::from_str::<Packet>(body);
            let direct = decode_packet(body.as_bytes());
            assert_eq!(
                direct.map(|p| format!("{p:?}")).map_err(|e| e.to_string()),
                tagged.map(|p| format!("{p:?}")).map_err(|e| e.to_string()),
                "{body}"
            );
        }
    }
}
