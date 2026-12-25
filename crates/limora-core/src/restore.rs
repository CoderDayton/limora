//! Commands the core runs again after a reboot or a worker crash.
//!
//! The list is the user's (`lc restore`) and lives in [`FILE`] in the core's
//! data folder. It is read on each use, so a change counts at once. A
//! session's worker records what runs in front as [`Running`]; a revived
//! session types a command only when a [`Rule`] from the list matches it.

use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::Path;

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};

use crate::agents::SHELLS;

const FILE: &str = "restore.json";
/// Longest entry, and longest command line kept whole, in bytes.
const MAX: usize = 4096;
/// Longest command named in a note, in characters.
const LABEL: usize = 60;

#[derive(Default, Serialize, Deserialize)]
struct Saved {
    #[serde(default)]
    commands: Vec<String>,
}

/// The listed commands, in the order they were added.
pub fn commands(root: &Path) -> Result<Vec<String>> {
    let path = root.join(FILE);
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error).with_context(|| format!("read {}", path.display())),
    };
    let saved: Saved =
        serde_json::from_slice(&bytes).with_context(|| format!("read {}", path.display()))?;
    Ok(saved.commands)
}

/// Add `command`; one already listed stays where it is.
pub(crate) fn add(root: &Path, command: &str) -> Result<Vec<String>> {
    let text = Rule::parse(command)?.text;
    let mut commands = commands(root)?;
    if !commands.contains(&text) {
        commands.push(text);
        save(root, &commands)?;
    }
    Ok(commands)
}

pub(crate) fn remove(root: &Path, command: &str) -> Result<Vec<String>> {
    let command = command.trim();
    let mut commands = commands(root)?;
    let before = commands.len();
    commands.retain(|listed| listed.trim() != command);
    ensure!(
        commands.len() < before,
        "`{command}` is not listed; `lc restore ls` shows what is"
    );
    save(root, &commands)?;
    Ok(commands)
}

fn save(root: &Path, commands: &[String]) -> Result<()> {
    let path = root.join(FILE);
    let temporary = root.join(format!(".{FILE}.{}", std::process::id()));
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let saved = Saved {
        commands: commands.to_vec(),
    };
    let write = || -> Result<()> {
        let mut file = options.open(&temporary)?;
        file.write_all(&serde_json::to_vec_pretty(&saved)?)?;
        file.write_all(b"\n")?;
        file.sync_all()?;
        fs::rename(&temporary, &path)?;
        crate::storage::sync_folder(root)?;
        Ok(())
    };
    write().with_context(|| format!("save {}", path.display()))
}

/// The list's rules. An unreadable file, or an entry edited into one that
/// cannot work, restores nothing and says so in the core's log.
pub(crate) fn rules(root: &Path) -> Vec<Rule> {
    let commands = commands(root).unwrap_or_else(|error| {
        eprintln!("restore list: {error:#}");
        Vec::new()
    });
    commands
        .iter()
        .filter_map(|command| {
            Rule::parse(command)
                .inspect_err(|error| eprintln!("restore list: {error:#}"))
                .ok()
        })
        .collect()
}

/// A listed command. `*` stands for any text.
#[derive(Debug)]
pub struct Rule {
    text: String,
    /// The `NAME=value` words before the command, as written.
    vars: String,
    /// The command's words joined by spaces; `None` is a `*`.
    pattern: Vec<Option<char>>,
}

struct Word {
    chars: Vec<Option<char>>,
    /// `NAME=value`.
    assigns: bool,
    /// Holds a `$` or a backquote the shell would replace.
    expands: bool,
}

