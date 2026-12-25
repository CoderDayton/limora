use std::{
    io::{BufRead, BufReader},
    os::unix::{fs::PermissionsExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Mutex, PoisonError},
    thread,
    time::{Duration, Instant},
};

pub(crate) const DEFAULT_KEY: &str = "agents.default";
const PROBE_LIMIT: Duration = Duration::from_secs(5);
const PROBE_AGAIN: Duration = Duration::from_secs(60);
const PATH_MARK: &str = "__limora_path__=";

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Launcher {
    pub program: &'static str,
    pub label: &'static str,
    pub args_key: &'static str,
}

const fn launcher(program: &'static str, label: &'static str, args_key: &'static str) -> Launcher {
    Launcher {
        program,
        label,
        args_key,
    }
}

pub(crate) const LAUNCHERS: &[Launcher] = &[
    launcher("claude", "Claude Code", "agents.args.claude"),
    launcher("codex", "Codex", "agents.args.codex"),
    launcher("opencode", "OpenCode", "agents.args.opencode"),
    launcher("gemini", "Gemini CLI", "agents.args.gemini"),
    launcher("cursor-agent", "Cursor Agent", "agents.args.cursor"),
    launcher("copilot", "Copilot CLI", "agents.args.copilot"),
    launcher("amp", "Amp", "agents.args.amp"),
    launcher("droid", "Droid", "agents.args.droid"),
    launcher("qwen", "Qwen Code", "agents.args.qwen"),
    launcher("kimi", "Kimi", "agents.args.kimi"),
    launcher("crush", "Crush", "agents.args.crush"),
    launcher("goose", "Goose", "agents.args.goose"),
    launcher("aider", "Aider", "agents.args.aider"),
    launcher("hermes", "Hermes", "agents.args.hermes"),
    launcher("pi", "Pi", "agents.args.pi"),
    launcher("omp", "omp", "agents.args.omp"),
];

pub(crate) fn find(program: &str) -> Option<&'static Launcher> {
    LAUNCHERS
        .iter()
        .find(|launcher| launcher.program == program)
}

pub(crate) fn by_label(label: &str) -> Option<&'static Launcher> {
    LAUNCHERS.iter().find(|launcher| launcher.label == label)
}

pub(crate) fn command(launcher: &Launcher, args: &str) -> String {
    let args: String = args
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let args = args.trim();
    if args.is_empty() {
        format!("{}\r", launcher.program)
    } else {
        format!("{} {args}\r", launcher.program)
    }
}

pub(crate) fn preferred(
    installed: &[&'static Launcher],
    default: &str,
    last: Option<&str>,
) -> Option<&'static Launcher> {
    let installed_only = |launcher: &&'static Launcher| installed.contains(launcher);
    by_label(default)
        .filter(installed_only)
        .or_else(|| last.and_then(find).filter(installed_only))
        .or_else(|| installed.first().copied())
}

fn on_path(path: &str) -> Vec<&'static Launcher> {
    let dirs: Vec<PathBuf> = std::env::split_paths(path).collect();
    LAUNCHERS
        .iter()
        .filter(|launcher| dirs.iter().any(|dir| runnable(&dir.join(launcher.program))))
        .collect()
}

