//! Keeps Limora's `SessionStart` hook in each agent's settings, or its
//! plugin in the agent's plugin folder, so an agent run in a session reports
//! its conversation and comes back in it after a restart (see
//! `limora_core::agents`). Only Limora's own entries are ever added or
//! removed; everything else in the files stays. An agent whose config folder
//! does not exist was never run and is left alone. The window syncs every
//! agent's entries when it starts and when the setting changes.

use std::fs;
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use limora_core::agents::{self, HOOK_MARKER};
use serde_json::{Map, Value, json};

/// A path from the environment; an empty variable counts as unset, as the
/// agents read it.
fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

/// An agent's config folder, from `var` or else `default` under home, when
/// it exists.
fn config_folder(var: Option<&str>, default: &str) -> Option<PathBuf> {
    var.and_then(env_path)
        .or_else(|| Some(env_path("HOME")?.join(default)))
        .filter(|folder| folder.is_dir())
}

/// Session detection only: the session's start, and each prompt, so an
/// agent that was already running when the hook went in reports on its next
/// prompt (Claude Code reloads hooks while it runs).
const SESSION_EVENTS: &[&str] = &["SessionStart", "UserPromptSubmit"];
/// Gemini's name for a prompt arriving.
const GEMINI_EVENTS: &[&str] = &["SessionStart", "BeforeAgent"];

/// Settings files that take Claude-style hooks: the events, and the timeout
/// in the unit each reads (Gemini and Qwen count milliseconds).
fn hook_settings() -> Vec<(&'static str, PathBuf, &'static [&'static str], u64)> {
    [
        (
            "claude",
            Some("CLAUDE_CONFIG_DIR"),
            ".claude",
            "settings.json",
            SESSION_EVENTS,
            5,
        ),
        (
            "codex",
            Some("CODEX_HOME"),
            ".codex",
            "hooks.json",
            SESSION_EVENTS,
            5,
        ),
        (
            "gemini",
            None,
            ".gemini",
            "settings.json",
            GEMINI_EVENTS,
            5000,
        ),
        (
            "qwen",
            Some("QWEN_HOME"),
            ".qwen",
            "settings.json",
            SESSION_EVENTS,
            5000,
        ),
        (
            "droid",
            None,
            ".factory",
            "settings.json",
            SESSION_EVENTS,
            5,
        ),
    ]
    .into_iter()
    .filter_map(|(agent, var, default, file, events, timeout)| {
        Some((
            agent,
            config_folder(var, default)?.join(file),
            events,
            timeout,
        ))
    })
    .collect()
}

/// Paths relative to a folder, and their contents.
type Files = Vec<(&'static str, String)>;

/// Files Limora drops into an agent's folder whole: plugins, extensions and
/// Copilot's own hook file, by path relative to the folder.
fn dropped_files() -> Vec<(&'static str, PathBuf, Files)> {
    let pi = |name| PI_EXTENSION.replace("__AGENT__", name);
    let copilot_hook =
        json!([{ "type": "command", "bash": hook_command("copilot"), "timeoutSec": 5 }]);
    let copilot = json!({ "version": 1, "hooks": {
        "SessionStart": copilot_hook, "UserPromptSubmit": copilot_hook
    }});
    let xdg_amp = env_path("XDG_CONFIG_HOME")
        .map(|config| config.join("amp"))
        .filter(|folder| folder.is_dir());
    [
        (
            "pi",
            config_folder(Some("PI_CODING_AGENT_DIR"), ".pi/agent"),
            vec![("extensions/limora-resume.ts", pi("pi"))],
        ),
        (
            "omp",
            config_folder(None, ".omp/agent"),
            vec![("extensions/limora-resume.ts", pi("omp"))],
        ),
        (
            "amp",
            xdg_amp.or_else(|| config_folder(None, ".config/amp")),
            vec![("plugins/limora-resume.ts", AMP_PLUGIN.to_owned())],
        ),
        (
            "copilot",
            config_folder(Some("COPILOT_HOME"), ".copilot"),
            vec![("hooks/limora-resume.json", format!("{copilot:#}\n"))],
        ),
        (
            "hermes",
            config_folder(Some("HERMES_HOME"), ".hermes"),
            vec![
                (
                    "plugins/limora-resume/__init__.py",
                    HERMES_PLUGIN.to_owned(),
                ),
                (
                    "plugins/limora-resume/plugin.yaml",
                    HERMES_MANIFEST.to_owned(),
                ),
            ],
        ),
    ]
    .into_iter()
    .filter_map(|(agent, folder, files)| Some((agent, folder?, files)))
    .collect()
}

macro_rules! plugin {
    ($file:literal) => {
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/agents/",
            $file
        ))
    };
}

/// OpenCode 2's TUI plugin, which reports the conversation open in a pane.
const OPENCODE_PLUGIN: &str = plugin!("opencode-tui.js");
/// The pi and omp extension, with `__AGENT__` for the agent's name.
const PI_EXTENSION: &str = plugin!("pi-extension.ts");
const AMP_PLUGIN: &str = plugin!("amp-plugin.ts");
const HERMES_PLUGIN: &str = plugin!("hermes/__init__.py");
const HERMES_MANIFEST: &str = plugin!("hermes/plugin.yaml");
/// Its folder inside OpenCode's config folder.
const OPENCODE_FOLDER: &str = "limora-opencode";

/// OpenCode's config folder, when it exists.
fn opencode_config() -> Option<PathBuf> {
    env_path("OPENCODE_CONFIG_DIR")
        .or_else(|| {
            let config =
                env_path("XDG_CONFIG_HOME").or_else(|| Some(env_path("HOME")?.join(".config")))?;
            Some(config.join("opencode"))
        })
        .filter(|folder| folder.is_dir())
}

