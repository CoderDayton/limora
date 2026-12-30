//! Coding agents a session can resume after its worker is gone.
//!
//! An agent run in a session reports its conversation id through a
//! `SessionStart` hook that writes [`REPORT`] into the session's folder
//! (named by [`SESSION_VAR`]). The worker confirms the report belongs to the
//! program in front and records it; a revived session types the agent's
//! resume command for that exact id. Nothing is ever guessed from the folder.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::restore::{self, Rule, Running};

/// The file an agent's hook writes in its session's folder.
pub const REPORT: &str = "agent.json";
/// Set in every session's environment to the session's folder.
pub const SESSION_VAR: &str = "LIMORA_SESSION";
/// Marks Limora's hook entries in an agent's settings.
pub const HOOK_MARKER: &str = "limora-resume";

/// An agent Limora knows how to resume.
pub struct Agent {
    /// The name its reports carry.
    pub name: &'static str,
    /// Its programs' names, as [`program_name`] gives them.
    pub programs: &'static [&'static str],
    /// Arguments before the conversation id.
    resume: &'static [&'static str],
    /// Flags, or a first subcommand, that make a run answer and quit.
    one_shot: &'static [&'static str],
}

const fn entry(
    name: &'static str,
    programs: &'static [&'static str],
    resume: &'static [&'static str],
    one_shot: &'static [&'static str],
) -> Agent {
    Agent {
        name,
        programs,
        resume,
        one_shot,
    }
}

pub const AGENTS: &[Agent] = &[
    entry("claude", &["claude"], &["--resume"], &["-p", "--print"]),
    entry("codex", &["codex"], &["resume"], &["exec", "e", "review"]),
    entry(
        "opencode",
        &["opencode", "opencode2"],
        &["--session"],
        &["run"],
    ),
    entry("hermes", &["hermes"], &["--resume"], &["-z"]),
    // pi and its fork omp share one extension, which reports either name.
    entry("pi", &["pi"], &["--session"], &["-p", "--print"]),
    entry("omp", &["omp"], &["--resume"], &["-p", "--print"]),
    entry("gemini", &["gemini"], &["--resume"], &["-p", "--prompt"]),
    entry("qwen", &["qwen"], &["--resume"], &["-p", "--prompt"]),
    entry("droid", &["droid"], &["--resume"], &["exec"]),
    entry(
        "copilot",
        &["copilot"],
        &["--session-id"],
        &["-p", "--prompt"],
    ),
    entry(
        "cursor",
        &["cursor-agent", "agent"],
        &["--resume"],
        &["-p", "--print"],
    ),
    entry(
        "amp",
        &["amp"],
        &["threads", "continue"],
        &["-x", "--execute"],
    ),
    entry(
        "kimi",
        &["kimi"],
        &["--resume"],
        &["-p", "--prompt", "-c", "--command", "--print", "--quiet"],
    ),
];

/// The agent a report names.
pub fn agent(name: &str) -> Option<&'static Agent> {
    AGENTS.iter().find(|agent| agent.name == name)
}

/// The agent a running program is.
pub fn by_program(program: &str) -> Option<&'static Agent> {
    AGENTS
        .iter()
        .find(|agent| agent.programs.contains(&program))
}

impl Agent {
    /// The command line that resumes conversation `id` with `program`, one
    /// of this agent's; none for a bad id.
    pub fn resume(&self, program: &str, id: &str) -> Option<Vec<String>> {
        (valid_id(id) && self.programs.contains(&program)).then(|| {
            std::iter::once(program)
                .chain(self.resume.iter().copied())
                .chain([id])
                .map(str::to_owned)
                .collect()
        })
    }

    /// The `SessionStart` hook command: writes the hook's input, tagged with
    /// the agent and its pid, to the session's report. Outside a Limora
    /// session it does nothing.
    /// Cursor also runs Claude-compatible hooks, so the others skip it. The
    /// inherited Codex thread goes along so a nested Codex can be told apart.
    pub fn hook(&self) -> String {
        let guard = if self.name == "cursor" {
            ""
        } else {
            " && [ -z \"$CURSOR_VERSION\" ]"
        };
        format!(
            "[ -d \"${SESSION_VAR}\" ]{guard} || exit 0; \
             t=\"${SESSION_VAR}/.agent.$$\"; \
             {{ printf '{{\"agent\":\"{name}\",\"pid\":%s,\"thread\":\"%s\",\"hook\":' \"$PPID\" \"$CODEX_THREAD_ID\"; \
             cat; printf '}}\\n'; }} > \"$t\" \
             && mv -f \"$t\" \"${SESSION_VAR}/{REPORT}\"; exit 0 # {HOOK_MARKER}",
            name = self.name
        )
    }
}

