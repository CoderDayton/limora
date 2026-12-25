//! Moves the core, and each session's worker, into a systemd user unit of its
//! own. A process stays in the unit of whatever launched it, so a core started
//! from a terminal app or the window would otherwise put every session in that
//! app's unit: counted in its memory, and ended if that unit is killed. A unit
//! per session also means a killer that ends whole units under memory
//! pressure, such as systemd-oomd, ends only the session using the memory. A
//! session's unit is delegated to its worker, which sets its limits there.
//! macOS has no such units: everything stays where it started.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::worker::group::Group;

const MOVE_WAIT: Duration = Duration::from_millis(500);

/// The transient scope's name for the `kind` process with this pid.
fn name(kind: &str, pid: u32) -> String {
    format!("limora-{kind}-{pid}.scope")
}

/// `busctl` arguments asking the user's systemd to start `unit` as a scope
/// holding `pids`, which manage its control group themselves if `delegate`.
fn start_scope(unit: &str, description: &str, delegate: bool, pids: &[u32]) -> Vec<String> {
    let mut args: Vec<String> = [
        "--user",
        "--timeout=2",
        "call",
        "org.freedesktop.systemd1",
        "/org/freedesktop/systemd1",
        "org.freedesktop.systemd1.Manager",
        "StartTransientUnit",
        "ssa(sv)a(sa(sv))",
        unit,
        "fail",
        "4",
        "Description",
        "s",
        description,
        // A killed core leaves no failed unit behind.
        "CollectMode",
        "s",
        "inactive-or-failed",
        "Delegate",
        "b",
        if delegate { "true" } else { "false" },
        "PIDs",
        "au",
    ]
    .map(str::to_owned)
    .into();
    args.push(pids.len().to_string());
    args.extend(pids.iter().map(u32::to_string));
    args.push("0".into());
    args
}

/// Move this process into its own scope. Best effort: without systemd or a
/// user bus the core runs where it was started. Debug builds stay put, so a
/// test run's cores and sessions keep the limits of the unit running it.
pub fn detach() {
    if cfg!(any(debug_assertions, target_os = "macos")) {
        return;
    }
    if !enter(&name("core", std::process::id()), "Limora core", false) {
        eprintln!("limora core: staying in the launcher's unit (no systemd user bus)");
    }
}

/// Move this worker into a unit of its own, split for limits on what it runs.
/// An error says why there can be none; the session runs without.
pub(crate) fn isolate(session: &Path) -> Result<Group, String> {
    if let Some(reason) = crate::caps::UNAVAILABLE {
        return Err(reason.into());
    }
    if cfg!(debug_assertions) {
        return Err("a debug build does not limit sessions".into());
    }
    let unit = name("session", std::process::id());
    let description = format!("Limora session {}", session.display());
    if !enter(&unit, &description, true) {
        eprintln!("staying in the core's unit (no systemd user bus)");
        return Err("it needs systemd's user session".into());
    }
    let deadline = Instant::now() + MOVE_WAIT;
    while !inside(&unit) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(2));
    }
    std::fs::read_to_string("/proc/self/cgroup")
        .ok()
        .and_then(|groups| folder(&groups, &unit))
        .ok_or_else(|| "it needs control groups version 2".to_owned())
        .and_then(|folder| Group::split(folder).map_err(|error| error.to_string()))
        .inspect_err(|error| eprintln!("no control groups for limits: {error}"))
}

/// The version 2 folder of `unit` in the text of `/proc/self/cgroup`.
fn folder(groups: &str, unit: &str) -> Option<PathBuf> {
    let path = groups.lines().find_map(|line| line.strip_prefix("0::/"))?;
    let folder = Path::new("/sys/fs/cgroup").join(path);
    (path.ends_with(unit) && folder.is_dir()).then_some(folder)
}

fn enter(unit: &str, description: &str, delegate: bool) -> bool {
    let pids = [std::process::id()];
    Command::new("busctl")
        .args(start_scope(unit, description, delegate, &pids))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

fn inside(unit: &str) -> bool {
    let suffix = format!("/{unit}");
    std::fs::read_to_string("/proc/self/cgroup")
        .is_ok_and(|groups| groups.lines().any(|line| line.ends_with(&suffix)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asks_for_a_scope_holding_the_pids() {
        let args = start_scope(&name("core", 42), "Limora core", true, &[42, 7]);
        assert_eq!(args[8], "limora-core-42.scope");
        assert_eq!(args[9], "fail");
        assert_eq!(args[13], "Limora core");
        assert_eq!(&args[17..20], ["Delegate", "b", "true"]);
        assert_eq!(&args[21..], ["au", "2", "42", "7", "0"]);
        assert_eq!(name("session", 9), "limora-session-9.scope");
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn knows_the_unit_it_runs_in() {
        let groups = std::fs::read_to_string("/proc/self/cgroup").unwrap();
        let own = groups
            .lines()
            .find_map(|line| line.strip_prefix("0::"))
            .and_then(|path| path.rsplit('/').next())
            .unwrap();
        assert!(inside(own));
        assert!(!inside("limora-session-0.scope"));
    }
}