/// Put every agent's entries in, or take them all out, off the caller's
/// thread. Already current files are not rewritten. Syncs run one at a
/// time, each with the latest setting, so quick toggles end as the last.
pub(crate) fn apply(enabled: bool) {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};
    static WANTED: AtomicBool = AtomicBool::new(false);
    static RUNNING: Mutex<()> = Mutex::new(());
    WANTED.store(enabled, Ordering::SeqCst);
    std::thread::spawn(|| {
        let _one = RUNNING
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for problem in sync(WANTED.load(Ordering::SeqCst)) {
            eprintln!("limora: agent hook: {problem}");
        }
    });
}

/// Add every agent's entries, or take them out. Returns what could not be
/// done, one line each.
fn sync(enabled: bool) -> Vec<String> {
    let mut problems = Vec::new();
    let mut note = |place: &Path, result: Result<()>| {
        if let Err(error) = result {
            problems.push(format!("{}: {error:#}", place.display()));
        }
    };
    for (agent, path, events, timeout) in hook_settings() {
        let Some(command) = agents::agent(agent).map(|agent| agent.hook()) else {
            continue;
        };
        note(
            &path,
            sync_json(&path, enabled, enabled, |value| {
                merge(value, events, &command, timeout, enabled)
            }),
        );
    }
    if let Some(cursor) = config_folder(Some("CURSOR_CONFIG_DIR"), ".cursor") {
        let path = cursor.join("hooks.json");
        let command = hook_command("cursor");
        note(
            &path,
            sync_json(&path, enabled, enabled, |value| {
                list_hook(value, &command, enabled)
            }),
        );
    }
    // Hermes is told before its plugin goes and after it arrives.
    let hermes = config_folder(Some("HERMES_HOME"), ".hermes");
    if let Some(hermes) = hermes.as_ref().filter(|_| !enabled) {
        note(hermes, enable_hermes(hermes, enabled));
    }
    let mut made = load_made();
    let noted = made.clone();
    for (_, folder, files) in dropped_files() {
        note(&folder, sync_files(&folder, &files, enabled, &mut made));
    }
    if made != noted {
        save_made(&made);
    }
    if let Some(hermes) = hermes.as_ref().filter(|_| enabled) {
        note(hermes, enable_hermes(hermes, enabled));
    }
    if let Some(config) = opencode_config() {
        note(&config, sync_opencode(&config, enabled));
    }
    if let Some(kimi) = config_folder(Some("KIMI_SHARE_DIR"), ".kimi") {
        let path = kimi.join("config.toml");
        note(&path, sync_kimi(&path, enabled));
    }
    problems
}

/// The folders Limora made for its files, noted beside its settings:
/// turning the setting off removes those, never an empty one of the user's.
fn made_path() -> Option<PathBuf> {
    Some(crate::desktop::settings::path()?.with_file_name("agent-hook-folders.json"))
}

fn load_made() -> Vec<PathBuf> {
    made_path()
        .and_then(|path| fs::read(path).ok())
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn save_made(made: &[PathBuf]) {
    let Some(path) = made_path() else {
        return;
    };
    let saved = if made.is_empty() {
        fs::remove_file(&path).map_err(anyhow::Error::from)
    } else {
        serde_json::to_vec(made)
            .map_err(anyhow::Error::from)
            .and_then(|bytes| write_atomic(&path, &bytes, 0o600))
    };
    if let Err(error) = saved {
        eprintln!("limora: {}: {error:#}", path.display());
    }
}

/// Note in `made` each folder from `parent` up to `folder` that is not
/// there yet, deepest first.
fn note_missing(folder: &Path, parent: &Path, made: &mut Vec<PathBuf>) {
    let missing = parent
        .ancestors()
        .take_while(|dir| *dir != folder && !dir.exists());
    for dir in missing {
        if !made.iter().any(|noted| noted == dir) {
            made.push(dir.to_owned());
        }
    }
}

/// Write each file under `folder`, or take back the ones that are Limora's.
/// A folder Limora made (`made` notes them) that ends up empty goes too.
fn sync_files(
    folder: &Path,
    files: &[(&str, String)],
    enabled: bool,
    made: &mut Vec<PathBuf>,
) -> Result<()> {
    for (relative, contents) in files {
        let path = folder.join(relative);
        if enabled {
            if fs::read(&path).ok().as_deref() != Some(contents.as_bytes()) {
                if let Some(parent) = path.parent() {
                    note_missing(folder, parent, made);
                    fs::create_dir_all(parent).context("create the folder")?;
                }
                write_atomic(&path, contents.as_bytes(), 0o644)?;
            }
        } else {
            if fs::read_to_string(&path).is_ok_and(|text| text.contains(HOOK_MARKER)) {
                fs::remove_file(&path).context("remove")?;
            }
            if let Some(parent) = path.parent()
                && parent.file_name().is_some_and(|name| name == HOOK_MARKER)
            {
                // Python's cache of the plugin would keep the folder.
                let _ = fs::remove_dir_all(parent.join("__pycache__"));
                let _ = fs::remove_dir(parent);
            }
        }
    }
    if !enabled {
        // Deepest first, as they were noted; one holding something stays.
        made.retain(|dir| {
            if dir.starts_with(folder) {
                let _ = fs::remove_dir(dir);
            }
            !dir.starts_with(folder)
        });
    }
    Ok(())
}

/// Hermes loads a plugin only once `config.yaml` lists it under
/// `plugins.enabled`. Limora adds that one line and takes it out again, so
/// the rest of the file stays byte for byte; `hermes plugins` would leave
/// entries behind.
fn enable_hermes(home: &Path, enabled: bool) -> Result<()> {
    let path = home.join("config.yaml");
    let path = fs::canonicalize(&path).unwrap_or(path);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error).context("read config.yaml"),
    };
    let edited = hermes_plugin_listed(&text, enabled)
        .context("`plugins.enabled` in config.yaml is not a plain list; left as it is")?;
    if edited == text {
        return Ok(());
    }
    if edited.is_empty() {
        return fs::remove_file(&path).context("remove config.yaml");
    }
    write_atomic(&path, edited.as_bytes(), mode_of(&path))
}

