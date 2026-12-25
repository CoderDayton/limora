use super::Space;
use crate::terminal::status::Records;
use limora_core::agents;
use limora_core::api::{Recording, RecordingState};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::OnceLock,
    time::{Duration, SystemTime},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// The worker answers and the program runs.
    Live,
    /// The program exited; the recording stays readable.
    Ended,
    /// The worker is gone but its recording survives (for example after reboot).
    Recovered,
}

#[derive(Clone, Debug)]
pub struct Session {
    /// Recording directory name; unique even when recordings share an id.
    pub selector: String,
    /// Session id; a selector is unique even where ids repeat.
    pub id: String,
    pub program: String,
    pub cwd: PathBuf,
    /// Where the session started.
    start: PathBuf,
    pub state: State,
    /// An interactive shell rather than a program or script run through one.
    shell: bool,
    /// The live program's local process id.
    pub pid: Option<u32>,
    /// The program in front on its terminal, such as `claude` inside `zsh`.
    pub foreground: Option<String>,
    /// What programs in it report through OSC 7501.
    pub status: Records,
    /// The window title the program last set, such as an agent's
    /// conversation title; empty when none.
    pub title: String,
    pub(super) created: SystemTime,
}

impl Session {
    /// Time since the session was created.
    pub fn age(&self) -> Duration {
        self.created.elapsed().unwrap_or_default()
    }

    /// Whether the session is an interactive shell. An ended shell has
    /// nothing worth reviewing, unlike an agent's finished run.
    pub fn is_shell(&self) -> bool {
        self.shell
    }
}

/// A shell with only options, none of them `-c` (see the core's rule).
fn interactive_shell(program: &str, args: &[&str]) -> bool {
    agents::interactive_shell(program, args, login_shell())
}

/// The login shell's name (`$SHELL`'s file name), read once.
pub fn login_shell() -> Option<&'static str> {
    static LOGIN: OnceLock<Option<String>> = OnceLock::new();
    LOGIN
        .get_or_init(|| {
            let shell = std::env::var("SHELL").ok()?;
            Some(Path::new(&shell).file_name()?.to_str()?.to_owned())
        })
        .as_deref()
}

/// Where each live shell is shown to be. A shell passes through other
/// folders while it starts or runs a script (zinit `cd`s into each plugin),
/// so a folder shows once the shell has stayed there for [`SETTLE`]. Shared
/// across refreshes.
#[derive(Default)]
pub struct Cwds {
    seen: HashMap<String, Seen>,
}

struct Seen {
    shown: PathBuf,
    next: PathBuf,
    since: SystemTime,
}

pub const SETTLE: Duration = Duration::from_millis(500);
/// A shell this young may still be starting up.
const YOUNG: Duration = Duration::from_secs(10);

impl Cwds {
    /// The folder to show for session `selector`, now in `cwd`.
    pub fn observe(
        &mut self,
        selector: &str,
        start: &Path,
        cwd: &Path,
        created: SystemTime,
        now: SystemTime,
    ) -> PathBuf {
        let seen = self.seen.entry(selector.to_owned()).or_insert_with(|| {
            let young = now.duration_since(created).map_or(true, |age| age < YOUNG);
            Seen {
                shown: if young { start } else { cwd }.to_owned(),
                next: cwd.to_owned(),
                since: now,
            }
        });
        if seen.next != cwd {
            seen.next = cwd.to_owned();
            seen.since = now;
        }
        let held = now.duration_since(seen.since).unwrap_or_default();
        if seen.next != seen.shown && held >= SETTLE {
            seen.shown = seen.next.clone();
        }
        seen.shown.clone()
    }

    pub fn retain(&mut self, keep: impl Fn(&str) -> bool) {
        self.seen.retain(|selector, _| keep(selector));
    }
}

/// Show each live session's settled folder rather than where it is passing.
pub(super) fn settle(spaces: &mut [Space], cwds: &std::sync::Mutex<Cwds>) {
    let mut cwds = cwds
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let now = SystemTime::now();
    let mut live = HashSet::new();
    for session in spaces.iter_mut().flat_map(|space| &mut space.sessions) {
        if session.state == State::Live {
            session.cwd = cwds.observe(
                &session.selector,
                &session.start,
                &session.cwd,
                session.created,
                now,
            );
            live.insert(session.selector.clone());
        }
    }
    cwds.retain(|selector| live.contains(selector));
}

/// Each replaced session and the one that continues it.
pub(super) fn replaced(list: &[Recording]) -> std::collections::HashMap<String, String> {
    list.iter()
        .filter(|entry| entry.state() == RecordingState::Replaced)
        .filter_map(|entry| {
            let by = entry.last_process["replaced_by"].as_str()?;
            Some((entry.name.clone()?, by.to_owned()))
        })
        .collect()
}

