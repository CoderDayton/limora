use std::{
    ffi::OsStr,
    fmt,
    io::Read,
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const LIMIT: Duration = Duration::from_secs(60);
const POLL: Duration = Duration::from_millis(10);
const SHOWN_LINES: usize = 3;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error(String);

impl Error {
    pub(crate) fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

/// git in `dir`, never asking anything, its output piped.
pub(crate) fn command<S: AsRef<OsStr>>(dir: &Path, args: &[S]) -> Command {
    let mut command = Command::new("git");
    #[cfg(test)]
    command
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1");
    command
        .current_dir(dir)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

pub(crate) fn run<S: AsRef<OsStr>>(dir: &Path, args: &[S]) -> Result<String, Error> {
    let mut child = command(dir, args)
        .spawn()
        .map_err(|error| Error::new(format!("git could not start: {error}")))?;
    let out = drain(child.stdout.take());
    let err = drain(child.stderr.take());
    let deadline = Instant::now() + LIMIT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => thread::sleep(POLL),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(Error::new("git took longer than a minute and was stopped"));
            }
            Err(error) => return Err(Error::new(format!("git did not finish: {error}"))),
        }
    };
    let out = out.join().unwrap_or_default();
    let err = err.join().unwrap_or_default();
    if status.success() {
        Ok(out)
    } else {
        // Some refusals, like "nothing to commit", only go to stdout.
        Err(Error::new(message(if err.trim().is_empty() {
            &out
        } else {
            &err
        })))
    }
}

pub(crate) fn drain(pipe: Option<impl Read + Send + 'static>) -> thread::JoinHandle<String> {
    thread::spawn(move || {
        let mut text = String::new();
        if let Some(mut pipe) = pipe {
            let _ = pipe.read_to_string(&mut text);
        }
        text
    })
}

pub(crate) fn message(stderr: &str) -> String {
    let lines: Vec<&str> = stderr
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with("hint:"))
        .map(|line| {
            ["fatal: ", "error: "]
                .iter()
                .find_map(|prefix| line.strip_prefix(prefix))
                .unwrap_or(line)
        })
        .take(SHOWN_LINES)
        .collect();
    if lines.is_empty() {
        "git failed".into()
    } else {
        lines.join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_comes_back_and_failures_carry_git_s_own_words() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let version = run(dir.path(), &["--version"]).expect("git runs");
        assert!(version.starts_with("git version"));
        let failed = run(dir.path(), &["rev-parse", "HEAD"]).expect_err("not a repository");
        assert!(
            failed.to_string().contains("not a git repository"),
            "{failed}"
        );
        assert!(!failed.to_string().starts_with("fatal"));
    }

    #[test]
    fn hints_and_prefixes_are_dropped_from_a_message() {
        let text = "hint: try this\nfatal: it broke\nerror: twice\n\nthird\nfourth\n";
        assert_eq!(message(text), "it broke\ntwice\nthird");
        assert_eq!(message("  \n"), "git failed");
    }
}
