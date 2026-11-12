//! Moves the core into a systemd user unit of its own. A process stays in the
//! unit of whatever launched it, so a core started from a terminal app or the
//! window would otherwise put every session in that app's unit: counted in
//! its memory, and ended if that unit is killed. Workers the core starts
//! inherit the new unit.

use std::process::{Command, Stdio};

/// The transient scope's name for the core with this pid.
fn name(pid: u32) -> String {
    format!("limora-core-{pid}.scope")
}

/// `busctl` arguments asking the user's systemd to start `unit` as a scope
/// holding `pids`.
fn start_scope(unit: &str, pids: &[u32]) -> Vec<String> {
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
        "Limora core and its sessions",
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
    let pid = std::process::id();
    let moved = Command::new("busctl")
        .args(start_scope(&name(pid), &[pid]))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success());
    if !moved {
        eprintln!("limora core: staying in the launcher's unit (no systemd user bus)");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asks_for_a_scope_holding_the_pids() {
        let args = start_scope(&name(42), &[42, 7]);
        assert_eq!(args[8], "limora-core-42.scope");
        assert_eq!(args[9], "fail");
        assert_eq!(&args[18..], ["au", "2", "42", "7", "0"]);
    }
}