pub(super) fn session(entry: &Recording) -> Option<Session> {
    let selector = entry.name.clone()?;
    let process = &entry.last_process;
    let state = match entry.state() {
        RecordingState::Live => State::Live,
        RecordingState::Lost => State::Recovered,
        RecordingState::Ended | RecordingState::Broken => State::Ended,
        // Continued in another session, which stands in for it everywhere.
        RecordingState::Replaced => return None,
    };
    let start = PathBuf::from(process["cwd"].as_str().unwrap_or("/"));
    // A live local child's directory follows `cd`; the start directory does not.
    let pid = process["child_pid"]
        .as_u64()
        .filter(|_| state == State::Live)
        .and_then(|pid| u32::try_from(pid).ok());
    let cwd = pid.and_then(process_cwd).unwrap_or_else(|| start.clone());
    let foreground = pid.and_then(foreground);
    let program = process["command"][0]
        .as_str()
        .map(|command| {
            Path::new(command)
                .file_name()
                .map_or(command.to_owned(), |name| name.to_string_lossy().into())
        })
        .unwrap_or_else(|| "terminal".into());
    let args: Vec<&str> = process["command"]
        .as_array()
        .into_iter()
        .flatten()
        .skip(1)
        .filter_map(Value::as_str)
        .collect();
    let shell = interactive_shell(&program, &args);
    let mut status: Records = serde_json::from_value(process["status"].clone()).unwrap_or_default();
    // Nothing still works or waits in a session whose program is gone.
    if state != State::Live {
        status.program_ended();
    }
    let created = entry
        .directory
        .as_ref()
        .and_then(|directory| std::fs::metadata(directory).ok())
        .and_then(|metadata| metadata.created().ok())
        .unwrap_or(SystemTime::UNIX_EPOCH);
    Some(Session {
        selector,
        id: entry.session_id.clone().unwrap_or_default(),
        program,
        cwd,
        start,
        state,
        shell,
        pid,
        foreground,
        status,
        title: process["title"].as_str().unwrap_or_default().to_owned(),
        created,
    })
}

/// The program in front on `pid`'s terminal: its foreground process group's
/// leader, by name.
pub fn foreground(pid: u32) -> Option<String> {
    let group = foreground_leader(pid)?;
    let cmdline = std::fs::read(format!("/proc/{group}/cmdline")).ok()?;
    agents::program_name(&cmdline)
}

/// The leader of the process group in front on `pid`'s terminal.
pub fn foreground_leader(pid: u32) -> Option<u32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    foreground_group(&stat)
}

/// `tpgid` from `/proc/PID/stat`, the sixth field after the bracketed name
/// (which may itself hold spaces and brackets).
fn foreground_group(stat: &str) -> Option<u32> {
    let group: i64 = agents::stat_field(stat, 5)?.parse().ok()?;
    u32::try_from(group).ok().filter(|group| *group > 0)
}

/// A local process's current directory, from /proc.
pub fn process_cwd(pid: u32) -> Option<PathBuf> {
    std::fs::read_link(format!("/proc/{pid}/cwd")).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_folder_shows_once_the_shell_stays_in_it() {
        let at = |ms: u64| SystemTime::UNIX_EPOCH + Duration::from_millis(1_000_000 + ms);
        let (start, plugin, src) = (Path::new("/a"), Path::new("/zinit/p"), Path::new("/src"));
        let mut cwds = Cwds::default();
        // A new shell passing through a plugin folder keeps its start folder.
        assert_eq!(cwds.observe("s", start, plugin, at(0), at(100)), start);
        assert_eq!(cwds.observe("s", start, start, at(0), at(300)), start);
        assert_eq!(cwds.observe("s", start, start, at(0), at(3_000)), start);
        // A cd shows once it has held.
        assert_eq!(cwds.observe("s", start, src, at(0), at(4_000)), start);
        assert_eq!(cwds.observe("s", start, src, at(0), at(4_600)), src);
        // A shell first seen long after it started shows where it is.
        assert_eq!(cwds.observe("old", start, src, at(0), at(60_000)), src);
        cwds.retain(|selector| selector == "old");
        assert_eq!(cwds.observe("s", start, plugin, at(0), at(5_000)), start);
    }

    #[test]
    fn foreground_group_reads_past_a_name_with_brackets() {
        let stat = "1234 (my (odd) prog) S 1 1234 1234 34816 5678 4194560 0 0";
        assert_eq!(foreground_group(stat), Some(5678));
        assert_eq!(foreground_group("1 (init) S 0 1 1 0 -1 4194560"), None);
    }

    #[test]
    fn only_shells_without_a_command_count_as_interactive() {
        assert!(interactive_shell("zsh", &[]));
        assert!(interactive_shell("bash", &["-l", "--norc"]));
        assert!(!interactive_shell("sh", &["-c", "agent run"]));
        assert!(!interactive_shell("bash", &["-lc", "agent"]));
        assert!(!interactive_shell("bash", &["script.sh"]));
        assert!(!interactive_shell("claude", &[]));
    }

    #[test]
    fn sessions_distinguish_live_ended_and_recovered() {
        let entry = |connected: bool, phase: &str| {
            json!({ "name": "s", "connected": connected,
                "last_process": { "phase": phase, "cwd": "/tmp", "command": ["/usr/bin/zsh"] } })
        };
        let session = |value: Value| session(&serde_json::from_value(value).unwrap());
        assert_eq!(session(entry(true, "running")).unwrap().state, State::Live);
        assert_eq!(
            session(entry(false, "running")).unwrap().state,
            State::Recovered
        );
        assert_eq!(session(entry(true, "exited")).unwrap().state, State::Ended);
        assert_eq!(session(entry(false, "failed")).unwrap().state, State::Ended);
        assert_eq!(session(entry(true, "running")).unwrap().program, "zsh");
    }

    #[test]
    fn only_a_live_session_keeps_working_statuses() {
        let entry = |connected: bool| {
            json!({ "name": "s", "connected": connected, "last_process": {
                "phase": "running", "cwd": "/tmp", "command": ["/usr/bin/zsh"],
                "status": { "": { "state": "working", "at": 1 },
                            "review": { "state": "done", "at": 2 } } } })
        };
        let ids = |connected| -> Vec<String> {
            let session = session(&serde_json::from_value(entry(connected)).unwrap()).unwrap();
            session.status.iter().map(|(id, _)| id.to_owned()).collect()
        };
        assert_eq!(ids(true), ["", "review"]);
        // After a reboot nothing can still be working; the result stays.
        assert_eq!(ids(false), ["review"]);
    }
}