/// `config.yaml` with `limora-resume` listed once under `plugins.enabled`,
/// or not at all, along with any `disabled` item or `entries` block an older
/// install left. Sections this empties go, so a round trip gives the text
/// back as it was. `None` when the list is not in block style.
fn hermes_plugin_listed(text: &str, enabled: bool) -> Option<String> {
    let lines: Vec<String> = text.lines().map(str::to_owned).collect();
    // Top level only: a nested `plugins:` key belongs to something else.
    let plugins = lines.iter().position(|line| {
        indent(line) == 0
            && line
                .split_once(':')
                .is_some_and(|(key, _)| key == "plugins")
    });
    if let Some((_, value)) = plugins.and_then(|at| lines[at].split_once(':')) {
        let value = value.split_once('#').map_or(value, |(value, _)| value);
        if !value.trim().is_empty() {
            return (!enabled).then(|| text.to_owned());
        }
    }
    let listed = plugins.is_some_and(|plugins| {
        lines[plugins + 1..block_end(&lines, plugins)]
            .iter()
            .any(|line| line.trim() == hermes_item())
    });
    match (enabled, plugins) {
        (true, _) if listed => Some(text.to_owned()),
        (true, _) => hermes_add(lines, plugins),
        (false, None) => Some(text.to_owned()),
        (false, Some(plugins)) => Some(hermes_remove(text, &lines, plugins)),
    }
}

fn hermes_item() -> String {
    format!("- {HOOK_MARKER}")
}

fn indent(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

/// Not blank and not a comment.
fn content(line: &str) -> bool {
    !line.trim().is_empty() && !line.trim_start().starts_with('#')
}

/// Where the block opened at `start` ends: the next top-level key.
fn block_end(lines: &[String], start: usize) -> usize {
    (start + 1..lines.len())
        .find(|&at| content(&lines[at]) && indent(&lines[at]) == 0)
        .unwrap_or(lines.len())
}

fn hermes_add(mut lines: Vec<String>, plugins: Option<usize>) -> Option<String> {
    let item = hermes_item();
    let Some(plugins) = plugins else {
        lines.extend([
            "plugins:".into(),
            "  enabled:".into(),
            format!("    {item}"),
        ]);
        return Some(lines.join("\n") + "\n");
    };
    let end = block_end(&lines, plugins);
    // `plugins`' own keys: a deeper `enabled:` is some plugin's setting.
    let key = (plugins + 1..end)
        .find(|&at| content(&lines[at]))
        .map_or(0, |at| indent(&lines[at]));
    let list = (plugins + 1..end).find(|&at| {
        key > 0
            && indent(&lines[at]) == key
            && lines[at].trim_start().split(':').next() == Some("enabled")
    });
    let Some(list) = list else {
        // Beside the keys already there, at their indentation.
        let pad = " ".repeat(if key > 0 { key } else { 2 });
        lines.splice(
            plugins + 1..plugins + 1,
            [format!("{pad}enabled:"), format!("{pad}  {item}")],
        );
        return Some(lines.join("\n") + "\n");
    };
    let value = lines[list]
        .split_once(':')
        .map_or("", |(_, value)| value.trim());
    let width = indent(&lines[list]);
    match value {
        "" => {
            // Items line up with the first one there is.
            let first = lines
                .get(list + 1)
                .filter(|line| line.trim_start().starts_with("- "));
            let pad = first.map_or(width + 2, |line| indent(line));
            lines.insert(list + 1, format!("{}{item}", " ".repeat(pad)));
        }
        "[]" => {
            lines[list] = format!("{}enabled:", " ".repeat(width));
            lines.insert(list + 1, format!("{}{item}", " ".repeat(width + 2)));
        }
        _ => return None,
    }
    Some(lines.join("\n") + "\n")
}

fn hermes_remove(text: &str, lines: &[String], plugins: usize) -> String {
    let item = hermes_item();
    let end = block_end(lines, plugins);
    let mut keep = vec![true; lines.len()];
    for at in plugins + 1..end {
        if lines[at].trim() == item {
            keep[at] = false;
        }
        // An `entries` block for the plugin, from `hermes plugins enable`.
        if lines[at].trim() == format!("{HOOK_MARKER}:") {
            keep[at] = false;
            let width = indent(&lines[at]);
            for next in at + 1..end {
                if content(&lines[next]) && indent(&lines[next]) <= width {
                    break;
                }
                keep[next] = false;
            }
        }
    }
    // A key whose items all went goes with them, then an emptied `plugins:`.
    for at in plugins + 1..end {
        let line = &lines[at];
        if !keep[at] || !line.trim_end().ends_with(':') || indent(line) == 0 {
            continue;
        }
        let width = indent(line);
        let children: Vec<usize> = (at + 1..end)
            .take_while(|&next| !content(&lines[next]) || indent(&lines[next]) > width)
            .filter(|&next| content(&lines[next]))
            .collect();
        if !children.is_empty() && children.iter().all(|&child| !keep[child]) {
            keep[at] = false;
        }
    }
    if (plugins + 1..end).all(|at| !keep[at] || !content(&lines[at]))
        && (plugins + 1..end).any(|at| !keep[at])
    {
        keep[plugins] = false;
    }
    let kept: Vec<&str> = lines
        .iter()
        .zip(&keep)
        .filter_map(|(line, keep)| keep.then_some(line.as_str()))
        .collect();
    if kept.iter().all(|line| line.trim().is_empty()) {
        return String::new();
    }
    let mut out = kept.join("\n");
    if text.ends_with('\n') {
        out.push('\n');
    }
    out
}

/// Cursor's flat hook list: `hooks.sessionStart: [{ command }]`, in a file
/// that also carries `version: 1`.
fn list_hook(settings: &mut Value, command: &str, enabled: bool) -> Result<bool> {
    let ours = |hook: &Value| {
        hook["command"]
            .as_str()
            .is_some_and(|text| text.contains(HOOK_MARKER))
    };
    let root = settings
        .as_object_mut()
        .context("the settings are not a JSON object")?;
    let current = root
        .get("hooks")
        .and_then(|hooks| hooks.get("sessionStart"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|hook| ours(hook))
        .map(|hook| hook["command"].as_str().unwrap_or_default())
        .collect::<Vec<_>>();
    if (enabled && current == [command]) || (!enabled && current.is_empty()) {
        return Ok(false);
    }
    let added_version = enabled && !root.contains_key("version");
    if added_version {
        root.insert("version".into(), json!(1));
    }
    let hooks = root
        .entry("hooks")
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .context("`hooks` is not an object")?;
    let list = hooks
        .entry("sessionStart")
        .or_insert_with(|| Value::Array(Vec::new()))
        .as_array_mut()
        .context("`hooks.sessionStart` is not a list")?;
    list.retain(|hook| !ours(hook));
    if enabled {
        list.push(json!({ "command": command, "timeout": 5 }));
    } else if list.is_empty() {
        hooks.remove("sessionStart");
    }
    // `version` stays: whether it was Limora's is for `sync_json` to tell.
    if hooks.is_empty() {
        root.remove("hooks");
    }
    Ok(true)
}

/// Kimi reads hooks from `[[hooks]]` tables in `config.toml`. Limora adds
/// its own at the end of the file and takes exactly those out again. Kimi
/// writes the file on its first start; a missing one is never created.
fn sync_kimi(path: &Path, enabled: bool) -> Result<()> {
    let path = &fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error).context("read"),
    };
    let command = hook_command("kimi");
    let edited = kimi_hooks_listed(&text, &command, enabled)
        .context("`hooks` in config.toml is not a list of `[[hooks]]` tables; left as it is")?;
    if edited == text {
        return Ok(());
    }
    write_atomic(path, edited.as_bytes(), mode_of(path))
}

