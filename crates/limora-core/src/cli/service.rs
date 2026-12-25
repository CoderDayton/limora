//! Starting and stopping the core process.
#[cfg(not(target_os = "macos"))]
use std::os::unix::fs::MetadataExt;
use std::os::unix::{net::UnixStream, process::CommandExt};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};

use crate::coordinator::CORE_SOCKET;

/// How long a core gets to come up or go away.
const PATIENCE: Duration = Duration::from_secs(5);

/// The running core's pid: the process holding the root's lock.
pub fn running(root: &Path) -> Result<Option<u32>> {
    let lock = root.join("core.lock");
    let Ok(file) = std::fs::File::open(&lock) else {
        return Ok(None);
    };
    #[cfg(not(target_os = "macos"))]
    let metadata = file.metadata()?;
    let deadline = Instant::now() + Duration::from_millis(100);
    loop {
        if file.try_lock().is_ok() {
            return Ok(None);
        }
        #[cfg(not(target_os = "macos"))]
        let holder = holder(metadata.dev(), metadata.ino())?;
        #[cfg(target_os = "macos")]
        let holder = listener(&root.join(CORE_SOCKET));
        if let Some(pid) = holder {
            return Ok(Some(pid));
        }
        // During exit /proc can lose the holder's descriptors before
        // the kernel releases its lock. Let that transition finish.
        if Instant::now() >= deadline {
            bail!("{} is locked, but by no process found", lock.display());
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The pid holding a flock on the file with this device and inode, from
/// `/proc/locks` lines like `1: FLOCK ADVISORY WRITE 4242 00:1b:9876 0 EOF`.
#[cfg(target_os = "linux")]
fn holder(device: u64, inode: u64) -> Result<Option<u32>> {
    let (major, minor) = (nix::sys::stat::major(device), nix::sys::stat::minor(device));
    let locks = std::fs::read_to_string("/proc/locks")?;
    Ok(locks.lines().find_map(|line| {
        let fields: Vec<&str> = line.split_whitespace().collect();
        let id: Vec<&str> = fields.get(5)?.split(':').collect();
        let [maj, min, ino] = id[..] else { return None };
        if fields.get(1) != Some(&"FLOCK") || ino.parse::<u64>().ok()? != inode {
            return None;
        }
        let pid = fields.get(4)?.parse().ok()?;
        let same_device = u64::from_str_radix(maj, 16).ok()? == major
            && u64::from_str_radix(min, 16).ok()? == minor;
        (same_device || mapped_holder(pid, device, inode, &fields)).then_some(pid)
    }))
}

/// Btrfs subvolumes can report a different st_dev from the superblock
/// device in /proc/locks. Confirm both the file identity and the lock on
/// the holder's descriptor before accepting such a device mismatch.
#[cfg(target_os = "linux")]
fn mapped_holder(pid: u32, device: u64, inode: u64, lock: &[&str]) -> bool {
    let Ok(entries) = std::fs::read_dir(format!("/proc/{pid}/fd")) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let Ok(metadata) = std::fs::metadata(entry.path()) else {
            return false;
        };
        if metadata.dev() != device || metadata.ino() != inode {
            return false;
        }
        let Ok(info) = std::fs::read_to_string(
            Path::new(&format!("/proc/{pid}/fdinfo")).join(entry.file_name()),
        ) else {
            return false;
        };
        info.lines().any(|line| {
            line.strip_prefix("lock:").is_some_and(|description| {
                description
                    .split_whitespace()
                    .skip(1)
                    .eq(lock.iter().copied().skip(1))
            })
        })
    })
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn holder(_: u64, _: u64) -> Result<Option<u32>> {
    bail!("finding the core's process is only supported on Linux and macOS")
}

/// The pid listening on the core's socket: macOS does not say who holds a
/// lock, and only the lock's holder makes the socket.
#[cfg(target_os = "macos")]
fn listener(socket: &Path) -> Option<u32> {
    use nix::sys::socket::{getsockopt, sockopt::LocalPeerPid};
    let stream = UnixStream::connect(socket).ok()?;
    let pid = getsockopt(&stream, LocalPeerPid).ok()?;
    u32::try_from(pid).ok().filter(|pid| *pid > 0)
}

/// Ask the core to exit and wait until it has. Workers, and so shells,
/// run in their own sessions and keep running.
pub fn stop(root: &Path) -> Result<u32> {
    let pid = running(root)?.context("the core is not running")?;
    let target = nix::unistd::Pid::from_raw(i32::try_from(pid)?);
    nix::sys::signal::kill(target, nix::sys::signal::Signal::SIGTERM)
        .with_context(|| format!("stop the core (pid {pid})"))?;
    let deadline = Instant::now() + PATIENCE;
    while running(root)?.is_some() {
        if Instant::now() > deadline {
            bail!("the core (pid {pid}) did not exit; `kill -9 {pid}` ends it");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(pid)
}

/// Start `lc serve` in the background with this binary and wait until it answers.
pub fn start(root: &Path) -> Result<u32> {
    spawn(&std::env::current_exe()?, root)?;
    running(root)?.context("the core started but holds no lock")
}

/// Start `CORE serve --root ROOT` detached, and wait for its socket.
pub fn spawn(core: &Path, root: &Path) -> Result<()> {
    let socket = root.join(CORE_SOCKET);
    Command::new(core)
        .arg("serve")
        .arg("--root")
        .arg(root)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .with_context(|| format!("start the core with {}", core.display()))?;
    let deadline = Instant::now() + PATIENCE;
    while Instant::now() < deadline {
        if UnixStream::connect(&socket).is_ok() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    bail!(
        "the core did not start; run `lc serve --root {}` to see why",
        root.display()
    )
}
