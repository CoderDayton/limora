use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::WORKER_SOCKET;
use crate::caps::Caps;
use crate::limits::limits;
use crate::terminal::{Ground, Size};

const VERSION: u16 = 1;
/// An input expires when the PTY has accepted none of it for this long; what
/// it has not taken is dropped and the input is reported `partial`. An input
/// behind another starts this clock when it reaches the front.
pub const INPUT_STALL: Duration = Duration::from_secs(2);
/// The most one input may take from reaching the front, however steadily the
/// PTY accepts it.
pub const INPUT_CAP: Duration = Duration::from_secs(30);
/// How long the worker holds a connection for an input's answer: the cap
/// and a margin.
pub const INPUT_REPLY: Duration = Duration::from_secs(35);
/// Whole-exchange budget for a request.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(3);
/// Whole-exchange budget for an input, past [`INPUT_REPLY`].
const INPUT_REQUEST_TIMEOUT: Duration = Duration::from_secs(40);
/// What a client allows the coordinator for an input, past its own
/// `INPUT_REQUEST_TIMEOUT` exchange with the worker.
pub const INPUT_CONTROL_TIMEOUT: Duration = Duration::from_secs(45);

#[derive(Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    Status,
    Input {
        id: String,
        bytes: Vec<u8>,
    },
    Receipt {
        id: String,
    },
    Resize {
        size: Size,
    },
    /// The attached window's cell size in pixels, for Kitty images.
    CellSize {
        width: u16,
        height: u16,
    },
    /// The attached window's text and background colours, for programs that
    /// ask the terminal for them.
    Ground {
        ground: Ground,
    },
    /// What the session's programs may use from now on.
    Limit {
        limit: Caps,
    },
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
        UnixStream::connect(directory.join(WORKER_SOCKET)).context("connect to session worker")?;
    let timeout = if matches!(request, Request::Input { .. }) {
        INPUT_REQUEST_TIMEOUT
    } else {
        REQUEST_TIMEOUT
    };
    exchange(&mut stream, request, Instant::now() + timeout)
}

/// Sample status within one absolute budget, including connect and frame I/O.
/// Nonblocking connect also bounds probes when a stopped owner's backlog fills.
pub(crate) fn sample_status(directory: &Path, deadline: Instant) -> Result<Value> {
    use nix::sys::socket::{AddressFamily, SockFlag, SockType, UnixAddr, connect, socket};

    remaining(deadline)?;
    let address = UnixAddr::new(&directory.join(WORKER_SOCKET))?;
    #[cfg(not(target_os = "macos"))]
    let flags = SockFlag::SOCK_NONBLOCK | SockFlag::SOCK_CLOEXEC;
    #[cfg(target_os = "macos")]
    let flags = SockFlag::empty();
    let socket =
        socket(AddressFamily::Unix, SockType::Stream, flags, None).map_err(std::io::Error::from)?;
    #[cfg(target_os = "macos")]
    {
        use nix::fcntl::{FcntlArg, FdFlag, fcntl};
        fcntl(&socket, FcntlArg::F_SETFD(FdFlag::FD_CLOEXEC)).map_err(std::io::Error::from)?;
    }
    let mut stream = UnixStream::from(socket);
    #[cfg(target_os = "macos")]
    stream.set_nonblocking(true)?;
    let connection = connect(stream.as_raw_fd(), &address);
    match connection {
        Ok(()) => {}
        Err(nix::errno::Errno::EINPROGRESS) => {
            let mut poll = nix::libc::pollfd {
                fd: stream.as_raw_fd(),
                events: nix::libc::POLLOUT,
                revents: 0,
            };
            loop {
                let millis = remaining(deadline)?.as_millis().clamp(1, i32::MAX as u128) as i32;
                // The descriptor and poll storage remain valid for this call.
                let result = unsafe { nix::libc::poll(&mut poll, 1, millis) };
                if result > 0 {
                    break;
                }
                if result == 0 {
                    bail!("worker status connection deadline exceeded");
                }
                let error = std::io::Error::last_os_error();
                if error.kind() != std::io::ErrorKind::Interrupted {
                    return Err(error.into());
                }
            }
            if let Some(error) = stream.take_error()? {
                return Err(error.into());
            }
        }
        Err(error) => return Err(std::io::Error::from(error).into()),
    }
    stream.set_nonblocking(false)?;
    exchange(&mut stream, Request::Status, deadline)
}

