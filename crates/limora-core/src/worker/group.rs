//! The control groups inside a session's unit: `worker` for the worker and
//! `programs` for the shell and all it starts. Limits go on `programs`, so
//! running out of memory there never ends the worker or its recording.

use std::fs::{self, File};
use std::io;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, ensure};

use crate::caps::{Caps, show_bytes};

/// Length of a CPU accounting period, in microseconds.
const PERIOD: f64 = 100_000.;
/// How often to look for a stopped program while the terminal is quiet.
const KILL_CHECK: Duration = Duration::from_secs(1);

/// Holds a session's programs to its [`Caps`].
pub(crate) struct Limiter {
    /// Why there is no group to put a limit on, if there is none.
    group: Result<Group, String>,
    /// What is in force.
    caps: Caps,
    /// Watched while there is a memory limit.
    kills: Option<Kills>,
    checked: Instant,
}

impl Limiter {
    pub(crate) fn new(group: Result<Group, String>) -> Self {
        Self {
            group,
            caps: Caps::default(),
            kills: None,
            checked: Instant::now(),
        }
    }

    pub(crate) fn caps(&self) -> &Caps {
        &self.caps
    }

    /// Put `caps` in force, or leave what is on an error.
    pub(crate) fn set(&mut self, caps: Caps) -> Result<()> {
        caps.validate()?;
        if caps == self.caps {
            return Ok(());
        }
        let group = self.group.as_ref().map_err(|reason| anyhow!("{reason}"))?;
        // Counted from before the limit, which may stop a program at once.
        let kills = self.kills.take().or_else(|| group.kills());
        let applied = group.apply(&caps);
        if applied.is_ok() {
            self.caps = caps;
        } else {
            let _ = group.apply(&self.caps);
        }
        self.kills = kills.filter(|_| self.caps.memory.is_some());
        applied
    }

    /// Run `spawn` so that what it starts is held to the limit from its
    /// first instruction.
    pub(crate) fn spawning<T>(&self, spawn: impl FnOnce() -> T) -> Result<T> {
        match &self.group {
            Ok(group) => group.spawning(spawn),
            Err(_) => Ok(spawn()),
        }
    }

    /// What to tell the user when a program was stopped at the limit since
    /// [`Self::told`]. Without `now` it looks once a [`KILL_CHECK`].
    pub(crate) fn stopped(&mut self, now: bool) -> Option<String> {
        let kills = self.kills.as_ref()?;
        if !now && self.checked.elapsed() < KILL_CHECK {
            return None;
        }
        self.checked = Instant::now();
        let limit = show_bytes(self.caps.memory?);
        kills
            .fresh()
            .then(|| format!("stopped a program at the {limit} memory limit"))
    }

    pub(crate) fn told(&mut self) {
        if let Some(kills) = &mut self.kills {
            kills.noted();
        }
    }
}

#[derive(Debug)]
pub(crate) struct Group {
    worker: PathBuf,
    programs: PathBuf,
}

impl Group {
    /// Split the unit at `unit`, which this process is in and may manage.
    pub(crate) fn split(unit: PathBuf) -> io::Result<Self> {
        let group = Self {
            worker: unit.join("worker"),
            programs: unit.join("programs"),
        };
        fs::create_dir(&group.worker)?;
        fs::create_dir(&group.programs)?;
        // Controllers can only be handed down by a group with no processes.
        enter(&group.worker)?;
        // One at a time: a system may offer only some. `apply` reports it.
        for controller in ["+memory", "+cpu"] {
            let _ = fs::write(unit.join("cgroup.subtree_control"), controller);
        }
        // When the whole machine runs out, a session still ends as one.
        let _ = fs::write(unit.join("memory.oom.group"), "1");
        Ok(group)
    }

    /// Run `spawn` with this process in the programs' group, so what it
    /// starts is there from its first instruction.
    fn spawning<T>(&self, spawn: impl FnOnce() -> T) -> Result<T> {
        enter(&self.programs).context("enter the programs' control group")?;
        let spawned = spawn();
        enter(&self.worker).context("leave the programs' control group")?;
        Ok(spawned)
    }