impl Rule {
    pub fn parse(text: &str) -> Result<Self> {
        let text = text.trim();
        ensure!(!text.is_empty(), "name a command, like `npm run dev`");
        ensure!(
            text.len() <= MAX,
            "a command can have at most {MAX} characters"
        );
        ensure!(
            !text.chars().any(char::is_control),
            "a command must be one line of plain text"
        );
        let mut rest = text;
        let mut vars = "";
        let mut pattern: Vec<Option<char>> = Vec::new();
        while !rest.is_empty() {
            let (word, after) = word(rest)?;
            if pattern.is_empty() {
                if word.assigns {
                    vars = &text[..text.len() - after.len()];
                    rest = after;
                    continue;
                }
                ensure!(
                    !word.chars.contains(&None),
                    "`{text}` starts with `*`; name the program, then use `*` for its arguments"
                );
            } else {
                pattern.push(Some(' '));
            }
            ensure!(
                !word.expands,
                "`{text}` has a `$` or a backquote; write out what it stands for"
            );
            pattern.extend(word.chars);
            rest = after;
        }
        ensure!(
            !pattern.is_empty(),
            "`{text}` sets variables but runs nothing"
        );
        Ok(Self {
            text: text.into(),
            vars: vars.into(),
            pattern,
        })
    }

    fn matches(&self, args: &[String]) -> bool {
        let text: Vec<char> = args.join(" ").chars().collect();
        // `npm run dev *` is also `npm run dev` alone.
        let bare = self.pattern.strip_suffix(&[Some(' '), None]);
        glob(&self.pattern, &text) || bare.is_some_and(|bare| glob(bare, &text))
    }

    /// What to type to run `running` again: the entry itself, or with a `*`
    /// the arguments it really had.
    fn command(&self, running: &Running) -> Option<String> {
        let args = running.forms().find(|args| self.matches(args))?;
        if !self.pattern.contains(&None) {
            return Some(self.text.clone());
        }
        if args.iter().any(|arg| arg.chars().any(char::is_control)) {
            return None;
        }
        let args: Vec<String> = args.iter().map(|arg| quote(arg)).collect();
        Some(format!("{}{}", self.vars, args.join(" ")))
    }
}

/// The first word of `text`, and what follows it without leading spaces.
fn word(text: &str) -> Result<(Word, &str)> {
    let mut word = Word {
        chars: Vec::new(),
        assigns: false,
        expands: false,
    };
    let mut quote = None;
    let mut named = true;
    let mut chars = text.char_indices().peekable();
    let mut end = text.len();
    while let Some((at, char)) = chars.next() {
        let first = at == 0;
        match (quote, char) {
            (Some(open), _) if char == open => quote = None,
            (Some('"') | None, '$' | '`') => {
                word.expands = true;
                word.chars.push(Some(char));
            }
            (Some('"'), '\\') => {
                let next = chars.next_if(|(_, next)| matches!(next, '"' | '\\' | '$' | '`'));
                word.chars.push(Some(next.map_or('\\', |(_, next)| next)));
            }
            (Some(_), _) => word.chars.push(Some(char)),
            (None, ' ') => {
                end = at;
                break;
            }
            (None, '\'' | '"') => {
                quote = Some(char);
                named = false;
            }
            (None, '\\') => {
                let (_, next) = chars
                    .next()
                    .with_context(|| format!("`{text}` ends in a backslash"))?;
                word.chars.push(Some(next));
                named = false;
            }
            (None, '|' | ';' | '&' | '<' | '>' | '(' | ')') => bail!(
                "`{text}` has a `{char}`; only a single command, without pipes or redirections, can be restored"
            ),
            (None, '*') => {
                word.chars.push(None);
                named &= word.assigns;
            }
            (None, '~')
                if first
                    && chars
                        .peek()
                        .is_none_or(|(_, next)| matches!(next, '/' | ' ')) =>
            {
                let home = std::env::var("HOME").unwrap_or_else(|_| "~".into());
                word.chars.extend(home.chars().map(Some));
                named = false;
            }
            (None, '=') => {
                word.assigns |= named && !first;
                word.chars.push(Some(char));
            }
            (None, _) => {
                named &=
                    char == '_' || char.is_ascii_alphabetic() || (!first && char.is_ascii_digit());
                word.chars.push(Some(char));
            }
        }
    }
    ensure!(quote.is_none(), "`{text}` has a quote that never closes");
    Ok((word, text[end..].trim_start()))
}

/// Whether `text` fits `pattern`, backing up to the last `*` on a miss.
fn glob(pattern: &[Option<char>], text: &[char]) -> bool {
    let (mut p, mut t) = (0, 0);
    let mut star = None;
    while t < text.len() {
        match pattern.get(p) {
            Some(None) => {
                star = Some((p, t));
                p += 1;
            }
            Some(Some(char)) if *char == text[t] => {
                p += 1;
                t += 1;
            }
            _ => match &mut star {
                Some((at, from)) => {
                    *from += 1;
                    (p, t) = (*at + 1, *from);
                }
                None => return false,
            },
        }
    }
    pattern[p..].iter().all(Option::is_none)
}