/// Conversation ids are UUIDs or similar: 1–128 of `[A-Za-z0-9_-]`, not
/// starting with `-` (that is the next flag), so a typed resume command can
/// hold nothing else.
pub fn valid_id(id: &str) -> bool {
    (1..=128).contains(&id.len())
        && !id.starts_with('-')
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

/// A conversation a session's agent reported and the worker confirmed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Conversation {
    pub agent: String,
    pub id: String,
    /// The folder the agent ran in, which its conversations are filed under.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<PathBuf>,
    /// The agent's transcript, when it names one. An agent writes it only
    /// once the conversation has a message; until then there is nothing to
    /// resume.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transcript: Option<PathBuf>,
}

impl Conversation {
    /// Whether resuming can find the conversation: its transcript, when one
    /// was named, exists.
    pub fn resumable(&self) -> bool {
        self.transcript.as_deref().is_none_or(Path::exists)
    }
}

/// A report as the hook writes it, and the pid of the agent that ran it.
pub fn parse_report(bytes: &[u8]) -> Option<(Conversation, u32)> {
    let value: Value = serde_json::from_slice(bytes).ok()?;
    let name = value["agent"].as_str()?;
    let id = value["hook"]["session_id"].as_str()?;
    // A subagent's start, or a Codex run inside another Codex (it inherits
    // the parent's thread), must not take over the pane.
    if !value["hook"]["agent_id"].is_null()
        || value["thread"]
            .as_str()
            .is_some_and(|thread| !thread.is_empty() && thread != id)
    {
        return None;
    }
    let pid = u32::try_from(value["pid"].as_u64()?).ok()?;
    (agent(name).is_some() && valid_id(id)).then(|| {
        (
            Conversation {
                agent: name.to_owned(),
                id: id.to_owned(),
                cwd: value["hook"]["cwd"].as_str().map(PathBuf::from),
                transcript: value["hook"]["transcript_path"]
                    .as_str()
                    .map(PathBuf::from)
                    .filter(|path| path.is_absolute()),
            },
            pid,
        )
    })
}

fn utf8_args(cmdline: &[u8]) -> Vec<&str> {
    cmdline
        .split(|&byte| byte == 0)
        .filter_map(|arg| std::str::from_utf8(arg).ok())
        .collect()
}

/// The conversation named on an agent's own command line, such as
/// `claude --resume ID` or `codex resume ID`: sessions started that way
/// need no hook.
pub fn from_argv(program: &str, cmdline: &[u8]) -> Option<Conversation> {
    let agent = by_program(program)?;
    let args = utf8_args(cmdline);
    let at = args.windows(agent.resume.len() + 1).find_map(|window| {
        (window[..agent.resume.len()] == *agent.resume).then(|| window[agent.resume.len()])
    })?;
    // `latest` and a list index (`gemini --resume 3`) pick a conversation
    // by its place, which is another one by the time it is typed again.
    let by_place = at == "latest" || at.bytes().all(|byte| byte.is_ascii_digit());
    (valid_id(at) && !by_place).then(|| Conversation {
        agent: agent.name.to_owned(),
        id: at.to_owned(),
        cwd: None,
        transcript: None,
    })
}

