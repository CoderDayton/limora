//! Requests to GitHub, and the login they are sent with. Everything here
//! blocks: call it off the UI thread.
use serde_json::{Value, json};
use std::{
    fmt,
    io::Write,
    process::{Command, Stdio},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

const API: &str = "https://api.github.com";
const TIMEOUT: &str = "30";
/// Where the system keyring keeps a pasted token.
pub(crate) const KEYRING: &str = "limora://github.com";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Error {
    /// No login, or GitHub refused it.
    SignedOut,
    /// Nothing was reached.
    Offline(String),
    Failed(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SignedOut => f.write_str("Sign in to GitHub first"),
            Self::Offline(text) | Self::Failed(text) => f.write_str(text),
        }
    }
}

/// Where a login came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Origin {
    Environment,
    Keyring,
    GitHubCli,
}

#[derive(Clone, PartialEq, Eq)]
struct Login {
    token: String,
    origin: Origin,
}

#[derive(Default)]
struct State {
    login: Option<Login>,
    /// Tokens GitHub no longer accepts, not tried again.
    refused: Vec<String>,
}

/// The connection, shared by the panel and every open pull request.
#[derive(Clone, Default)]
pub(crate) struct Client {
    state: Arc<Mutex<State>>,
}

/// A token goes into a header, so it may hold nothing that ends one.
fn plain(token: &str) -> Option<String> {
    let token = token.trim();
    let safe = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.');
    (!token.is_empty() && token.bytes().all(safe)).then(|| token.to_owned())
}

/// The login GitHub's own command holds, when it is installed.
fn from_cli() -> Option<String> {
    let output = Command::new("gh")
        .args(["auth", "token", "--hostname", "github.com"])
        .stdin(Stdio::null())
        .output()
        .ok()?;
    let token = String::from_utf8(output.stdout).ok()?;
    output.status.success().then(|| plain(&token)).flatten()
}

impl Client {
    /// Use a login already on this machine: the environment's, or the one
    /// GitHub's own command has.
    pub(crate) fn find(&self) -> bool {
        let environment = ["GH_TOKEN", "GITHUB_TOKEN"]
            .iter()
            .filter_map(|name| plain(&std::env::var(name).ok()?))
            .any(|token| self.take(token, Origin::Environment));
        environment || from_cli().is_some_and(|token| self.take(token, Origin::GitHubCli))
    }

    /// Use the token the keyring kept.
    pub(crate) fn restore(&self, saved: &[u8]) -> bool {
        std::str::from_utf8(saved)
            .ok()
            .and_then(plain)
            .is_some_and(|token| self.take(token, Origin::Keyring))
    }

    fn take(&self, token: String, origin: Origin) -> bool {
        let mut state = self.state();
        let fresh = !state.refused.contains(&token);
        if fresh {
            state.login = Some(Login { token, origin });
        }
        fresh
    }

    /// Check a pasted token and use it; the account's name.
    pub(crate) fn try_token(&self, token: &str) -> Result<String, Error> {
        let token = plain(token).ok_or(Error::Failed("That is not a GitHub token".into()))?;
        let login = Login {
            token,
            origin: Origin::Keyring,
        };
        let data = send(&login, "{viewer{login}}", json!({})).map_err(|error| match error {
            Error::SignedOut => Error::Failed("GitHub does not accept this token".into()),
            error => error,
        })?;
        let name = data["viewer"]["login"].as_str().unwrap_or_default();
        self.state().login = Some(login);
        Ok(name.to_owned())
    }

    pub(crate) fn origin(&self) -> Option<Origin> {
        self.state().login.as_ref().map(|login| login.origin)
    }

    pub(crate) fn forget(&self) {
        self.state().login = None;
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Run `call`, dropping a login GitHub no longer accepts.
    fn with<T>(&self, call: impl FnOnce(&Login) -> Result<T, Error>) -> Result<T, Error> {
        let login = self.state().login.clone().ok_or(Error::SignedOut)?;
        let done = call(&login);
        if matches!(done, Err(Error::SignedOut)) {
            let mut state = self.state();
            if state.login.as_ref() == Some(&login) {
                state.login = None;
            }
            if !state.refused.contains(&login.token) {
                state.refused.push(login.token);
            }
        }
        done
    }

    /// The `data` of a GraphQL answer.
    pub(crate) fn query(&self, query: &str, variables: Value) -> Result<Value, Error> {
        self.with(|login| send(login, query, variables))
    }

    /// POST to a REST path that answers with nothing of use.
    pub(crate) fn post(&self, path: &str) -> Result<(), Error> {
        self.with(|login| {
            let (code, body) = request(login, path, "{}")?;
            match code {
                200..300 => Ok(()),
                _ => Err(refusal(code, &body)),
            }
        })
    }
}

fn send(login: &Login, query: &str, variables: Value) -> Result<Value, Error> {
    let body = json!({ "query": query, "variables": variables }).to_string();
    let (code, body) = request(login, "/graphql", &body)?;
    if code != 200 {
        return Err(refusal(code, &body));
    }
    answer(serde_json::from_str(&body).map_err(|_| unreadable())?)
}

fn unreadable() -> Error {
    Error::Failed("GitHub sent an answer that could not be read".into())
}

/// The data of an answer. One field can be refused while the rest is there,
/// so errors only count when what was asked for is missing.
fn answer(mut body: Value) -> Result<Value, Error> {
    let message = body["errors"][0]["message"].as_str().map(str::to_owned);
    let data = body["data"].take();
    let whole = data
        .as_object()
        .is_some_and(|fields| !fields.is_empty() && fields.values().all(|value| !value.is_null()));
    match (whole, message) {
        (true, _) => Ok(data),
        (false, Some(message)) => Err(Error::Failed(message)),
        (false, None) => Err(unreadable()),
    }
}

fn refusal(code: u16, body: &str) -> Error {
    let body: Value = serde_json::from_str(body).unwrap_or_default();
    let message = body["message"].as_str().unwrap_or_default();
    match code {
        401 => Error::SignedOut,
        403 | 429 if message.to_lowercase().contains("rate limit") => {
            Error::Failed("GitHub's rate limit is used up; try again later".into())
        }
        500.. => Error::Offline(format!("GitHub is having trouble ({code})")),
        _ if message.is_empty() => Error::Failed(format!("GitHub answered {code}")),
        _ => Error::Failed(message.to_owned()),
    }
}

/// A value inside double quotes in curl's config.
fn quoted(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' | '\\' => out.extend(['\\', ch]),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch => out.push(ch),
        }
    }
    out.push('"');
    out
}