/// `arg` as one shell word. Quotes and backslashes go outside the quoted
/// parts, where every shell reads them alike.
fn quote(arg: &str) -> String {
    let plain = |byte: u8| byte.is_ascii_alphanumeric() || b"_@%+=:,./-".contains(&byte);
    if !arg.is_empty() && arg.bytes().all(plain) {
        return arg.into();
    }
    let mut quoted = String::from("'");
    for char in arg.chars() {
        match char {
            '\'' => quoted.push_str("'\\''"),
            '\\' => quoted.push_str("'\\\\'"),
            _ => quoted.push(char),
        }
    }
    quoted.push('\'');
    quoted
}

/// The program in front of a session, as its worker last saw it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Running {
    /// Its command line when first seen, if that changed since: npm renames
    /// itself, `cargo run` becomes the program it built.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub started: Vec<String>,
    pub args: Vec<String>,
    /// All of what was typed: no pipe or redirection around it.
    pub whole: bool,
}

impl Running {
    /// What `cmdline` (from `/proc`) says runs; none for a shell waiting at
    /// its prompt.
    pub fn read(cmdline: &[u8], login: Option<&str>, whole: bool) -> Option<Self> {
        let args = arguments(cmdline);
        let program = args.first()?.rsplit('/').next()?.trim_start_matches('-');
        let rest: Vec<&str> = args[1..].iter().map(String::as_str).collect();
        if crate::agents::interactive_shell(program, &rest, login) {
            return None;
        }
        if cmdline.len() > MAX {
            // Too long to run again; its program still names it.
            return Some(Self {
                started: Vec::new(),
                args: vec![args[0].chars().take(LABEL + 1).collect()],
                whole: false,
            });
        }
        Some(Self {
            started: Vec::new(),
            whole: whole && std::str::from_utf8(cmdline).is_ok(),
            args,
        })
    }

    /// The ways the command may have been typed, likeliest first.
    fn forms(&self) -> impl Iterator<Item = Vec<String>> {
        forms(&self.started).into_iter().chain(forms(&self.args))
    }

    /// The command for a note: one short line without control characters.
    pub fn label(&self) -> String {
        let args = self.forms().next().unwrap_or_else(|| self.args.clone());
        let text: String = args
            .join(" ")
            .chars()
            .map(|char| if char.is_control() { ' ' } else { char })
            .collect();
        if text.chars().count() <= LABEL {
            return text;
        }
        text.chars().take(LABEL - 1).chain(['…']).collect()
    }
}

/// What to type to run `running` again, if it is whole and listed.
pub fn command(rules: &[Rule], running: &Running) -> Option<String> {
    running
        .whole
        .then(|| rules.iter().find_map(|rule| rule.command(running)))?
}

/// The arguments in `/proc/PID/cmdline`. A program that renamed itself
/// leaves one text and NULs to the old end.
fn arguments(cmdline: &[u8]) -> Vec<String> {
    let text = |part: &[u8]| String::from_utf8_lossy(part).into_owned();
    let end = cmdline.iter().rposition(|&byte| byte != 0);
    let trimmed = &cmdline[..end.map_or(0, |end| end + 1)];
    if trimmed.is_empty() {
        return Vec::new();
    }
    if !trimmed.contains(&0) {
        return vec![text(trimmed)];
    }
    let whole = cmdline.strip_suffix(&[0]).unwrap_or(cmdline);
    whole.split(|&byte| byte == 0).map(text).collect()
}