/// A run that answers and quits (`claude -p …`, `codex exec …`): nothing
/// worth bringing back. A flag counts anywhere, a subcommand only first.
pub fn one_shot(program: &str, cmdline: &[u8]) -> bool {
    let Some(agent) = by_program(program) else {
        return false;
    };
    let args = utf8_args(cmdline);
    let Some(at) = args.iter().position(|arg| {
        let name = arg.rsplit('/').next().unwrap_or(arg);
        ["", ".js", ".mjs", ".cjs", ".py"]
            .iter()
            .any(|ext| name.strip_suffix(ext) == Some(program))
    }) else {
        return false;
    };
    let rest = &args[at + 1..];
    rest.iter().any(|arg| {
        let flag = arg.split('=').next().unwrap_or(arg);
        flag.starts_with('-') && agent.one_shot.contains(&flag)
    }) || rest
        .first()
        .is_some_and(|first| !first.starts_with('-') && agent.one_shot.contains(first))
}

/// A process's program name from its NUL-separated arguments. A script run
/// by an interpreter (`node /usr/bin/claude`) is named by the script.
pub fn program_name(cmdline: &[u8]) -> Option<String> {
    let mut args = cmdline
        .split(|&byte| byte == 0)
        .filter(|arg| !arg.is_empty())
        .map(|arg| String::from_utf8_lossy(arg).into_owned());
    let base = |arg: &str| {
        let name = arg.rsplit('/').next().unwrap_or(arg);
        let name = name.strip_prefix('-').unwrap_or(name); // login shells: `-zsh`
        [".js", ".mjs", ".cjs", ".py"]
            .iter()
            .find_map(|ext| name.strip_suffix(ext))
            .unwrap_or(name)
            .to_owned()
    };
    let first = base(&args.next()?);
    // Versioned names too: `python3.12`, `node22`, `ruby3.3`.
    let stem = first.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
    if matches!(stem, "sh" | "bash" | "dash") {
        // A launcher script for an agent that does not `exec` it; every
        // other script or `-c` string keeps the shell's name.
        let mut flags = true;
        let script = args.find(|arg| {
            let flag = arg.starts_with('-');
            flags &= !(flag && !arg.starts_with("--") && arg.contains('c'));
            !flag
        });
        return Some(
            script
                .map(|script| base(&script))
                .filter(|script| flags && by_program(script).is_some())
                .unwrap_or(first),
        );
    }
    if !matches!(stem, "node" | "nodejs" | "bun" | "deno" | "python" | "ruby") {
        return Some(first);
    }
    Some(
        args.find(|arg| !arg.starts_with('-'))
            .map_or(first, |script| base(&script)),
    )
}

/// Field `n` of `/proc/PID/stat`, counted from 0 after the bracketed name
/// (which may itself hold spaces and brackets): 0 is the state, 1 the
/// parent, 3 the session, 5 the terminal's foreground group.
pub fn stat_field(stat: &str, n: usize) -> Option<&str> {
    stat[stat.rfind(')')? + 1..].split_whitespace().nth(n)
}

/// Shells by name; the login shell counts too.
pub const SHELLS: [&str; 12] = [
    "sh", "bash", "zsh", "fish", "dash", "ksh", "mksh", "tcsh", "csh", "nu", "elvish", "xonsh",
];

/// A shell with only options, none of them `-c`: `zsh`, `bash -l`, `fish
/// --login`. `sh -c 'agent …'` or `bash script.sh` runs something else.
pub fn interactive_shell(program: &str, args: &[&str], login: Option<&str>) -> bool {
    let known = SHELLS.contains(&program) || login == Some(program);
    known
        && args.iter().all(|arg| {
            arg.starts_with("--")
                || arg
                    .strip_prefix('-')
                    .is_some_and(|flags| !flags.contains('c'))
        })
}

/// What a revived session runs.
#[derive(Debug, PartialEq, Eq)]
pub struct Revival {
    pub cwd: PathBuf,
    /// Always a shell.
    pub command: Vec<String>,
    /// Typed into the shell once it is ready, Enter included.
    pub typed: Option<String>,
    /// Printed under the old history.
    pub banner: String,
}

