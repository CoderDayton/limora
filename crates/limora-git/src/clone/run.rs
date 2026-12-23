//! git talking to a server: it reports as it goes, can be stopped, and never
//! waits for an answer no one can give it.
use super::{
    address,
    progress::{self, Progress},
};
use crate::cli::{command, drain, message};
use std::{
    env,
    ffi::OsString,
    io::Read,
    path::Path,
    process::{Child, Command},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, RecvTimeoutError},
    },
    thread,
    time::{Duration, Instant},
};

const POLL: Duration = Duration::from_millis(50);
/// How long git gets to remove a half-made clone before it is killed.
const GRACE: Duration = Duration::from_secs(10);
/// How long the last lines are waited for once git is gone: an SSH
/// connection kept open for reuse holds the pipe without writing to it.
const LAST_LINES: Duration = Duration::from_millis(200);

/// Stops the git it was given to, from any thread.
#[derive(Clone, Debug, Default)]
pub struct Cancel(Arc<AtomicBool>);

impl Cancel {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    Cancelled,
    /// The server or the network turned it down, in words to show.
    Failed(String),
}

/// One run that failed: git's own words with it, to decide what to do next.
pub(super) struct Fault {
    pub failure: Failure,
    pub stderr: String,
}

pub(super) struct Run<'a> {
    pub dir: &'a Path,
    /// The address it talks to: named, without a password, in failures.
    pub url: &'a str,
    pub cancel: &'a Cancel,
    pub limit: Option<Duration>,
}

impl Run<'_> {
    pub fn git(&self, args: &[&str], on: &mut dyn FnMut(Progress)) -> Result<String, Fault> {
        let fault = |failure, stderr: &str| Fault {
            failure,
            stderr: stderr.to_owned(),
        };
        let mut git = command(self.dir, args);
        quiet(&mut git, self.dir, self.url);
        let mut child = git.spawn().map_err(|error| {
            let text = format!("git could not start: {error}");
            fault(Failure::Failed(text), "")
        })?;
        let out = drain(child.stdout.take());
        let lines = lines(child.stderr.take());
        let started = Instant::now();
        let (mut stderr, mut open) = (String::new(), true);
        let mut stopping: Option<Instant> = None;
        let mut late = false;
        let mut take = |line: String, stderr: &mut String| match progress::read(&line) {
            Some(progress) => on(progress),
            None => {
                stderr.push_str(&line);
                stderr.push('\n');
            }
        };
        let status = loop {
            if open {
                match lines.recv_timeout(POLL) {
                    Ok(line) => take(line, &mut stderr),
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => open = false,
                }
            } else {
                thread::sleep(POLL / 5);
            }
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => {}
                Err(error) => {
                    let text = format!("git did not finish: {error}");
                    return Err(fault(Failure::Failed(text), &stderr));
                }
            }
            match stopping {
                Some(since) if since.elapsed() > GRACE => {
                    let _ = child.kill();
                }
                Some(_) => {}
                None => {
                    late = self.limit.is_some_and(|limit| started.elapsed() > limit);
                    if late || self.cancel.is_cancelled() {
                        stop(&mut child);
                        stopping = Some(Instant::now());
                    }
                }
            }
        };
        while let Ok(line) = lines.recv_timeout(LAST_LINES) {
            take(line, &mut stderr);
        }
        let out = out.join().unwrap_or_default();
        if status.success() {
            return Ok(out);
        }
        let failure = if self.cancel.is_cancelled() {
            Failure::Cancelled
        } else if late {
            Failure::Failed(format!("{} did not answer", host(self.url)))
        } else {
            Failure::Failed(explain(&stderr, self.url))
        };
        Err(fault(failure, &stderr))
    }
}

/// git's lines as they come. A progress line ends in a carriage return.
fn lines(pipe: Option<impl Read + Send + 'static>) -> mpsc::Receiver<String> {
    let (send, lines) = mpsc::channel();
    thread::spawn(move || {
        let Some(mut pipe) = pipe else { return };
        let (mut chunk, mut line) = ([0; 4096], Vec::new());
        while let Ok(read) = pipe.read(&mut chunk) {
            if read == 0 {
                break;
            }
            for &byte in &chunk[..read] {
                if !matches!(byte, b'\r' | b'\n') {
                    line.push(byte);
                } else if !line.is_empty() {
                    let text = String::from_utf8_lossy(&line).trim_end().to_owned();
                    line.clear();
                    if send.send(text).is_err() {
                        return;
                    }
                }
            }
        }
        if !line.is_empty() {
            let _ = send.send(String::from_utf8_lossy(&line).into_owned());
        }
    });
    lines
}