/// `config.toml` with Limora's `[[hooks]]` tables at its end, one for each
/// of [`SESSION_EVENTS`], or with none. `None` when `hooks` is written
/// another way (`hooks = [...]`), which a `[[hooks]]` table cannot follow.
fn kimi_hooks_listed(text: &str, command: &str, enabled: bool) -> Option<String> {
    let header = |line: &str| line.trim_start().starts_with('[');
    let lines: Vec<&str> = text.lines().collect();
    let inline = lines.iter().take_while(|line| !header(line)).any(|line| {
        line.strip_prefix("hooks")
            .is_some_and(|rest| rest.trim_start().starts_with('='))
    });
    if inline && enabled {
        return None;
    }
    // A literal string holds the command as it is; it cannot hold `'''`.
    let block: String = SESSION_EVENTS
        .iter()
        .map(|event| {
            format!("\n[[hooks]]\nevent = \"{event}\"\ncommand = '''{command}'''\ntimeout = 5\n")
        })
        .collect();
    if enabled
        && text.ends_with(&block)
        && text.matches(HOOK_MARKER).count() == SESSION_EVENTS.len()
    {
        return Some(text.to_owned());
    }
    // Limora's tables, each with the blank line before it.
    let mut keep = vec![true; lines.len()];
    for start in (0..lines.len()).filter(|&at| lines[at].trim() == "[[hooks]]") {
        let end = (start + 1..lines.len())
            .find(|&at| header(lines[at]))
            .unwrap_or(lines.len());
        if lines[start..end]
            .iter()
            .any(|line| line.contains(HOOK_MARKER))
        {
            let from = start - usize::from(start > 0 && lines[start - 1].trim().is_empty());
            let last = (start..end).rfind(|&at| !lines[at].trim().is_empty())?;
            keep[from..=last].fill(false);
        }
    }
    let mut out: String = lines
        .iter()
        .zip(&keep)
        .filter(|(_, keep)| **keep)
        .flat_map(|(line, _)| [line, "\n"])
        .collect();
    if keep.iter().all(|keep| *keep) && !text.ends_with('\n') {
        out.pop();
    }
    if enabled {
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(&block);
    }
    Some(out)
}

/// Put the plugin in OpenCode's config folder and list it in `cli.json`, or
/// take both out. `cli.json` appears on OpenCode 2's first start, which
/// imports older settings into it, so a missing one is never created.
fn sync_opencode(config: &Path, enabled: bool) -> Result<()> {
    let folder = config.join(OPENCODE_FOLDER);
    let entry = folder
        .to_str()
        .context("the config folder is not UTF-8")?
        .to_owned();
    let cli = config.join("cli.json");
    if enabled {
        if !cli.is_file() {
            return Ok(());
        }
        let plugin = folder.join("tui.js");
        if fs::read(&plugin).ok().as_deref() != Some(OPENCODE_PLUGIN.as_bytes()) {
            fs::create_dir_all(&folder).context("create the plugin folder")?;
            write_atomic(&plugin, OPENCODE_PLUGIN.as_bytes(), 0o644)?;
        }
    }
    sync_json(&cli, false, enabled, |value| {
        list_plugin(value, &entry, enabled)
    })?;
    if !enabled && folder.is_dir() {
        let _ = fs::remove_file(folder.join("tui.js"));
        let _ = fs::remove_dir(&folder);
    }
    Ok(())
}

