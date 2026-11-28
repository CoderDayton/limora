use super::{
    downloads::{OXFMT, RUFF, Tool},
    servers::{Lookup, root},
};
use anyhow::{Context as _, Result, bail, ensure};
use std::{
    io::{Read, Write},
    ops::Range,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicU64, Ordering},
    thread,
    time::{Duration, Instant},
};

const TIMEOUT: Duration = Duration::from_secs(10);
const OXFMT_FILES: &[&str] = &[
    "js", "mjs", "cjs", "jsx", "ts", "mts", "cts", "tsx", "json", "jsonc", "json5", "css", "scss",
    "less", "html", "htm", "vue", "svelte", "yaml", "yml", "md", "mdx", "graphql", "gql",
];
const OXFMT_CONFIGS: &[&str] = &[".oxfmtrc.json", ".oxfmtrc.jsonc"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Oxfmt,
    Ruff,
}

#[derive(Clone, Debug)]
pub struct Formatter {
    pub(crate) program: PathBuf,
    pub(crate) install: Option<&'static Tool>,
    kind: Kind,
    file: PathBuf,
}

impl Formatter {
    pub(crate) fn for_file(file: &Path, downloads: bool) -> Option<Self> {
        Self::with(file, &Lookup::new(downloads).with_project(file))
    }

    fn with(file: &Path, lookup: &Lookup) -> Option<Self> {
        let extension = file.extension()?.to_str()?.to_ascii_lowercase();
        let (kind, tool) = if OXFMT_FILES.contains(&extension.as_str()) {
            (Kind::Oxfmt, &OXFMT)
        } else if matches!(extension.as_str(), "py" | "pyi") {
            (Kind::Ruff, &RUFF)
        } else {
            return None;
        };
        let (program, install) = lookup.resolve(tool.name, Some(tool), true)?;
        Some(Self {
            program,
            install,
            kind,
            file: file.to_owned(),
        })
    }

    pub(crate) fn installed(self, program: PathBuf) -> Self {
        Self {
            program,
            install: None,
            ..self
        }
    }

    pub(crate) fn run(&self, text: &str) -> Result<String> {
        match self.kind {
            Kind::Oxfmt => self.oxfmt(text),
            Kind::Ruff => {
                let mut command = Command::new(&self.program);
                command
                    .args(["format", "--stdin-filename"])
                    .arg(&self.file)
                    .arg("-");
                if let Some(folder) = self.file.parent() {
                    command.current_dir(folder);
                }
                run(command, Some(text))
            }
        }
    }

    fn oxfmt(&self, text: &str) -> Result<String> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let name = self.file.file_name().context("the file has no name")?;
        let scratch = scratch_root()?.join(format!(
            "limora-format-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&scratch)?;
        let formatted = self.oxfmt_in(&scratch, &scratch.join(name), text);
        let _ = std::fs::remove_dir_all(&scratch);
        formatted
    }

    fn oxfmt_in(&self, scratch: &Path, copy: &Path, text: &str) -> Result<String> {
        std::fs::write(copy, text)?;
        let mut command = Command::new(&self.program);
        if let Some(config) = oxfmt_config(&self.file) {
            command.arg("-c").arg(config);
        }
        command.arg(copy).current_dir(scratch);
        run(command, None)?;
        Ok(std::fs::read_to_string(copy)?)
    }
}

fn scratch_root() -> Result<PathBuf> {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|folder| folder.is_absolute() && folder.is_dir());
    runtime
        .or_else(|| super::downloads::folder().map(|folder| folder.join(".format")))
        .context("no private folder to format in")
}

fn oxfmt_config(file: &Path) -> Option<PathBuf> {
    let project = root(file);
    file.parent()?
        .ancestors()
        .take_while(|folder| folder.starts_with(&project))
        .flat_map(|folder| OXFMT_CONFIGS.iter().map(move |name| folder.join(name)))
        .find(|config| config.is_file())
}

fn run(mut command: Command, input: Option<&str>) -> Result<String> {
    let mut child = command
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("the formatter did not start")?;
    if let (Some(text), Some(mut stdin)) = (input, child.stdin.take()) {
        let text = text.to_owned();
        thread::spawn(move || stdin.write_all(text.as_bytes()));
    }
    let output = child.stdout.take().map(read_all);
    let errors = child.stderr.take().map(read_all);
    let deadline = Instant::now() + TIMEOUT;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            bail!(
                "the formatter took longer than {} seconds",
                TIMEOUT.as_secs()
            );
        }
        thread::sleep(Duration::from_millis(10));
    };
    let joined = |reader: Option<thread::JoinHandle<String>>| {
        reader
            .and_then(|reader| reader.join().ok())
            .unwrap_or_default()
    };
    let (output, errors) = (joined(output), joined(errors));
    if !status.success() {
        let first = errors.lines().map(tidy).find(|line| !line.is_empty());
        bail!("{}", first.unwrap_or("the formatter failed"));
    }
    ensure!(
        !output.is_empty() || input.is_none_or(|text| text.trim().is_empty()),
        "the formatter returned nothing"
    );
    Ok(output)
}