/// Keep git, and the ssh it starts, from asking for anything.
fn quiet(git: &mut Command, dir: &Path, url: &str) {
    let allowed = if url.starts_with("file:") {
        "https:http:ssh:git:file"
    } else {
        "https:http:ssh:git"
    };
    git.env("GIT_ASKPASS", "")
        .env("SSH_ASKPASS_REQUIRE", "never")
        .env("GIT_ALLOW_PROTOCOL", allowed);
    if env::var_os("GIT_SSH").is_none()
        && let Some(ssh) = ssh(dir)
    {
        git.env("GIT_SSH_COMMAND", ssh);
    }
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(git, 0);
}

/// The user's ssh command, told not to ask. One that is not OpenSSH may not
/// know the option, so it stays as it is.
fn ssh(dir: &Path) -> Option<OsString> {
    let own = env::var("GIT_SSH_COMMAND").ok().or_else(|| {
        let own = crate::cli::run(dir, &["config", "--get", "core.sshCommand"]).ok()?;
        Some(own.trim_end().to_owned())
    });
    let own = own.filter(|own| !own.is_empty());
    let own = own.as_deref().unwrap_or("ssh");
    let program = own.split_whitespace().next()?;
    (program.rsplit('/').next() == Some("ssh")).then(|| format!("{own} -o BatchMode=yes").into())
}

/// Ask git, and what it started, to end. It removes a half-made clone.
fn stop(child: &mut Child) {
    #[cfg(unix)]
    {
        use nix::{
            sys::signal::{Signal, killpg},
            unistd::Pid,
        };
        let group = i32::try_from(child.id()).map(Pid::from_raw);
        if group.is_ok_and(|group| killpg(group, Signal::SIGTERM).is_ok()) {
            return;
        }
    }
    let _ = child.kill();
}

fn host(url: &str) -> String {
    address::identity(url)
        .map(|(host, _)| host)
        .filter(|host| !host.is_empty())
        .unwrap_or_else(|| "The server".into())
}

fn explain(stderr: &str, url: &str) -> String {
    let says = |words: &[&str]| words.iter().any(|words| stderr.contains(words));
    let host = host(url);
    if says(&["Could not resolve host", "Name or service not known"]) {
        format!("{host} could not be found. Check the address and your connection.")
    } else if says(&["Host key verification failed"]) {
        format!("SSH does not know {host} yet. Connect to it once with ssh in a terminal.")
    } else if says(&["Permission denied (", "Too many authentication failures"]) {
        format!("{host} did not accept your SSH key")
    } else if says(&[
        "not found",
        "not appear to be a git repository",
        "does not exist",
        "could not read Username",
        "could not read Password",
        "Authentication failed",
        "returned error: 403",
        "Access denied",
    ]) {
        format!("No repository there, or your git login for {host} cannot see it")
    } else {
        let text = message(stderr);
        match login(url) {
            Some(login) => text.replace(login, ""),
            None => text,
        }
    }
}

/// `user:password@` in an address, as git may repeat it.
fn login(url: &str) -> Option<&str> {
    let rest = url.split_once("://")?.1;
    let host = rest.split('/').next()?;
    let end = host.rfind('@')? + 1;
    Some(&rest[..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failures_say_what_to_do_and_hold_no_password() {
        let at = "https://ada:key@example.com/a/b.git";
        let text = explain(
            "fatal: unable to access 'https://ada:key@example.com/': x",
            at,
        );
        assert_eq!(text, "unable to access 'https://example.com/': x");
        for (stderr, start) in [
            (
                "fatal: could not read Username for 'https://github.com': terminal prompts disabled",
                "No repository there",
            ),
            (
                "ssh: Could not resolve hostname x: Name or service not known",
                "example.com could not be found",
            ),
            ("Host key verification failed.", "SSH does not know"),
            (
                "git@github.com: Permission denied (publickey).",
                "example.com did not accept",
            ),
        ] {
            assert!(explain(stderr, at).starts_with(start), "{stderr}");
        }
    }
}
