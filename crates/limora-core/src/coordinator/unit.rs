//! Moves the core, and each session's worker, into a systemd user unit of its
//! own. A process stays in the unit of whatever launched it, so a core started
//! from a terminal app or the window would otherwise put every session in that
//! app's unit: counted in its memory, and ended if that unit is killed. A unit
//! per session also means a killer that ends whole units under memory
//! pressure, such as systemd-oomd, ends only the session using the memory.

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const MOVE_WAIT: Duration = Duration::from_millis(500);

/// The transient scope's name for the `kind` process with this pid.
fn name(kind: &str, pid: u32) -> String {
    format!("limora-{kind}-{pid}.scope")
}

/// `busctl` arguments asking the user's systemd to start `unit` as a scope
/// holding `pids`.
fn start_scope(unit: &str, description: &str, pids: &[u32]) -> Vec<String> {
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
        "3",
        "Description",
        "s",
        description,
        // A killed core leaves no failed unit behind.
        "CollectMode",
        "s",
        "inactive-or-failed",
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
    if cfg!(debug_assertions) {
        return;
    }
    if !enter(&name("core", std::process::id()), "Limora core") {
        eprintln!("limora core: staying in the launcher's unit (no systemd user bus)");
    }
}

pub(crate) fn isolate(session: &Path) {
    if cfg!(debug_assertions) {
        return;
    }
    let unit = name("session", std::process::id());
    let description = format!("Limora session {}", session.display());
    if !enter(&unit, &description) {
        eprintln!("staying in the core's unit (no systemd user bus)");
        return;
    }
    let deadline = Instant::now() + MOVE_WAIT;
    while !inside(&unit) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn enter(unit: &str, description: &str) -> bool {
    Command::new("busctl")
        .args(start_scope(unit, description, &[std::process::id()]))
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
        let args = start_scope(&name("core", 42), "Limora core", &[42, 7]);
        assert_eq!(args[8], "limora-core-42.scope");
        assert_eq!(args[9], "fail");
        assert_eq!(args[13], "Limora core");
        assert_eq!(&args[18..], ["au", "2", "42", "7", "0"]);
        assert_eq!(name("session", 9), "limora-session-9.scope");
    }

    #[test]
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
