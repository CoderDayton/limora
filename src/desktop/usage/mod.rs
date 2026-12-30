//! Plan usage for the accounts Claude Code and Codex are signed in with: each
//! limit window's share used and when it resets. Read with the token each tool
//! keeps on disk and sent only to that tool's own service; tokens are never
//! saved, logged or shown. Requests go through `curl` with the headers on its
//! stdin, so no token appears in a process list.
mod bar;

use anyhow::{Context, Result, bail};
use serde_json::Value;
use std::{
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

const CLAUDE_URL: &str = "https://api.anthropic.com/api/oauth/usage";
const CODEX_URL: &str = "https://chatgpt.com/backend-api/wham/usage";
/// Seconds before a request gives up.
const TIMEOUT: &str = "10";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Provider {
    Claude,
    Codex,
}

impl Provider {
    pub(crate) const ALL: [Provider; 2] = [Provider::Claude, Provider::Codex];

    pub(crate) fn name(self) -> &'static str {
        match self {
            Provider::Claude => "Claude",
            Provider::Codex => "Codex",
        }
    }

    /// The program whose icon stands for the provider.
    pub(crate) fn program(self) -> &'static str {
        match self {
            Provider::Claude => "claude",
            Provider::Codex => "codex",
        }
    }
}

/// One limit window.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Limit {
    /// Short name for tight rows: `5h`, `wk`, or a model's name.
    pub short: String,
    /// Full name: Session, Weekly, or a model's name.
    pub name: String,
    /// A limit on one model rather than the whole plan.
    pub scoped: bool,
    /// Percent used, 0 to 100.
    pub used: f32,
    /// When it resets, in Unix milliseconds.
    pub resets_at: Option<u64>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Usage {
    pub provider: Provider,
    pub plan: Option<String>,
    pub limits: Vec<Limit>,
    /// Why the usage could not be read; `limits` is then empty.
    pub error: Option<String>,
    /// When it was read, in Unix milliseconds.
    pub at: u64,
}

impl Usage {
    /// The limit closest to running out; ties go to the first.
    pub(crate) fn tightest(&self) -> Option<&Limit> {
        self.limits.iter().filter(|limit| !limit.scoped).fold(
            None,
            |best: Option<&Limit>, limit| match best {
                Some(best) if best.used >= limit.used => Some(best),
                _ => Some(limit),
            },
        )
    }
}

pub(crate) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as u64)
}

/// Every signed-in provider's usage. A provider without a sign-in on this
/// machine is left out; one that fails to answer carries its error.
pub(crate) fn fetch_all() -> Vec<Usage> {
    // Each request may wait out its timeout; ask every provider at once.
    std::thread::scope(|scope| {
        let reads: Vec<_> = Provider::ALL
            .into_iter()
            .map(|provider| scope.spawn(move || fetch(provider)))
            .collect();
        reads
            .into_iter()
            .filter_map(|read| read.join().ok().flatten())
            .collect()
    })
}