fn forms(args: &[String]) -> Vec<Vec<String>> {
    let Some(program) = args.first() else {
        return Vec::new();
    };
    if args.len() == 1 && program.contains(' ') {
        // A title. npm's drops the `--` before a script's own flags, so
        // flags in one cannot be typed back.
        let words: Vec<String> = program.split_whitespace().map(str::to_owned).collect();
        let flags = words.iter().any(|word| word.starts_with('-'));
        return if flags { Vec::new() } else { vec![words] };
    }
    let base = |path: &str| path.rsplit('/').next().unwrap_or(path).to_owned();
    let name = base(program);
    // rustup runs `cargo` by its full path.
    let mut plain = vec![args.to_vec()];
    if program.starts_with('/') {
        let named = std::iter::once(name.clone()).chain(args[1..].iter().cloned());
        plain.insert(0, named.collect());
    }
    // `#!/usr/bin/env node`, seen before it became node.
    if name == "env" && args.len() > 2 && !args[1].starts_with('-') && !args[1].contains('=') {
        return forms(&args[1..]);
    }
    // `cargo watch …` runs as `cargo-watch watch …`.
    if let Some((tool, part)) = name.split_once('-')
        && args.get(1).is_some_and(|arg| arg == part)
    {
        let typed = std::iter::once(tool.to_owned()).chain(args[1..].iter().cloned());
        plain.insert(0, typed.collect());
        return plain;
    }
    // A script runs as `node /usr/bin/npm …` or `/bin/sh ./dev.sh …`.
    let stem = name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
    let shell = SHELLS.contains(&stem);
    let interpreter = shell
        || matches!(
            stem,
            "node" | "nodejs" | "bun" | "deno" | "python" | "ruby" | "perl" | "php"
        );
    let at = args[1..].iter().position(|arg| !arg.starts_with('-'));
    let Some(at) = at.filter(|_| interpreter).map(|at| at + 1) else {
        return plain;
    };
    // Flags that take code or a module instead of a script.
    let inline = args[1..at].iter().any(|flag| {
        !flag.starts_with("--") && flag.contains(|c| c == 'c' || (!shell && "emp".contains(c)))
    });
    if inline {
        return plain;
    }
    let found = args[at].starts_with('/');
    let script = if found {
        base(&args[at])
    } else {
        args[at].clone()
    };
    let typed: Vec<String> = std::iter::once(script)
        .chain(args[at + 1..].iter().cloned())
        .collect();
    let first = found || program.starts_with('/');
    plain.insert(if first { 0 } else { plain.len() }, typed);
    plain
}

#[cfg(test)]
mod tests {
    use super::*;

    fn running(args: &[&str]) -> Running {
        let cmdline = args.join("\0") + "\0";
        Running::read(cmdline.as_bytes(), Some("zsh"), true).unwrap()
    }

    fn typed(entry: &str, args: &[&str]) -> Option<String> {
        command(&[Rule::parse(entry).unwrap()], &running(args))
    }

    #[test]
    fn an_entry_matches_exactly_or_with_a_star() {
        let dev = Some("npm run dev".to_owned());
        assert_eq!(typed("npm run dev", &["npm", "run", "dev"]), dev);
        assert_eq!(typed("npm run dev", &["npm", "run", "dev", "x"]), None);
        assert_eq!(typed("npm run dev", &["npm", "run", "device"]), None);
        assert_eq!(typed("npm run dev *", &["npm", "run", "dev"]), dev);
        assert_eq!(typed("npm run dev *", &["npm", "run", "device"]), None);
        assert_eq!(
            typed("npm run dev *", &["npm", "run", "dev", "--", "--port", "1"]).as_deref(),
            Some("npm run dev -- --port 1")
        );
        assert_eq!(
            typed("npm run *:dev", &["npm", "run", "web:api:dev"]).as_deref(),
            Some("npm run web:api:dev")
        );
        // A quoted star is a star.
        assert_eq!(typed("vitest '*.ts'", &["vitest", "a.ts"]), None);
        assert!(typed("vitest '*.ts'", &["vitest", "*.ts"]).is_some());
    }

    #[test]
    fn variables_are_run_but_not_matched() {
        assert_eq!(
            typed("PORT=3000 A='b c' npm run dev", &["npm", "run", "dev"]).as_deref(),
            Some("PORT=3000 A='b c' npm run dev")
        );
        assert_eq!(
            typed("PORT=$P serve *", &["serve", "a b"]).as_deref(),
            Some("PORT=$P serve 'a b'")
        );
        assert_eq!(
            typed("make A=1", &["make", "A=1"]).as_deref(),
            Some("make A=1")
        );
    }