fn tidy(line: &str) -> &str {
    let line = line.trim().trim_start_matches(['×', '✘', '✗']).trim_start();
    line.strip_prefix("x ").unwrap_or(line)
}

fn read_all(mut from: impl Read + Send + 'static) -> thread::JoinHandle<String> {
    thread::spawn(move || {
        let mut text = String::new();
        let _ = from.read_to_string(&mut text);
        text
    })
}

pub(crate) fn changed_span(old: &str, new: &str) -> (Range<usize>, Range<usize>) {
    let prefix: usize = old
        .chars()
        .zip(new.chars())
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len_utf8())
        .sum();
    let suffix: usize = old[prefix..]
        .chars()
        .rev()
        .zip(new[prefix..].chars().rev())
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len_utf8())
        .sum();
    (prefix..old.len() - suffix, prefix..new.len() - suffix)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_changed_span_is_replaced() {
        let old = "fn f( a ){a}\n";
        let new = "fn f(a) {\n    a\n}\n";
        let (from, to) = changed_span(old, new);
        assert_eq!(&old[from.clone()], " a ){a");
        assert_eq!(&new[to.clone()], "a) {\n    a\n");
        assert_eq!(changed_span("same", "same"), (4..4, 4..4));
        let (from, to) = changed_span("é x", "é  x");
        assert_eq!((from, to), (3..3, 3..4));
    }

    #[test]
    fn languages_map_to_their_formatter() {
        let temp = tempfile::tempdir().unwrap();
        let lookup = |file: &Path| {
            let path = std::ffi::OsString::new();
            let store = Some(temp.path().to_owned());
            Formatter::with(file, &Lookup::within(&path, store, true))
        };
        let ts = lookup(&temp.path().join("a.ts")).unwrap();
        assert_eq!(ts.kind, Kind::Oxfmt);
        assert!(ts.install.is_some());
        assert_eq!(lookup(&temp.path().join("a.py")).unwrap().kind, Kind::Ruff);
        assert!(lookup(&temp.path().join("a.rs")).is_none());
    }

    #[test]
    fn formatting_uses_the_project_s_own_oxfmt() {
        let temp = tempfile::tempdir().unwrap();
        let repo = temp.path().join("web");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        let local = repo.join("node_modules/.bin/oxfmt");
        std::fs::create_dir_all(local.parent().unwrap()).unwrap();
        std::fs::write(&local, "").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&local, std::fs::Permissions::from_mode(0o755)).unwrap();
        let file = repo.join("src/app.ts");
        let path = std::ffi::OsString::new();
        let lookup = Lookup::within(&path, None, false).with_project(&file);
        let formatter = Formatter::with(&file, &lookup).unwrap();
        assert_eq!(formatter.program, local);
        assert!(formatter.install.is_none());
    }

    #[test]
    fn the_nearest_oxfmt_config_in_the_project_applies() {
        let temp = tempfile::tempdir().unwrap();
        let repo = temp.path().join("repo");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::create_dir_all(repo.join("web/src")).unwrap();
        std::fs::write(temp.path().join(".oxfmtrc.json"), "{}").unwrap();
        let file = repo.join("web/src/app.ts");
        assert_eq!(oxfmt_config(&file), None, "outside the project");
        std::fs::write(repo.join(".oxfmtrc.json"), "{}").unwrap();
        std::fs::write(repo.join("web/.oxfmtrc.jsonc"), "{}").unwrap();
        assert_eq!(oxfmt_config(&file), Some(repo.join("web/.oxfmtrc.jsonc")));
    }

    #[test]
    fn a_failing_formatter_reports_its_error() {
        let mut command = Command::new("sh");
        command.args(["-c", "cat >/dev/null; echo '  x bad syntax' >&2; exit 2"]);
        let error = run(command, Some("x")).unwrap_err();
        assert_eq!(error.to_string(), "bad syntax");
        assert_eq!(tidy("× Unexpected token"), "Unexpected token");
        let mut command = Command::new("sh");
        command.args(["-c", "tr a b"]);
        assert_eq!(run(command, Some("aa")).unwrap(), "bb");
    }
}