    /// Put `caps` in force in place of what was.
    fn apply(&self, caps: &Caps) -> Result<()> {
        // Without this the programs would go on in swap, past the limit.
        let swap = if caps.memory.is_some() { "0" } else { "max" };
        match self.set("memory.swap.max", swap) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                return Err(error).context("limit the session's swap");
            }
            _ => {}
        }
        let memory = caps.memory.map(|bytes| bytes.to_string());
        let quota = caps.cpu.map(|cpus| format!("{:.0}", cpus * PERIOD));
        for (name, value, what) in [
            ("memory.max", memory, "memory"),
            ("cpu.max", quota, "CPU use"),
        ] {
            let limited = value.is_some();
            let mut text = value.unwrap_or_else(|| "max".into());
            if name == "cpu.max" {
                text.push_str(&format!(" {PERIOD}"));
            }
            match self.set(name, &text) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => ensure!(
                    !limited,
                    "this system does not let a session limit its {what}"
                ),
                result => result.with_context(|| format!("limit the session's {what}"))?,
            }
        }
        Ok(())
    }

    fn set(&self, name: &str, value: &str) -> io::Result<()> {
        // Never created: a missing file means the controller is missing.
        let file = File::options().write(true).open(self.programs.join(name))?;
        file.write_all_at(value.as_bytes(), 0)
    }

    fn kills(&self) -> Option<Kills> {
        let file = File::open(self.programs.join("memory.events")).ok()?;
        let mut kills = Kills { file, seen: 0 };
        kills.seen = kills.count()?;
        Some(kills)
    }
}

/// Counts the programs the kernel ended for want of memory.
struct Kills {
    file: File,
    seen: u64,
}

impl Kills {
    /// Whether there were any since [`Self::noted`].
    fn fresh(&self) -> bool {
        self.count().is_some_and(|count| count > self.seen)
    }

    fn noted(&mut self) {
        self.seen = self.count().unwrap_or(self.seen);
    }

    fn count(&self) -> Option<u64> {
        let mut bytes = [0; 512];
        let length = self.file.read_at(&mut bytes, 0).ok()?;
        std::str::from_utf8(&bytes[..length])
            .ok()?
            .lines()
            .find_map(|line| line.strip_prefix("oom_kill "))?
            .parse()
            .ok()
    }
}

fn enter(group: &Path) -> io::Result<()> {
    let file = File::options()
        .write(true)
        .open(group.join("cgroup.procs"))?;
    // Zero is the writing process.
    file.write_all_at(b"0", 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group(folder: &Path, files: &[&str]) -> Group {
        let programs = folder.join("programs");
        fs::create_dir(&programs).unwrap();
        for name in files {
            fs::write(programs.join(name), "").unwrap();
        }
        Group {
            worker: folder.join("worker"),
            programs,
        }
    }

    #[test]
    fn limits_are_written_for_the_kernel_and_taken_off() {
        let folder = tempfile::tempdir().unwrap();
        let files = ["memory.max", "memory.swap.max", "cpu.max"];
        let group = group(folder.path(), &files);
        let read = || files.map(|name| fs::read_to_string(group.programs.join(name)).unwrap());
        let caps = Caps {
            memory: Some(1 << 30),
            cpu: Some(1.5),
        };
        group.apply(&caps).unwrap();
        assert_eq!(read(), ["1073741824", "0", "150000 100000"]);
        for name in files {
            fs::write(group.programs.join(name), "").unwrap();
        }
        group.apply(&Caps::default()).unwrap();
        assert_eq!(read(), ["max", "max", "max 100000"]);
    }

    #[test]
    fn a_missing_controller_fails_only_a_limit_that_needs_it() {
        let folder = tempfile::tempdir().unwrap();
        let group = group(folder.path(), &["memory.max"]);
        assert!(group.apply(&Caps::default()).is_ok());
        let memory = Caps {
            memory: Some(1 << 30),
            cpu: None,
        };
        assert!(group.apply(&memory).is_ok());
        let cpu = Caps {
            memory: None,
            cpu: Some(1.),
        };
        let error = group.apply(&cpu).unwrap_err().to_string();
        assert!(error.contains("CPU"), "{error}");
    }

    #[test]
    fn a_stopped_program_is_told_once() {
        let folder = tempfile::tempdir().unwrap();
        let group = group(folder.path(), &["memory.max", "memory.swap.max"]);
        let events = group.programs.join("memory.events");
        fs::write(&events, "oom 1\noom_kill 2\noom_group_kill 0\n").unwrap();
        let mut limiter = Limiter::new(Ok(group));
        let caps = |memory| Caps { memory, cpu: None };
        limiter.set(caps(Some(1 << 30))).unwrap();
        assert_eq!(limiter.stopped(true), None);
        fs::write(&events, "oom 2\noom_kill 3\noom_group_kill 0\n").unwrap();
        // A limit that cannot be applied changes nothing.
        let cpu = Caps {
            memory: None,
            cpu: Some(1.),
        };
        assert!(limiter.set(cpu).is_err());
        assert_eq!(*limiter.caps(), caps(Some(1 << 30)));
        let told = limiter.stopped(true);
        assert_eq!(
            told.as_deref(),
            Some("stopped a program at the 1 GiB memory limit")
        );
        limiter.told();
        assert_eq!(limiter.stopped(true), None);
        limiter.set(caps(None)).unwrap();
        fs::write(&events, "oom_kill 9\n").unwrap();
        assert_eq!(limiter.stopped(true), None);
    }
}