    #[test]
    fn arguments_come_back_as_the_words_they_were() {
        assert_eq!(
            typed(
                "serve *",
                &["serve", "a b", "it's", "$(rm x)", ";", "", r"c\d"]
            )
            .as_deref(),
            Some(r"serve 'a b' 'it'\''s' '$(rm x)' ';' '' 'c'\\'d'")
        );
        assert_eq!(typed("serve *", &["serve", "a\nrm x"]), None);
    }

    #[test]
    fn scripts_and_renamed_programs_match_as_they_were_typed() {
        for args in [
            &["node", "/usr/bin/npm", "run", "dev"][..],
            &["/usr/bin/env", "node", "/usr/bin/npm", "run", "dev"],
            &["npm run dev\0\0\0\0"],
        ] {
            assert!(typed("npm run dev", args).is_some(), "{args:?}");
        }
        for (entry, args) in [
            ("./dev.sh --hot", &["/bin/sh", "./dev.sh", "--hot"][..]),
            ("python3 app.py", &["python3", "app.py"]),
            ("python -m http.server", &["python", "-m", "http.server"]),
            (
                "cargo watch *",
                &["/c/bin/cargo-watch", "watch", "-x", "run"],
            ),
        ] {
            assert!(typed(entry, args).is_some(), "{entry}");
        }
        assert_eq!(typed("http.server", &["python", "-m", "http.server"]), None);
        // A title lost the `--` that these flags need.
        assert_eq!(typed("npm run dev *", &["npm run dev --port 1\0\0"]), None);
        let mut cargo = running(&["target/debug/app"]);
        cargo.started = vec!["/rust/bin/cargo".into(), "run".into()];
        assert!(command(&[Rule::parse("cargo run").unwrap()], &cargo).is_some());
        assert_eq!(cargo.label(), "cargo run");
    }

    #[test]
    fn a_shell_at_its_prompt_runs_nothing_and_a_pipe_is_not_whole() {
        for shell in ["-zsh\0", "/bin/bash\0-l\0", "fish\0"] {
            assert_eq!(Running::read(shell.as_bytes(), None, true), None);
        }
        let piped = Running::read(b"npm\0run\0dev\0", None, false).unwrap();
        let rules = [Rule::parse("npm run dev").unwrap()];
        assert_eq!(command(&rules, &piped), None);
        assert_eq!(piped.label(), "npm run dev");
        let long = format!("serve\0{}\0", "x".repeat(MAX));
        let long = Running::read(long.as_bytes(), None, true).unwrap();
        assert!(!long.whole && long.label() == "serve");
        let odd = running(&["serve", "\x1b[2Ja", &"y".repeat(99)]).label();
        assert!(
            odd.chars().count() == LABEL && !odd.contains('\x1b'),
            "{odd}"
        );
    }

    #[test]
    fn entries_that_could_never_match_are_refused() {
        for bad in [
            "",
            "  ",
            "npm run dev | tee log",
            "a && b",
            "a > log",
            "a &",
            "serve $PORT",
            "serve `x`",
            "serve \"$PORT\"",
            "serve 'a",
            "serve \\",
            "* run",
            "PORT=1",
            "a\nb",
        ] {
            assert!(Rule::parse(bad).is_err(), "{bad:?}");
        }
        assert!(Rule::parse("serve '$x' \"a|b\" c\\;d").is_ok());
    }

    #[test]
    fn the_list_is_saved_and_a_broken_file_is_kept() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        assert!(commands(root).unwrap().is_empty());
        add(root, " npm run dev ").unwrap();
        add(root, "vim *").unwrap();
        add(root, "npm run dev").unwrap();
        assert_eq!(commands(root).unwrap(), ["npm run dev", "vim *"]);
        assert!(remove(root, "vim").is_err());
        assert_eq!(remove(root, "npm run dev").unwrap(), ["vim *"]);
        assert_eq!(fs::read_dir(root).unwrap().count(), 1);

        fs::write(root.join(FILE), "{oops").unwrap();
        assert!(rules(root).is_empty());
        assert!(add(root, "x").is_err() && remove(root, "vim *").is_err());
        assert_eq!(fs::read(root.join(FILE)).unwrap(), b"{oops");
    }
}