/// How to bring back a session from its last recorded runtime: the same
/// shell in the folder it was last in, and the agent that was in front
/// resumed in its own conversation, or the command that was in front run
/// again when `rules` list it. `exists` checks a folder, `shell` is `$SHELL`.
pub fn revival(
    process: &Value,
    shell: &str,
    home: &Path,
    rules: &[Rule],
    exists: impl Fn(&Path) -> bool,
) -> Revival {
    let strings = |value: &Value| -> Vec<String> {
        value
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect()
    };
    let recorded = strings(&process["command"]);
    let login = Path::new(shell).file_name().and_then(|name| name.to_str());
    let is_shell = recorded.first().is_some_and(|program| {
        let name = Path::new(program)
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(program);
        let args: Vec<&str> = recorded[1..].iter().map(String::as_str).collect();
        interactive_shell(name, &args, login)
    });
    let command = if is_shell {
        recorded
    } else {
        vec![shell.to_owned()]
    };
    let front = process["foreground"].as_str();
    let conversation: Option<Conversation> = serde_json::from_value(process["agent"].clone()).ok();
    let resume = front.and_then(|program| {
        let agent = by_program(program)?;
        let conversation = conversation.as_ref().filter(|c| c.agent == agent.name)?;
        Some((
            agent.resume(program, &conversation.id)?,
            conversation.cwd.clone(),
        ))
    });
    let folder = |value: &Value| value.as_str().map(PathBuf::from);
    let candidates = [
        resume.as_ref().and_then(|(_, cwd)| cwd.clone()),
        folder(&process["directory"]),
        folder(&process["cwd"]),
    ];
    let cwd = candidates
        .into_iter()
        .flatten()
        .find(|path| path.is_absolute() && exists(path))
        .unwrap_or_else(|| home.to_owned());
    let running: Option<Running> = serde_json::from_value(process["running"].clone()).ok();
    let typed = match &resume {
        Some((argv, _)) => Some(argv.join(" ")),
        None => running
            .as_ref()
            .and_then(|running| restore::command(rules, running)),
    };
    let agent = front.filter(|name| by_program(name).is_some());
    let mut banner = "restored after restart".to_owned();
    if typed.is_none() {
        if let Some(name) = agent {
            banner += &format!(" · {name} had no recorded conversation to resume");
        } else if let Some(running) = &running {
            banner += &format!(" · {} was running", running.label());
        }
    }
    Revival {
        cwd,
        command,
        typed: typed.map(|line| line + "\r"),
        banner,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn program_names_skip_interpreters_and_login_dashes() {
        let name = |args: &[&str]| program_name(args.join("\0").as_bytes());
        assert_eq!(
            name(&["/usr/bin/claude", "--resume"]).as_deref(),
            Some("claude")
        );
        assert_eq!(
            name(&["node", "--no-warnings", "/opt/bin/codex.js"]).as_deref(),
            Some("codex")
        );
        assert_eq!(name(&["-zsh"]).as_deref(), Some("zsh"));
        assert_eq!(name(&["python3"]).as_deref(), Some("python3"));
        assert_eq!(
            name(&["/usr/bin/python3.12", "/usr/bin/aider"]).as_deref(),
            Some("aider")
        );
        assert_eq!(name(&["nodejs", "claude.js"]).as_deref(), Some("claude"));
        assert_eq!(name(&[]), None);
        // A `#!/bin/sh` launcher for an agent is named by the agent; any
        // other shell, script or `-c` string stays the shell.
        assert_eq!(
            name(&["/bin/sh", "/usr/bin/droid", "x"]).as_deref(),
            Some("droid")
        );
        assert_eq!(
            name(&["bash", "-e", "/opt/claude"]).as_deref(),
            Some("claude")
        );
        assert_eq!(name(&["sh", "-c", "claude"]).as_deref(), Some("sh"));
        assert_eq!(name(&["bash", "-ec", "claude"]).as_deref(), Some("bash"));
        assert_eq!(name(&["bash", "./build.sh"]).as_deref(), Some("bash"));
        assert_eq!(name(&["zsh", "-l"]).as_deref(), Some("zsh"));
    }

    #[test]
    fn a_resumed_agent_names_its_conversation_on_its_command_line() {
        let argv = |args: &[&str]| args.join("\0").into_bytes();
        assert_eq!(
            from_argv("claude", &argv(&["node", "/bin/claude", "--resume", "c-9"])).map(|c| c.id),
            Some("c-9".into())
        );
        assert_eq!(
            from_argv("codex", &argv(&["codex", "resume", "x1"])).map(|c| c.id),
            Some("x1".into())
        );
        assert_eq!(from_argv("claude", &argv(&["claude"])), None);
        assert_eq!(
            from_argv("claude", &argv(&["claude", "--resume", "a;b"])),
            None
        );
        for place in ["latest", "3"] {
            assert_eq!(
                from_argv("gemini", &argv(&["gemini", "--resume", place])),
                None
            );
        }
        // `--resume` alone opens a picker; the next flag is not an id.
        assert_eq!(
            from_argv("claude", &argv(&["claude", "--resume", "--model", "x"])),
            None
        );
    }

    #[test]
    fn resume_commands_take_only_plain_ids() {
        let claude = agent("claude").unwrap();
        assert_eq!(
            claude.resume("claude", "0b9d-41_a"),
            Some(vec!["claude".into(), "--resume".into(), "0b9d-41_a".into()])
        );
        assert_eq!(
            agent("codex").unwrap().resume("codex", "abc"),
            Some(vec!["codex".into(), "resume".into(), "abc".into()])
        );
        for bad in ["", "a b", "a;rm", "$(x)", "a\nb", &"x".repeat(129)] {
            assert_eq!(claude.resume("claude", bad), None, "{bad:?}");
        }
        let opencode = by_program("opencode2").unwrap();
        assert_eq!(
            opencode.resume("opencode2", "ses_1A"),
            Some(vec![
                "opencode2".into(),
                "--session".into(),
                "ses_1A".into()
            ])
        );
        assert_eq!(opencode.resume("claude", "ses_1A"), None);
        assert!(by_program("vim").is_none());
    }

    #[test]
    fn one_shot_runs_are_told_apart_from_conversations() {
        let argv = |args: &[&str]| args.join("\0").into_bytes();
        assert!(one_shot(
            "claude",
            &argv(&["node", "/x/claude.js", "-p", "hi"])
        ));
        assert!(one_shot("claude", &argv(&["claude", "--print=json"])));
        assert!(one_shot("codex", &argv(&["codex", "exec", "fix it"])));
        assert!(!one_shot(
            "codex",
            &argv(&["codex", "--model", "o3", "exec"])
        ));
        assert!(!one_shot("claude", &argv(&["claude", "--resume", "abc"])));
        assert!(!one_shot("vim", &argv(&["vim", "-p"])));
    }

    #[test]
    fn a_conversation_with_a_missing_transcript_cannot_be_resumed() {
        let dir = tempfile::tempdir().unwrap();
        let mut conversation = Conversation {
            agent: "claude".into(),
            id: "a".into(),
            cwd: None,
            transcript: None,
        };
        assert!(conversation.resumable());
        conversation.transcript = Some(dir.path().join("a.jsonl"));
        assert!(!conversation.resumable());
        std::fs::write(dir.path().join("a.jsonl"), "{}").unwrap();
        assert!(conversation.resumable());
    }

    #[test]
    fn reports_need_a_known_agent_a_pid_and_a_plain_id() {
        let report = |agent: &str, id: &str| {
            json!({ "agent": agent, "pid": 42, "hook": { "session_id": id, "cwd": "/w" } })
                .to_string()
        };
        assert_eq!(
            parse_report(report("claude", "abc-1").as_bytes()),
            Some((
                Conversation {
                    agent: "claude".into(),
                    id: "abc-1".into(),
                    cwd: Some("/w".into()),
                    transcript: None,
                },
                42
            ))
        );
        assert_eq!(parse_report(report("vim", "abc").as_bytes()), None);
        let sub =
            json!({ "agent": "claude", "pid": 1, "hook": { "session_id": "s", "agent_id": "a" } });
        assert_eq!(parse_report(sub.to_string().as_bytes()), None);
        let nested = json!({ "agent": "codex", "pid": 1, "thread": "parent", "hook": { "session_id": "child" } });
        assert_eq!(parse_report(nested.to_string().as_bytes()), None);
        let own =
            json!({ "agent": "codex", "pid": 1, "thread": "t", "hook": { "session_id": "t" } });
        assert!(parse_report(own.to_string().as_bytes()).is_some());
        assert_eq!(parse_report(report("claude", "a b").as_bytes()), None);
        assert_eq!(parse_report(b"{\"agent\":\"claude\",\"hook\":"), None);
    }

    #[test]
    fn the_hook_writes_a_report_only_inside_a_session() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let run = |session: Option<&Path>| -> anyhow::Result<()> {
            use std::io::Write;
            let mut command = std::process::Command::new("/bin/sh");
            command.arg("-c").arg(agent("claude").unwrap().hook());
            command.env_remove(SESSION_VAR);
            if let Some(session) = session {
                command.env(SESSION_VAR, session);
            }
            let mut child = command.stdin(std::process::Stdio::piped()).spawn()?;
            let wrote = child
                .stdin
                .take()
                .unwrap()
                .write_all(br#"{"session_id":"s-1","cwd":"/w","source":"startup"}"#);
            match wrote {
                // Outside a session the hook quits without reading.
                Err(error)
                    if session.is_none() && error.kind() == std::io::ErrorKind::BrokenPipe => {}
                wrote => wrote?,
            }
            anyhow::ensure!(child.wait()?.success(), "hook failed");
            Ok(())
        };
        run(None)?;
        assert!(!dir.path().join(REPORT).exists());
        run(Some(dir.path()))?;
        let (conversation, pid) = parse_report(&std::fs::read(dir.path().join(REPORT))?).unwrap();
        assert_eq!(conversation.id, "s-1");
        assert_eq!(pid, std::process::id());
        Ok(())
    }

    #[test]
    fn a_revival_resumes_only_the_agent_in_front() {
        let shell = "/bin/zsh";
        let home = Path::new("/home/u");
        let everywhere = |_: &Path| true;
        let process = json!({
            "command": ["/bin/zsh", "-l"], "cwd": "/start", "directory": "/now",
            "foreground": "claude",
            "agent": { "agent": "claude", "id": "c-1", "cwd": "/project" }
        });
        assert_eq!(
            revival(&process, shell, home, &[], everywhere),
            Revival {
                cwd: "/project".into(),
                command: vec!["/bin/zsh".into(), "-l".into()],
                typed: Some("claude --resume c-1\r".into()),
                banner: "restored after restart".into(),
            }
        );
        // Quit before the restart: a shell in the last folder, nothing typed.
        let mut quit = process.clone();
        quit["foreground"] = json!("zsh");
        let back = revival(&quit, shell, home, &[], everywhere);
        assert_eq!((back.cwd.as_path(), back.typed), (Path::new("/now"), None));
        // In front, but its report is another agent's.
        let mut other = process.clone();
        other["foreground"] = json!("codex");
        let back = revival(&other, shell, home, &[], everywhere);
        assert_eq!(back.typed, None);
        assert!(back.banner.contains("codex had no recorded conversation"));
        // A program that is not a shell comes back as the login shell.
        let program = json!({ "command": ["npm", "run", "dev"], "cwd": "/start" });
        let back = revival(&program, shell, home, &[], everywhere);
        assert_eq!(back.command, vec!["/bin/zsh".to_owned()]);
        assert_eq!(back.cwd, Path::new("/start"));
        // Folders that are gone fall back to home.
        let back = revival(&process, shell, home, &[], |_| false);
        assert_eq!(back.cwd, home);
    }

    #[test]
    fn a_revival_runs_only_a_listed_command_again() {
        let rules = [Rule::parse("PORT=1 npm run dev").unwrap()];
        let back = |running: Value, front: &str| {
            let process = json!({
                "command": ["/bin/zsh"], "directory": "/now",
                "foreground": front, "running": running
            });
            let back = revival(&process, "/bin/zsh", Path::new("/home/u"), &rules, |_| true);
            (back.typed, back.banner)
        };
        let dev = json!({ "args": ["npm", "run", "dev"], "whole": true });
        assert_eq!(
            back(dev, "npm"),
            (
                Some("PORT=1 npm run dev\r".into()),
                "restored after restart".into()
            )
        );
        let piped = json!({ "args": ["npm", "run", "dev"], "whole": false });
        let note = "restored after restart · npm run dev was running";
        assert_eq!(back(piped, "npm"), (None, note.into()));
        let vim = json!({ "args": ["vim", "a.rs"], "whole": true });
        let note = "restored after restart · vim a.rs was running";
        assert_eq!(back(vim, "vim"), (None, note.into()));
    }
}