fn runnable(path: &Path) -> bool {
    path.metadata()
        .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

fn marked_path(output: &str) -> Option<&str> {
    output
        .lines()
        .rev()
        .find_map(|line| line.trim_end().strip_prefix(PATH_MARK))
}

pub(crate) fn login_path(shell: &str) -> Option<String> {
    login_path_within(shell, PROBE_LIMIT)
}

fn login_path_within(shell: &str, limit: Duration) -> Option<String> {
    let mut child = Command::new(shell)
        .args(["-l", "-i", "-c"])
        .arg(format!("printf '\\n{PATH_MARK}%s\\n' \"$PATH\""))
        .env_remove(limora_core::agents::SESSION_VAR)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .ok()?;
    let group = nix::unistd::Pid::from_raw(i32::try_from(child.id()).ok()?);
    let end_group = || {
        let _ = nix::sys::signal::killpg(group, nix::sys::signal::Signal::SIGKILL);
    };
    let stdout = child.stdout.take()?;
    let (send, output) = std::sync::mpsc::channel();
    thread::spawn(move || {
        let found = BufReader::new(stdout)
            .lines()
            .map_while(Result::ok)
            .find_map(|line| marked_path(&line).map(str::to_owned));
        let _ = send.send(found);
    });
    let deadline = Instant::now() + limit;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(20)),
            _ => {
                end_group();
                let _ = child.wait();
                return None;
            }
        }
    }
    let Ok(found) = output.recv_timeout(deadline.saturating_duration_since(Instant::now())) else {
        end_group();
        return None;
    };
    found
}

struct Probe {
    at: Instant,
    found: Vec<&'static Launcher>,
}

static PROBE: Mutex<Option<Probe>> = Mutex::new(None);

pub(crate) fn known() -> Option<Vec<&'static Launcher>> {
    let probe = PROBE.lock().unwrap_or_else(PoisonError::into_inner);
    probe.as_ref().map(|probe| probe.found.clone())
}

pub(crate) fn stale() -> bool {
    let probe = PROBE.lock().unwrap_or_else(PoisonError::into_inner);
    probe
        .as_ref()
        .is_none_or(|probe| probe.at.elapsed() >= PROBE_AGAIN)
}