fn exchange(stream: &mut UnixStream, request: Request, deadline: Instant) -> Result<Value> {
    let bytes = encode(&Envelope {
        version: VERSION,
        request,
    })?;
    write_before(stream, &(bytes.len() as u32).to_be_bytes(), deadline)?;
    write_before(stream, &bytes, deadline)?;
    let response: Response = read_until(stream, deadline, false)?;
    ensure!(response.version == VERSION, "incompatible worker protocol");
    if let Some(error) = response.error {
        bail!("{error}");
    }
    response.value.context("worker returned no result")
}

pub fn receive(stream: &mut UnixStream) -> Result<Request> {
    // 250 ms for the header and first bytes, plus 125 ms per MiB of body.
    let envelope: Envelope = read_until(stream, Instant::now() + Duration::from_millis(250), true)?;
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
    let bytes = encode(value)?;
    stream.write_all(&(bytes.len() as u32).to_be_bytes())?;
    stream.write_all(&bytes)?;
    Ok(())
}

fn encode(value: &impl Serialize) -> Result<Vec<u8>> {
    let bytes = serde_json::to_vec(value)?;
    ensure!(
        bytes.len() <= limits().worker_frame,
        "worker message of {} bytes exceeds the {}-byte limit",
        bytes.len(),
        limits().worker_frame
    );
    Ok(bytes)
}

fn read_until<T: serde::de::DeserializeOwned>(
    stream: &mut UnixStream,
    deadline: Instant,
    scaled: bool,
) -> Result<T> {
    let mut header = [0; 4];
    read_before(stream, &mut header, deadline)?;
    let length = u32::from_be_bytes(header) as usize;
    ensure!(
        length > 0 && length <= limits().worker_frame,
        "worker frame length {length} is outside 1..={}",
        limits().worker_frame
    );
    let deadline = if scaled {
        deadline + crate::limits::body_time(length)
    } else {
        deadline
    };
    // Grow as bytes arrive: a claimed length costs nothing until it is sent.
    let bytes = crate::limits::read_growing(length, |part| read_before(stream, part, deadline))?;
    Ok(serde_json::from_slice(&bytes)?)
}

fn read_before(stream: &mut UnixStream, mut bytes: &mut [u8], deadline: Instant) -> Result<()> {
    while !bytes.is_empty() {
        time_limit(stream.set_read_timeout(Some(remaining(deadline)?)))?;
        match stream.read(bytes) {
            Ok(0) => bail!("worker connection ended before a complete frame"),
            Ok(count) => bytes = &mut bytes[count..],
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

/// The outcome of setting a socket's timeout. macOS refuses once the other
/// side has closed; nothing blocks then, and what it sent can still be read.
pub(crate) fn time_limit(set: std::io::Result<()>) -> std::io::Result<()> {
    match set {
        Err(error)
            if cfg!(target_os = "macos") && error.raw_os_error() == Some(nix::libc::EINVAL) =>
        {
            Ok(())
        }
        set => set,
    }
}

fn remaining(deadline: Instant) -> Result<Duration> {
    let remaining = deadline
        .checked_duration_since(Instant::now())
        .context("worker frame deadline exceeded")?;
    ensure!(!remaining.is_zero(), "worker frame deadline exceeded");
    Ok(remaining)
}

fn write_before(stream: &mut UnixStream, mut bytes: &[u8], deadline: Instant) -> Result<()> {
    while !bytes.is_empty() {
        time_limit(stream.set_write_timeout(Some(remaining(deadline)?)))?;
        match stream.write(bytes) {
            Ok(0) => bail!("worker connection ended before a complete frame"),
            Ok(count) => bytes = &bytes[count..],
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn status_sampling_does_not_block_on_a_full_accept_queue() -> Result<()> {
        let root = tempfile::tempdir()?;
        let listener = std::os::unix::net::UnixListener::bind(root.path().join("worker.sock"))?;
        nix::sys::socket::listen(&listener, nix::sys::socket::Backlog::new(0)?)?;
        let _queued = UnixStream::connect(root.path().join("worker.sock"))?;
        let start = Instant::now();
        assert!(sample_status(root.path(), start + Duration::from_millis(100)).is_err());
        assert!(start.elapsed() < Duration::from_millis(500));
        Ok(())
    }
}