/// What curl reads on its input: arguments are open to every other program,
/// so the token and the text never go there.
fn config(login: &Login, path: &str, body: &str) -> String {
    let authorization = format!("Authorization: Bearer {}", login.token);
    [
        ("url", format!("{API}{path}")),
        ("header", authorization),
        ("header", "Accept: application/vnd.github+json".into()),
        ("header", "Content-Type: application/json".into()),
        ("data-raw", body.to_owned()),
    ]
    .iter()
    .map(|(key, value)| format!("{key} = {}\n", quoted(value)))
    .collect()
}

fn request(login: &Login, path: &str, body: &str) -> Result<(u16, String), Error> {
    let offline = |text: &str| Error::Offline(text.to_owned());
    let mut child = Command::new("curl")
        .args(["-q", "-sS", "--compressed", "--proto", "=https"])
        .args(["-m", TIMEOUT, "-w", "\n%{http_code}", "-K", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|_| offline("curl is not installed"))?;
    if let Some(mut input) = child.stdin.take() {
        // A curl that stopped early says why itself.
        let _ = input.write_all(config(login, path, body).as_bytes());
    }
    let output = child
        .wait_with_output()
        .map_err(|_| offline("curl did not finish"))?;
    if !output.status.success() {
        let error = String::from_utf8_lossy(&output.stderr);
        let line = error.lines().next().unwrap_or("GitHub was not reached");
        return Err(offline(trim_code(line)));
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let (body, code) = text.rsplit_once('\n').ok_or_else(unreadable)?;
    let code = code.trim().parse().map_err(|_| unreadable())?;
    Ok((code, body.to_owned()))
}

/// curl's message without its `curl: (6) `.
fn trim_code(line: &str) -> &str {
    let line = line.trim_start_matches("curl: ");
    line.strip_prefix('(')
        .and_then(|rest| rest.split_once(") "))
        .map_or(line, |(_, rest)| rest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_that_could_end_its_header_is_refused() {
        assert_eq!(plain(" ghp_a1B2\n").as_deref(), Some("ghp_a1B2"));
        for bad in ["", "a b", "a\"b", "a\nHost: x", "a\\b"] {
            assert_eq!(plain(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn a_refused_login_is_not_used_again() {
        let client = Client::default();
        assert!(client.restore(b"ghp_old\n"));
        assert_eq!(client.origin(), Some(Origin::Keyring));
        let refused: Result<(), _> = client.with(|_| Err(Error::SignedOut));
        assert_eq!(refused, Err(Error::SignedOut));
        assert_eq!(client.origin(), None);
        assert!(!client.restore(b"ghp_old"));
        assert!(client.restore(b"ghp_new"));
    }

    #[test]
    fn text_cannot_leave_its_place_in_the_config() {
        let login = Login {
            token: "ghp_x".into(),
            origin: Origin::Keyring,
        };
        let body = json!({ "body": "a\"\nurl = \"https://evil.test\\" }).to_string();
        let config = config(&login, "/graphql", &body);
        assert_eq!(config.lines().count(), 5);
        assert_eq!(quoted("a\"b\\c\n"), r#""a\"b\\c\n""#);
    }

    #[test]
    fn a_refused_field_does_not_lose_the_rest() {
        let message = json!([{ "message": "no" }]);
        let partial = json!({ "data": { "repository": { "a": 1 } }, "errors": message });
        assert!(answer(partial).is_ok());
        let nothing = json!({ "data": { "repository": null }, "errors": message });
        assert_eq!(answer(nothing), Err(Error::Failed("no".into())));
        assert_eq!(answer(json!({})), Err(unreadable()));
    }

    #[test]
    fn refusals_say_what_github_said() {
        assert_eq!(refusal(401, "{}"), Error::SignedOut);
        assert_eq!(
            refusal(422, r#"{"message":"Head is out of date"}"#),
            Error::Failed("Head is out of date".into())
        );
        assert!(matches!(refusal(502, "<html>"), Error::Offline(_)));
        assert_eq!(
            trim_code("curl: (6) Could not resolve host: api.github.com"),
            "Could not resolve host: api.github.com"
        );
    }
}
