use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::terminal::Size;

const VERSION: u16 = 1;
const MAX_FRAME: usize = 32 * 1024;
pub const MAX_INPUT: usize = 4096;

#[derive(Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    Status,
    Input { id: String, bytes: Vec<u8> },
    Receipt { id: String },
    Resize { size: Size },
    Terminate,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    version: u16,
    request: Request,
}

#[derive(Serialize, Deserialize)]
struct Response {
    version: u16,
    value: Option<Value>,
    error: Option<String>,
}

pub fn request(directory: &Path, request: Request) -> Result<Value> {
    let mut stream =
        UnixStream::connect(directory.join("worker.sock")).context("connect to session worker")?;
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    stream.set_write_timeout(Some(Duration::from_secs(3)))?;
    write(
        &mut stream,
        &Envelope {
            version: VERSION,
            request,
        },
    )?;
    let response: Response = read(&mut stream, Duration::from_secs(3))?;
    ensure!(response.version == VERSION, "incompatible worker protocol");
    if let Some(error) = response.error {
        bail!("{error}");
    }
    response.value.context("worker returned no result")
}

pub fn receive(stream: &mut UnixStream) -> Result<Request> {
    let envelope: Envelope = read(stream, Duration::from_millis(250))?;
    ensure!(envelope.version == VERSION, "incompatible worker protocol");
    Ok(envelope.request)
}

pub fn respond(stream: &mut UnixStream, result: Result<Value>) -> Result<()> {
    let response = match result {
        Ok(value) => Response {
            version: VERSION,
            value: Some(value),
            error: None,
        },
        Err(error) => Response {
            version: VERSION,
            value: None,
            error: Some(format!("{error:#}")),
        },
    };
    write(stream, &response)
}

fn write(stream: &mut UnixStream, value: &impl Serialize) -> Result<()> {
    let bytes = serde_json::to_vec(value)?;
    ensure!(
        bytes.len() <= MAX_FRAME,
        "worker message exceeds size limit"
    );
    stream.write_all(&(bytes.len() as u32).to_be_bytes())?;
    stream.write_all(&bytes)?;
    Ok(())
}

fn read<T: serde::de::DeserializeOwned>(stream: &mut UnixStream, budget: Duration) -> Result<T> {
    let deadline = Instant::now() + budget;
    let mut header = [0; 4];
    read_before(stream, &mut header, deadline)?;
    let length = u32::from_be_bytes(header) as usize;
    ensure!(
        length > 0 && length <= MAX_FRAME,
        "invalid worker frame length"
    );
    let mut bytes = vec![0; length];
    read_before(stream, &mut bytes, deadline)?;
    Ok(serde_json::from_slice(&bytes)?)
}

fn read_before(stream: &mut UnixStream, mut bytes: &mut [u8], deadline: Instant) -> Result<()> {
    while !bytes.is_empty() {
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .context("worker frame deadline exceeded")?;
        ensure!(!remaining.is_zero(), "worker frame deadline exceeded");
        stream.set_read_timeout(Some(remaining))?;
        match stream.read(bytes) {
            Ok(0) => bail!("worker connection ended before a complete frame"),
            Ok(count) => bytes = &mut bytes[count..],
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}