pub(crate) fn installed() -> Vec<&'static Launcher> {
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into());
    let path = login_path(&shell)
        .or_else(|| std::env::var("PATH").ok())
        .unwrap_or_default();
    let found = on_path(&path);
    let mut probe = PROBE.lock().unwrap_or_else(PoisonError::into_inner);
    *probe = Some(Probe {
        at: Instant::now(),
        found: found.clone(),
    });
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    const LAST_USED: &str = "Last used";

    #[test]
    fn the_command_is_the_program_and_the_args_on_one_line() {
        let claude = find("claude").expect("claude");
        assert_eq!(command(claude, ""), "claude\r");
        assert_eq!(command(claude, "  --model opus "), "claude --model opus\r");
        assert_eq!(command(claude, "--a\n--b\r"), "claude --a --b\r");
    }

    #[test]
    fn launchers_have_unique_programs_labels_and_keys() {
        let mut seen = std::collections::HashSet::new();
        for launcher in LAUNCHERS {
            for (field, value) in [
                ("program", launcher.program),
                ("label", launcher.label),
                ("key", launcher.args_key),
            ] {
                assert!(seen.insert((field, value)), "{field} {value} twice");
            }
            assert!(launcher.args_key.starts_with("agents.args."));
            assert_ne!(launcher.label, LAST_USED);
        }
    }

    #[test]
    fn every_launcher_has_its_settings() {
        use crate::desktop::settings::catalog::{Control, item};
        for launcher in LAUNCHERS {
            let args = item(launcher.args_key).expect(launcher.args_key);
            assert!(
                matches!(args.control, Control::Text { .. }),
                "{}",
                launcher.args_key
            );
        }
        let Some(Control::Select(options)) = item(DEFAULT_KEY).map(|item| item.control) else {
            panic!("{DEFAULT_KEY} is a select");
        };
        let labels: Vec<&str> = std::iter::once(LAST_USED)
            .chain(LAUNCHERS.iter().map(|launcher| launcher.label))
            .collect();
        assert_eq!(options, labels.as_slice());
    }

    #[test]
    fn only_runnable_files_on_the_path_count() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let (bin, other) = (dir.path().join("bin"), dir.path().join("other"));
        std::fs::create_dir_all(&bin)?;
        std::fs::create_dir_all(other.join("codex"))?;
        for (name, mode) in [("claude", 0o755), ("gemini", 0o644)] {
            let file = bin.join(name);
            std::fs::write(&file, "#!/bin/sh\n")?;
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(mode))?;
        }
        let path = std::env::join_paths([&bin, &other, &dir.path().join("missing")])
            .expect("joinable")
            .into_string()
            .expect("utf-8");
        let found: Vec<_> = on_path(&path).iter().map(|l| l.program).collect();
        assert_eq!(found, ["claude"]);
        Ok(())
    }

    #[test]
    fn the_path_is_read_past_whatever_the_shell_prints_first() {
        let output = "welcome\n__limora_path__=/old\nmotd\n__limora_path__=/a:/b\n";
        assert_eq!(marked_path(output), Some("/a:/b"));
        assert_eq!(marked_path("no mark here"), None);
    }

    #[test]
    fn the_default_wins_then_the_last_used_then_the_first_installed() {
        let (claude, codex) = (find("claude").expect("c"), find("codex").expect("x"));
        let both = [claude, codex];
        assert_eq!(preferred(&both, "Codex", Some("claude")), Some(codex));
        assert_eq!(preferred(&both, LAST_USED, Some("codex")), Some(codex));
        assert_eq!(preferred(&both, LAST_USED, None), Some(claude));
        assert_eq!(preferred(&[claude], "Codex", Some("codex")), Some(claude));
        assert_eq!(preferred(&both, "Gemini CLI", Some("codex")), Some(codex));
        assert_eq!(preferred(&[], LAST_USED, Some("claude")), None);
    }

    #[test]
    fn a_login_shell_reports_its_path() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let shell = dir.path().join("fake-shell");
        std::fs::write(
            &shell,
            "#!/bin/sh\necho 'rc noise'\nprintf '\\n__limora_path__=/x:/y\\n'\n",
        )?;
        std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o755))?;
        let shell = shell.to_str().expect("utf-8");
        assert_eq!(login_path(shell).as_deref(), Some("/x:/y"));
        assert_eq!(login_path("/nonexistent/shell"), None);
        Ok(())
    }

    fn alive(pid_file: &Path) -> bool {
        std::fs::read_to_string(pid_file)
            .ok()
            .and_then(|pid| pid.trim().parse::<i32>().ok())
            .is_some_and(|pid| {
                nix::sys::signal::kill(nix::unistd::Pid::from_raw(pid), None).is_ok()
            })
    }

    #[test]
    fn a_child_left_holding_the_output_neither_hangs_nor_hides_the_path() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let shell = dir.path().join("fake-shell");
        let pid = dir.path().join("pid");
        std::fs::write(
            &shell,
            format!(
                "#!/bin/sh\nsleep 30 &\necho $! > {}\nprintf '\\n__limora_path__=/x\\n'\n",
                pid.display()
            ),
        )?;
        std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o755))?;
        let started = Instant::now();
        let found = login_path_within(shell.to_str().expect("utf-8"), Duration::from_secs(3));
        assert_eq!(found.as_deref(), Some("/x"));
        assert!(started.elapsed() < Duration::from_secs(2));
        if alive(&pid) {
            let _ = std::process::Command::new("kill")
                .arg(std::fs::read_to_string(&pid)?.trim())
                .status();
        }
        Ok(())
    }

    #[test]
    fn a_shell_that_never_finishes_is_ended_with_everything_it_started() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let shell = dir.path().join("fake-shell");
        let pid = dir.path().join("pid");
        std::fs::write(
            &shell,
            format!(
                "#!/bin/sh\nsleep 30 &\necho $! > {}\nsleep 30\n",
                pid.display()
            ),
        )?;
        std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o755))?;
        let found = login_path_within(shell.to_str().expect("utf-8"), Duration::from_millis(500));
        assert_eq!(found, None);
        let gone = (0..40).any(|_| {
            thread::sleep(Duration::from_millis(50));
            !alive(&pid)
        });
        assert!(gone, "the shell's background child was left running");
        Ok(())
    }
}