/// List `entry` once in `plugins`, or take it out; an emptied list goes.
fn list_plugin(settings: &mut Value, entry: &str, enabled: bool) -> Result<bool> {
    let root = settings
        .as_object_mut()
        .context("the settings are not a JSON object")?;
    let listed = root
        .get("plugins")
        .and_then(Value::as_array)
        .is_some_and(|list| list.iter().any(|item| item == entry));
    if listed == enabled {
        return Ok(false);
    }
    let list = root
        .entry("plugins")
        .or_insert_with(|| Value::Array(Vec::new()))
        .as_array_mut()
        .context("`plugins` is not a list")?;
    if enabled {
        list.push(json!(entry));
    } else {
        list.retain(|item| item != entry);
        if list.is_empty() {
            root.remove("plugins");
        }
    }
    Ok(true)
}

/// Change a JSON settings file with `edit`, keeping its mode and, the first
/// time, a backup. A missing file is created only when `create` is set.
/// With `enabled` off nothing of Limora's stays: not the backup, and not a
/// file Limora created.
fn sync_json(
    path: &Path,
    create: bool,
    enabled: bool,
    edit: impl FnOnce(&mut Value) -> Result<bool>,
) -> Result<()> {
    // A symlinked file (a dotfiles checkout) is changed where it lives.
    let path = &fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    let existing = match fs::read(path) {
        Ok(bytes) => Some(bytes),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error).context("read"),
    };
    let mut value = match &existing {
        Some(bytes) if !bytes.iter().all(u8::is_ascii_whitespace) => {
            serde_json::from_slice(bytes).context("not valid JSON; left as it is")?
        }
        _ if !create => return Ok(()),
        _ => json!({}),
    };
    let changed = edit(&mut value)?;
    let backup = path.with_extension("json.limora-backup");
    let mode = mode_of(path);
    let original = fs::read(&backup).ok();
    // Back to what the backup holds: its bytes go back exactly as they were
    // and the backup goes.
    if let Some(original) = &original
        && serde_json::from_slice::<Value>(original)
            .is_ok_and(|kept| same_settings(&kept, &value, enabled))
    {
        if existing.as_deref() != Some(original.as_slice()) {
            write_atomic(path, original, mode)?;
        }
        return fs::remove_file(&backup).context("remove the backup");
    }
    if !enabled {
        // Every file there before Limora got a backup, so one without is
        // Limora's own.
        if original.is_none() && changed && blank(&value) {
            return fs::remove_file(path).context("remove");
        }
        if changed {
            write_json(path, &value, mode)?;
        }
        // The settings were edited since; the backup is of an older file.
        if original.is_some() {
            fs::remove_file(&backup).context("remove the backup")?;
        }
        return Ok(());
    }
    if !changed {
        return Ok(());
    }
    if let Some(bytes) = &existing {
        // As private as the settings it copies, which may hold tokens.
        if !backup.exists() {
            write_atomic(&backup, bytes, mode).context("keep a backup")?;
        }
    }
    write_json(path, &value, mode)
}

fn write_json(path: &Path, value: &Value, mode: u32) -> Result<()> {
    let mut bytes = serde_json::to_vec_pretty(value)?;
    bytes.push(b'\n');
    write_atomic(path, &bytes, mode)
}

fn mode_of(path: &Path) -> u32 {
    fs::metadata(path).map_or(0o600, |meta| meta.permissions().mode() & 0o7777)
}

fn hook_command(name: &str) -> String {
    agents::agent(name)
        .map(|agent| agent.hook())
        .unwrap_or_default()
}

/// Whether `now` is what the backup `kept` holds. Turned off, a
/// `version: 1` the backup never had is Limora's (Cursor's file needs one)
/// and does not count.
fn same_settings(kept: &Value, now: &Value, enabled: bool) -> bool {
    if kept == now {
        return true;
    }
    let mut without = now.clone();
    !enabled
        && kept.get("version").is_none()
        && without
            .as_object_mut()
            .is_some_and(|root| root.remove("version") == Some(json!(1)))
        && *kept == without
}

/// Nothing but what Limora itself puts in a new file.
fn blank(settings: &Value) -> bool {
    settings.as_object().is_some_and(|root| {
        root.is_empty() || (root.len() == 1 && root.get("version") == Some(&json!(1)))
    })
}

fn write_atomic(path: &Path, bytes: &[u8], mode: u32) -> Result<()> {
    let Some(name) = path.file_name() else {
        bail!("no file name");
    };
    let mut temporary = name.to_owned();
    temporary.push(".limora-tmp");
    let temporary = path.with_file_name(temporary);
    // Created with `mode`, so a private file's copy is never briefly readable.
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(mode)
        .open(&temporary)
        .context("write")?;
    file.set_permissions(fs::Permissions::from_mode(mode))?;
    file.write_all(bytes)?;
    file.sync_all()?;
    fs::rename(&temporary, path).context("replace")
}

