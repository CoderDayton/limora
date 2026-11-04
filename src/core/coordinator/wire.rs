use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;

use crate::core::worker::protocol::Request as WorkerRequest;
use crate::storage::JournalEvent;
use crate::terminal::Size;

pub const VERSION: u16 = 1;
pub const MAX_SNAPSHOT: usize = 64 * 1024 * 1024;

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

pub fn write(stream: &mut UnixStream, value: &impl Serialize) -> Result<()> {
    let bytes = serde_json::to_vec(value)?;
    ensure!(
        bytes.len() <= 512 * 1024,
        "coordinator frame exceeds size limit"
    );
    let deadline = Instant::now() + Duration::from_secs(3);
    write_before(stream, &(bytes.len() as u32).to_be_bytes(), deadline)?;
    write_before(stream, &bytes, deadline)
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

pub fn read_within<T: DeserializeOwned>(
    stream: &mut UnixStream,
    request: bool,
    timeout: Duration,
) -> Result<T> {
    let deadline = Instant::now() + timeout;
    let mut header = [0; 4];
    read_before(stream, &mut header, deadline)?;
    let length = u32::from_be_bytes(header) as usize;
    ensure!(
        length > 0 && length <= if request { 32 * 1024 } else { 512 * 1024 },
        "invalid coordinator frame length"
    );
    let mut bytes = vec![0; length];
    read_before(stream, &mut bytes, deadline)?;
    Ok(serde_json::from_slice(&bytes)?)
}

fn read_before(stream: &mut UnixStream, mut bytes: &mut [u8], deadline: Instant) -> Result<()> {
    while !bytes.is_empty() {
        stream.set_read_timeout(Some(
            deadline
                .checked_duration_since(Instant::now())
                .context("coordinator read deadline")?
                .max(Duration::from_millis(1)),
        ))?;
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
        stream.set_write_timeout(Some(
            deadline
                .checked_duration_since(Instant::now())
                .context("coordinator write deadline")?
                .max(Duration::from_millis(1)),
        ))?;
        match stream.write(bytes) {
            Ok(0) => bail!("coordinator stream closed"),
            Ok(count) => bytes = &bytes[count..],
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}