fn fetch(provider: Provider) -> Option<Usage> {
    let at = now_ms();
    let result = match provider {
        Provider::Claude => fetch_claude(at),
        Provider::Codex => fetch_codex(at),
    };
    result.transpose().map(|result| {
        result.unwrap_or_else(|error| Usage {
            provider,
            plan: None,
            limits: Vec::new(),
            error: Some(format!("{error:#}")),
            at,
        })
    })
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

fn config_dir(variable: &str, fallback: &str) -> Option<PathBuf> {
    std::env::var_os(variable)
        .map(PathBuf::from)
        .or_else(|| Some(home()?.join(fallback)))
}

fn read_json(path: PathBuf) -> Option<Value> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

fn fetch_claude(at: u64) -> Result<Option<Usage>> {
    let Some(file) = config_dir("CLAUDE_CONFIG_DIR", ".claude")
        .and_then(|dir| read_json(dir.join(".credentials.json")))
    else {
        return Ok(None);
    };
    let oauth = &file["claudeAiOauth"];
    let Some(token) = oauth["accessToken"].as_str() else {
        return Ok(None);
    };
    let plan = claude_plan(
        oauth["subscriptionType"].as_str(),
        oauth["rateLimitTier"].as_str(),
    );
    let headers = format!(
        "Authorization: Bearer {token}\nanthropic-beta: oauth-2025-04-20\nUser-Agent: claude-code/2.1.0\n"
    );
    let body = get(CLAUDE_URL, &headers, "run claude to sign in again")?;
    Ok(Some(Usage {
        provider: Provider::Claude,
        plan,
        limits: claude_limits(&body),
        error: None,
        at,
    }))
}

fn fetch_codex(at: u64) -> Result<Option<Usage>> {
    let Some(file) =
        config_dir("CODEX_HOME", ".codex").and_then(|dir| read_json(dir.join("auth.json")))
    else {
        return Ok(None);
    };
    let tokens = &file["tokens"];
    let Some(token) = tokens["access_token"].as_str() else {
        return Ok(None);
    };
    let mut headers =
        format!("Authorization: Bearer {token}\nUser-Agent: codex-cli\nOpenAI-Beta: codex-1\n");
    if let Some(account) = tokens["account_id"].as_str() {
        headers.push_str(&format!("ChatGPT-Account-Id: {account}\n"));
    }
    let body = get(CODEX_URL, &headers, "run codex to sign in again")?;
    Ok(Some(Usage {
        provider: Provider::Codex,
        plan: body["plan_type"].as_str().map(title_case),
        limits: codex_limits(&body),
        error: None,
        at,
    }))
}

/// GET `url` with `headers` given on curl's stdin.
fn get(url: &str, headers: &str, sign_in: &str) -> Result<Value> {
    let mut child = Command::new("curl")
        .args([
            "-sS",
            "-m",
            TIMEOUT,
            "-H",
            "@-",
            "-w",
            "\n%{http_code}",
            url,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("curl is not installed")?;
    // Always reap curl, even when it exits before reading its headers.
    let written = match child.stdin.take() {
        Some(mut stdin) => stdin.write_all(headers.as_bytes()).context("curl stdin"),
        None => Err(anyhow::anyhow!("no curl stdin")),
    };
    let output = child.wait_with_output()?;
    if !output.status.success() {
        let error = String::from_utf8_lossy(&output.stderr);
        bail!(
            "{}",
            error
                .lines()
                .next()
                .unwrap_or("request failed")
                .trim_start_matches("curl: ")
        );
    }
    written?;
    let text = String::from_utf8_lossy(&output.stdout);
    let (body, code) = text.rsplit_once('\n').unwrap_or(("", &text));
    match code.trim() {
        "200" => serde_json::from_str(body).context("unreadable answer"),
        "401" | "403" => bail!("signed out: {sign_in}"),
        "429" => bail!("rate limited; try again soon"),
        code => bail!("service answered {code}"),
    }
}

/// `max` on the 5x tier reads `Max 5x`.
fn claude_plan(subscription: Option<&str>, tier: Option<&str>) -> Option<String> {
    let plan = title_case(subscription?);
    let multiple = tier
        .and_then(|tier| tier.rsplit('_').next())
        .filter(|last| last.ends_with('x') && last[..last.len() - 1].parse::<u32>().is_ok());
    Some(match multiple {
        Some(multiple) => format!("{plan} {multiple}"),
        None => plan,
    })
}

fn title_case(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

fn limit(short: &str, name: &str, scoped: bool, used: f64, resets_at: Option<u64>) -> Limit {
    Limit {
        short: short.into(),
        name: name.into(),
        scoped,
        used: used.clamp(0., 100.) as f32,
        resets_at,
    }
}

fn claude_limits(body: &Value) -> Vec<Limit> {
    let listed: Vec<Limit> = body["limits"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let used = entry["percent"].as_f64()?;
            let resets_at = entry["resets_at"].as_str().and_then(rfc3339_ms);
            match entry["kind"].as_str()? {
                "session" => Some(limit("5h", "Session", false, used, resets_at)),
                "weekly_all" => Some(limit("wk", "Weekly", false, used, resets_at)),
                "weekly_scoped" => {
                    let model = entry["scope"]["model"]["display_name"].as_str()?;
                    Some(limit(model, model, true, used, resets_at))
                }
                _ => None,
            }
        })
        .collect();
    if !listed.is_empty() {
        return listed;
    }
    // Older answers carry only the two plan windows.
    [
        ("five_hour", "5h", "Session"),
        ("seven_day", "wk", "Weekly"),
    ]
    .into_iter()
    .filter_map(|(key, short, name)| {
        let window = &body[key];
        let used = window["utilization"].as_f64()?;
        Some(limit(
            short,
            name,
            false,
            used,
            window["resets_at"].as_str().and_then(rfc3339_ms),
        ))
    })
    .collect()
}

fn codex_limits(body: &Value) -> Vec<Limit> {
    ["primary_window", "secondary_window"]
        .into_iter()
        .filter_map(|key| {
            let window = &body["rate_limit"][key];
            let used = window["used_percent"].as_f64()?;
            let seconds = window["limit_window_seconds"].as_u64().unwrap_or(0);
            let (short, name) = match seconds {
                18_000 => ("5h".to_owned(), "Session".to_owned()),
                604_800 => ("wk".to_owned(), "Weekly".to_owned()),
                0 => ("?".to_owned(), "Limit".to_owned()),
                seconds => {
                    let span = span(seconds * 1000);
                    (span.clone(), span)
                }
            };
            let resets_at = window["reset_at"].as_u64().map(|seconds| seconds * 1000);
            Some(limit(&short, &name, false, used, resets_at))
        })
        .collect()
}

/// `2026-11-09T06:30:00.875126+00:00` in Unix milliseconds.
pub(super) fn rfc3339_ms(text: &str) -> Option<u64> {
    let number = |range: std::ops::Range<usize>| text.get(range)?.parse::<i64>().ok();
    let (year, month, day) = (number(0..4)?, number(5..7)?, number(8..10)?);
    let (hour, minute, second) = (number(11..13)?, number(14..16)?, number(17..19)?);
    let rest = text.get(19..)?;
    let zone = rest.find(['Z', 'z', '+', '-'])?;
    let fraction = rest[..zone].strip_prefix('.').map_or(0, |digits| {
        format!("{digits:0<3}")[..3].parse::<i64>().unwrap_or(0)
    });
    let offset = match &rest[zone..] {
        "Z" | "z" => 0,
        zone => {
            let sign = if zone.starts_with('-') { -1 } else { 1 };
            let hours = zone.get(1..3)?.parse::<i64>().ok()?;
            let minutes = zone.get(4..6)?.parse::<i64>().ok()?;
            sign * (hours * 60 + minutes) * 60
        }
    };
    // Days from the civil date (Howard Hinnant's algorithm).
    let (y, m) = if month <= 2 {
        (year - 1, month + 9)
    } else {
        (year, month - 3)
    };
    let era = y.div_euclid(400);
    let year_of_era = y - era * 400;
    let day_of_year = (153 * m + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    let days = era * 146_097 + day_of_era - 719_468;
    let seconds = days * 86_400 + hour * 3600 + minute * 60 + second - offset;
    u64::try_from(seconds * 1000 + fraction).ok()
}

/// A span as its two largest units: `2d 12h`, `1h 56m`, `45m`, `<1m`.
pub(crate) fn span(ms: u64) -> String {
    let minutes = ms / 60_000;
    let (days, hours, minutes) = (minutes / 1440, minutes / 60 % 24, minutes % 60);
    match (days, hours, minutes) {
        (0, 0, 0) => "<1m".into(),
        (0, 0, minutes) => format!("{minutes}m"),
        (0, hours, minutes) => format!("{hours}h {minutes}m"),
        (days, hours, _) => format!("{days}d {hours}h"),
    }
}

/// Time left until `resets_at`, or nothing once it has passed.
pub(crate) fn until(resets_at: Option<u64>, now: u64) -> Option<String> {
    resets_at.filter(|at| *at > now).map(|at| span(at - now))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn claude_limits_come_from_the_limit_list() {
        let body = json!({
            "five_hour": {"utilization": 34.0, "resets_at": "2026-11-09T06:30:00.875126+00:00"},
            "limits": [
                {"kind": "session", "percent": 34, "resets_at": "2026-11-09T06:30:00.875126+00:00"},
                {"kind": "weekly_all", "percent": 68, "resets_at": "2026-11-11T17:00:00+00:00"},
                {"kind": "weekly_scoped", "percent": 0, "resets_at": "2026-11-11T17:00:00+00:00",
                 "scope": {"model": {"display_name": "Fable"}}},
                {"kind": "something_new", "percent": 5}
            ]
        });
        let limits = claude_limits(&body);
        let names: Vec<_> = limits.iter().map(|limit| limit.short.as_str()).collect();
        assert_eq!(names, ["5h", "wk", "Fable"]);
        assert_eq!(limits[1].used, 68.);
        assert_eq!(limits[0].resets_at, Some(1_794_205_800_875));
        let usage = Usage {
            provider: Provider::Claude,
            plan: None,
            limits,
            error: None,
            at: 0,
        };
        // A model's own limit never counts as the plan's tightest.
        assert_eq!(usage.tightest().unwrap().short, "wk");
    }

    #[test]
    fn claude_falls_back_to_the_plan_windows() {
        let body = json!({"five_hour": {"utilization": 12.5, "resets_at": "2026-11-09T06:30:00Z"}});
        let limits = claude_limits(&body);
        assert_eq!(
            (limits.len(), limits[0].name.as_str(), limits[0].used),
            (1, "Session", 12.5)
        );
    }

    #[test]
    fn codex_windows_are_named_by_length() {
        let body = json!({"plan_type": "plus", "rate_limit": {
            "primary_window": {"used_percent": 1, "limit_window_seconds": 18000, "reset_at": 1794214566},
            "secondary_window": {"used_percent": 54, "limit_window_seconds": 604800, "reset_at": 1794502721}
        }});
        let limits = codex_limits(&body);
        assert_eq!(
            (limits[0].short.as_str(), limits[1].short.as_str()),
            ("5h", "wk")
        );
        assert_eq!(limits[1].resets_at, Some(1_794_502_721_000));
    }

    #[test]
    fn plans_read_like_their_names() {
        assert_eq!(
            claude_plan(Some("max"), Some("default_claude_max_5x")).as_deref(),
            Some("Max 5x")
        );
        assert_eq!(
            claude_plan(Some("pro"), Some("default_claude_ai")).as_deref(),
            Some("Pro")
        );
        assert_eq!(claude_plan(None, None), None);
    }

    #[test]
    fn times_parse_and_spans_read_short() {
        assert_eq!(rfc3339_ms("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(rfc3339_ms("1970-01-01T01:00:00.5+01:00"), Some(500));
        assert_eq!(rfc3339_ms("garbage"), None);
        assert_eq!(span(30_000), "<1m");
        assert_eq!(span(45 * 60_000), "45m");
        assert_eq!(span((116) * 60_000), "1h 56m");
        assert_eq!(span((2 * 1440 + 12 * 60 + 5) * 60_000), "2d 12h");
        assert_eq!(until(Some(10), 20), None);
    }
}