/// Put the hook under each of `events` once, current, and nowhere else, or
/// take it out everywhere. Returns whether anything changed. Containers
/// this removes the last entry of go too, so adding then removing leaves the
/// file as it was.
fn merge(
    settings: &mut Value,
    events: &[&str],
    command: &str,
    timeout: u64,
    enabled: bool,
) -> Result<bool> {
    let ours = |hook: &Value| {
        hook["command"]
            .as_str()
            .is_some_and(|text| text.contains(HOOK_MARKER))
    };
    let root = settings
        .as_object_mut()
        .context("the settings are not a JSON object")?;
    // Ours as they are: (event, command) for each entry.
    let mut current: Vec<(String, String)> = root
        .get("hooks")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .flat_map(|(event, groups)| {
            groups
                .as_array()
                .into_iter()
                .flatten()
                .flat_map(|group| group["hooks"].as_array().into_iter().flatten())
                .filter(|hook| ours(hook))
                .map(move |hook| {
                    let command = hook["command"].as_str().unwrap_or_default();
                    (event.clone(), command.to_owned())
                })
        })
        .collect();
    current.sort();
    let mut wanted: Vec<(String, String)> = if enabled {
        events
            .iter()
            .map(|event| ((*event).to_owned(), command.to_owned()))
            .collect()
    } else {
        Vec::new()
    };
    wanted.sort();
    if current == wanted {
        return Ok(false);
    }
    let hooks = root
        .entry("hooks")
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .context("`hooks` is not an object")?;
    for groups in hooks.values_mut() {
        let Some(groups) = groups.as_array_mut() else {
            continue;
        };
        // Only a group Limora's entry was the last of goes. `get_mut`, not
        // indexing, which would add a `hooks` key to a group without one.
        groups.retain_mut(|group| {
            let Some(list) = group.get_mut("hooks").and_then(Value::as_array_mut) else {
                return true;
            };
            let before = list.len();
            list.retain(|hook| !ours(hook));
            list.len() == before || !list.is_empty()
        });
    }
    if enabled {
        for event in events {
            hooks
                .entry(*event)
                .or_insert_with(|| Value::Array(Vec::new()))
                .as_array_mut()
                .with_context(|| format!("`hooks.{event}` is not a list"))?
                .push(json!({ "hooks": [{ "type": "command", "command": command, "timeout": timeout }] }));
        }
    }
    // Only lists Limora touched go when empty; the user's own stay.
    let touched = |event: &str| events.contains(&event) || current.iter().any(|(e, _)| e == event);
    hooks.retain(|event, groups| {
        !touched(event) || groups.as_array().is_none_or(|list| !list.is_empty())
    });
    if hooks.is_empty() {
        root.remove("hooks");
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOOK: &str = "write-report # limora-resume";

    fn merge(settings: &mut Value, command: &str, enabled: bool) -> Result<bool> {
        super::merge(settings, &["SessionStart"], command, 5, enabled)
    }

    fn sync_file(path: &Path, command: &str, enabled: bool) -> Result<()> {
        sync_json(path, enabled, enabled, |value| {
            merge(value, command, enabled)
        })
    }

    #[test]
    fn hermes_config_gets_one_line_and_returns_byte_for_byte() {
        let configs = [
            "",
            "model:\n  default: x\n",
            "model: x\nplugins:\n  enabled:\n    - orca-status\n  disabled: []\n# tail\nother: 1\n",
            "plugins:\n  enabled: []\nmodel: x\n",
            "plugins:\n  disabled:\n  - a\n",
            "plugins:\n  enabled:\n  - orca\n",
        ];
        for config in configs {
            let added = hermes_plugin_listed(config, true).unwrap();
            assert_eq!(added.matches("- limora-resume").count(), 1, "{config:?}");
            assert_eq!(hermes_plugin_listed(&added, true).unwrap(), added);
            let removed = hermes_plugin_listed(&added, false).unwrap();
            // `enabled: []` comes back as a block key, the one change.
            let expected = config.replace("  enabled: []\n", "");
            let expected = if expected == "plugins:\nmodel: x\n" {
                "model: x\n".to_owned()
            } else {
                expected
            };
            assert_eq!(removed, expected, "{config:?} -> {added:?}");
        }
        // Items keep the list's own indentation.
        assert!(
            hermes_plugin_listed(configs[5], true)
                .unwrap()
                .contains("\n  - limora-resume\n  - orca\n")
        );
        // A flow list is not edited by hand.
        assert_eq!(
            hermes_plugin_listed("plugins:\n  enabled: [a, b]\n", true),
            None
        );
        let commented = "plugins:  # mine\n  enabled:\n    - orca\n";
        let added = hermes_plugin_listed(commented, true).unwrap();
        assert_eq!(added.matches("plugins:").count(), 1, "{added:?}");
        assert_eq!(hermes_plugin_listed(&added, false).unwrap(), commented);
        assert_eq!(hermes_plugin_listed("plugins: {}\n", true), None);
        assert_eq!(
            hermes_plugin_listed("plugins: {}\n", false).as_deref(),
            Some("plugins: {}\n")
        );
        // A plugin's own `enabled` setting is not the list.
        let nested = "plugins:\n    entries:\n        orca:\n            enabled: true\n";
        let added = hermes_plugin_listed(nested, true).unwrap();
        assert!(
            added.starts_with("plugins:\n    enabled:\n      - limora-resume\n    entries:\n"),
            "{added:?}"
        );
        assert_eq!(hermes_plugin_listed(&added, false).unwrap(), nested);
        // What `hermes plugins enable` and `disable` left goes too.
        let left = "model: x\nplugins:\n  enabled:\n    - orca\n  disabled:\n    - limora-resume\n  entries:\n    limora-resume:\n      allow_tool_override: false\nnext: 1\n";
        assert_eq!(
            hermes_plugin_listed(left, false).unwrap(),
            "model: x\nplugins:\n  enabled:\n    - orca\nnext: 1\n"
        );
    }

    #[test]
    fn removing_restores_the_original_bytes_and_drops_the_backup() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("settings.json");
        let original = b"{\"model\":\"opus\",\"hooks\":{\"Stop\":[]}}";
        fs::write(&path, original)?;
        let sync = |enabled| {
            sync_json(&path, enabled, enabled, |v| {
                super::merge(v, SESSION_EVENTS, HOOK, 5, enabled)
            })
        };
        sync(true)?;
        assert!(path.with_extension("json.limora-backup").exists());
        sync(false)?;
        assert_eq!(fs::read(&path)?, original);
        assert!(!path.with_extension("json.limora-backup").exists());
        Ok(())
    }

    #[test]
    fn both_session_events_get_the_hook_and_lose_it_together() -> Result<()> {
        let original = json!({ "hooks": { "UserPromptSubmit": [{ "hooks": [
            { "type": "command", "command": "mine" }
        ]}], "Stop": [] } });
        let mut settings = original.clone();
        assert!(super::merge(&mut settings, SESSION_EVENTS, HOOK, 5, true)?);
        assert!(!super::merge(&mut settings, SESSION_EVENTS, HOOK, 5, true)?);
        assert_eq!(
            settings["hooks"]["SessionStart"][0]["hooks"][0]["command"],
            HOOK
        );
        assert_eq!(
            settings["hooks"]["UserPromptSubmit"][1]["hooks"][0]["command"],
            HOOK
        );
        // An older install with only SessionStart gains the prompt event.
        let mut older = original.clone();
        merge(&mut older, HOOK, true)?;
        assert!(super::merge(&mut older, SESSION_EVENTS, HOOK, 5, true)?);
        assert_eq!(older, settings);
        assert!(super::merge(&mut settings, SESSION_EVENTS, HOOK, 5, false)?);
        assert_eq!(settings, original);
        Ok(())
    }

    #[test]
    fn cursor_gets_one_flat_entry_and_its_file_goes_back_to_empty() -> Result<()> {
        let mut settings = json!({});
        assert!(list_hook(&mut settings, HOOK, true)?);
        assert!(!list_hook(&mut settings, HOOK, true)?);
        assert_eq!(
            settings,
            json!({ "version": 1, "hooks": { "sessionStart": [{ "command": HOOK, "timeout": 5 }] } })
        );
        assert!(list_hook(&mut settings, HOOK, false)?);
        assert_eq!(settings, json!({ "version": 1 }));

        let original =
            json!({ "version": 1, "hooks": { "sessionStart": [{ "command": "mine" }] } });
        let mut settings = original.clone();
        list_hook(&mut settings, HOOK, true)?;
        list_hook(&mut settings, HOOK, false)?;
        assert_eq!(settings, original);
        Ok(())
    }

    #[test]
    fn kimi_gets_its_hook_tables_at_the_end_and_loses_exactly_those() {
        let configs = [
            "",
            "default_model = \"k2\"\n\n[providers.kimi]\ntype = \"kimi\"\n",
            "[[hooks]]\nevent = \"Stop\"\ncommand = \"mine\"\n\n[loop_control]\nmax_steps_per_turn = 5\n",
        ];
        for config in configs {
            let added = kimi_hooks_listed(config, HOOK, true).unwrap();
            assert!(added.starts_with(config), "{added}");
            assert_eq!(
                added.matches("[[hooks]]\nevent = \"SessionStart\"").count(),
                1
            );
            assert_eq!(added.matches("event = \"UserPromptSubmit\"").count(), 1);
            assert_eq!(kimi_hooks_listed(&added, HOOK, true).unwrap(), added);
            assert_eq!(kimi_hooks_listed(&added, HOOK, false).unwrap(), config);
            // An older command is replaced, not kept beside the new one.
            let newer = kimi_hooks_listed(&added, &format!("new {HOOK}"), true).unwrap();
            assert_eq!(newer.matches(HOOK_MARKER).count(), 2, "{newer}");
        }
        // The hook's own quotes and backslashes sit in a literal string.
        let real = agents::agent("kimi").unwrap().hook();
        assert!(!real.contains("'''") && !real.contains('\n'));
        assert_eq!(kimi_hooks_listed("hooks = []\n", HOOK, true), None);
        assert_eq!(
            kimi_hooks_listed("hooks = []\n", HOOK, false).unwrap(),
            "hooks = []\n"
        );
    }

    #[test]
    fn turning_off_leaves_no_backup_and_no_file_of_limoras() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("hooks.json");
        let backup = path.with_extension("json.limora-backup");
        let cursor = |enabled| sync_json(&path, enabled, enabled, |v| list_hook(v, HOOK, enabled));
        cursor(true)?;
        assert!(path.exists() && !backup.exists());
        cursor(false)?;
        assert!(!path.exists());
        fs::write(&path, "{ }")?;
        cursor(true)?;
        cursor(false)?;
        assert_eq!(fs::read_to_string(&path)?, "{ }");
        assert!(!backup.exists());
        // One edited while the hook was in keeps the edit and loses the
        // backup, now of an older file.
        fs::write(&path, r#"{"a":1}"#)?;
        cursor(true)?;
        let mut edited: Value = serde_json::from_slice(&fs::read(&path)?)?;
        edited["b"] = json!(2);
        fs::write(&path, serde_json::to_vec(&edited)?)?;
        cursor(false)?;
        let left: Value = serde_json::from_slice(&fs::read(&path)?)?;
        assert_eq!(left, json!({ "a": 1, "b": 2, "version": 1 }));
        assert!(!backup.exists());
        Ok(())
    }

    #[test]
    fn dropped_files_come_and_go_and_foreign_ones_stay() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let folder = folder.path();
        let files = [
            ("plugins/limora-resume/a.py", "# limora-resume\n".to_owned()),
            (
                "extensions/limora-resume.ts",
                "// limora-resume\n".to_owned(),
            ),
        ];
        fs::create_dir_all(folder.join("extensions"))?;
        fs::write(folder.join("extensions/other.ts"), "mine")?;
        let mut made = Vec::new();
        sync_files(folder, &files, true, &mut made)?;
        sync_files(folder, &files, true, &mut made)?;
        assert_eq!(
            made,
            [folder.join("plugins/limora-resume"), folder.join("plugins")]
        );
        assert_eq!(fs::read_to_string(folder.join(files[0].0))?, files[0].1);
        fs::create_dir(folder.join("plugins/limora-resume/__pycache__"))?;
        fs::write(
            folder.join("plugins/limora-resume/__pycache__/a.cpython-313.pyc"),
            "",
        )?;
        // A file of the same name that is not Limora's is never removed.
        fs::write(folder.join(files[1].0), "edited by hand")?;
        sync_files(folder, &files, false, &mut made)?;
        // The folders Limora made go; the one that was there stays.
        assert!(!folder.join("plugins").exists() && made.is_empty());
        assert!(folder.join("extensions").is_dir());
        assert_eq!(
            fs::read_to_string(folder.join(files[1].0))?,
            "edited by hand"
        );
        assert_eq!(
            fs::read_to_string(folder.join("extensions/other.ts"))?,
            "mine"
        );
        Ok(())
    }

    #[test]
    fn the_hook_is_added_once_beside_other_hooks_and_removed_cleanly() -> Result<()> {
        let original = json!({
            "model": "opus",
            "hooks": { "SessionStart": [{ "matcher": "startup", "hooks": [
                { "type": "command", "command": "echo mine" }
            ]}], "Stop": [] }
        });
        let mut settings = original.clone();
        assert!(merge(&mut settings, HOOK, true)?);
        assert!(
            !merge(&mut settings, HOOK, true)?,
            "a second add changes nothing"
        );
        let groups = settings["hooks"]["SessionStart"].as_array().unwrap();
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0], original["hooks"]["SessionStart"][0]);
        assert_eq!(groups[1]["hooks"][0]["command"], HOOK);
        assert_eq!(settings["model"], "opus");
        // A newer command replaces the old one.
        assert!(merge(&mut settings, "new # limora-resume", true)?);
        assert_eq!(
            settings["hooks"]["SessionStart"].as_array().unwrap().len(),
            2
        );
        assert!(merge(&mut settings, HOOK, false)?);
        assert_eq!(settings, original);
        Ok(())
    }

    #[test]
    fn removing_from_settings_without_hooks_restores_them_exactly() -> Result<()> {
        let original = json!({ "theme": "dark" });
        let mut settings = original.clone();
        merge(&mut settings, HOOK, true)?;
        merge(&mut settings, HOOK, false)?;
        assert_eq!(settings, original);
        assert!(merge(&mut json!([1]), HOOK, true).is_err());
        Ok(())
    }

    #[test]
    fn groups_of_any_shape_stay_as_they_are() -> Result<()> {
        let original = json!({ "hooks": { "SessionStart": [
            { "matcher": "startup" }, "odd", { "hooks": [] }
        ] } });
        let mut settings = original.clone();
        assert!(merge(&mut settings, HOOK, true)?);
        assert_eq!(
            settings["hooks"]["SessionStart"].as_array().unwrap()[..3],
            original["hooks"]["SessionStart"].as_array().unwrap()[..]
        );
        assert!(merge(&mut settings, HOOK, false)?);
        assert_eq!(settings, original);
        Ok(())
    }

    #[test]
    fn opencode_gets_the_plugin_only_once_it_has_its_cli_settings() -> Result<()> {
        let config = tempfile::tempdir()?;
        let config = config.path();
        let folder = config.join(OPENCODE_FOLDER);
        sync_opencode(config, true)?;
        assert!(!folder.exists() && !config.join("cli.json").exists());

        let original = json!({ "plugins": ["./other"], "animations": true });
        fs::write(config.join("cli.json"), original.to_string())?;
        sync_opencode(config, true)?;
        sync_opencode(config, true)?;
        let saved: Value = serde_json::from_slice(&fs::read(config.join("cli.json"))?)?;
        let entry = folder.to_str().unwrap();
        assert_eq!(saved["plugins"], json!(["./other", entry]));
        assert_eq!(fs::read_to_string(folder.join("tui.js"))?, OPENCODE_PLUGIN);

        sync_opencode(config, false)?;
        let saved: Value = serde_json::from_slice(&fs::read(config.join("cli.json"))?)?;
        assert_eq!(saved, original);
        assert!(!folder.exists());
        Ok(())
    }

    #[test]
    fn files_keep_their_mode_and_a_backup_and_bad_ones_are_left_alone() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("settings.json");
        fs::write(&path, br#"{"theme":"dark"}"#)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640))?;
        sync_file(&path, HOOK, true)?;
        let saved: Value = serde_json::from_slice(&fs::read(&path)?)?;
        assert_eq!(
            saved["hooks"]["SessionStart"][0]["hooks"][0]["command"],
            HOOK
        );
        assert_eq!(fs::metadata(&path)?.permissions().mode() & 0o777, 0o640);
        let backup = dir.path().join("settings.json.limora-backup");
        assert_eq!(fs::read(&backup)?, br#"{"theme":"dark"}"#);
        sync_file(&path, HOOK, false)?;
        let saved: Value = serde_json::from_slice(&fs::read(&path)?)?;
        assert_eq!(saved, json!({ "theme": "dark" }));

        let missing = dir.path().join("hooks.json");
        sync_file(&missing, HOOK, false)?;
        assert!(!missing.exists(), "turning off never creates a file");
        sync_file(&missing, HOOK, true)?;
        assert!(missing.exists());

        let broken = dir.path().join("broken.json");
        fs::write(&broken, b"{ not json")?;
        assert!(sync_file(&broken, HOOK, true).is_err());
        assert_eq!(fs::read(&broken)?, b"{ not json");
        Ok(())
    }
}
