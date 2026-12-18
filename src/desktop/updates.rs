//! Update checks against the GitHub releases of Limora. Nothing is
//! downloaded: a newer release is only pointed to.
use crate::desktop::{
    shell::Shell,
    ui::{
        components::zpx,
        theme::{radius, space, token::Tone},
    },
};
use anyhow::{Context as _, Result, bail};
use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div,
};
use serde_json::Value;
use std::{cmp::Ordering, process::Command};

const RELEASES: &str = "https://api.github.com/repos/CoderDayton/limora/releases?per_page=30";
const TIMEOUT: &str = "10";

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Release {
    pub version: String,
    pub url: String,
}

/// `1.2.3` or `v1.2.3-rc.1` as numbers and its pre-release parts.
fn parse(version: &str) -> Option<(Vec<u64>, Vec<&str>)> {
    let version = version.trim().trim_start_matches(['v', 'V']);
    let version = version.split('+').next()?;
    let (core, pre) = match version.split_once('-') {
        Some((core, pre)) => (core, pre.split('.').collect()),
        None => (version, Vec::new()),
    };
    let numbers = core
        .split('.')
        .map(|part| part.parse().ok())
        .collect::<Option<Vec<u64>>>()?;
    (!numbers.is_empty()).then_some((numbers, pre))
}

/// Semver order; `None` when either is not a version.
fn compare(a: &str, b: &str) -> Option<Ordering> {
    let (a_core, a_pre) = parse(a)?;
    let (b_core, b_pre) = parse(b)?;
    let len = a_core.len().max(b_core.len());
    let pad = |core: &[u64], at: usize| core.get(at).copied().unwrap_or(0);
    for at in 0..len {
        match pad(&a_core, at).cmp(&pad(&b_core, at)) {
            Ordering::Equal => {}
            order => return Some(order),
        }
    }
    // A release outranks its pre-releases.
    Some(match (a_pre.is_empty(), b_pre.is_empty()) {
        (true, true) => Ordering::Equal,
        (true, false) => Ordering::Greater,
        (false, true) => Ordering::Less,
        (false, false) => {
            for (x, y) in a_pre.iter().zip(&b_pre) {
                let order = match (x.parse::<u64>(), y.parse::<u64>()) {
                    (Ok(x), Ok(y)) => x.cmp(&y),
                    (Ok(_), Err(_)) => Ordering::Less,
                    (Err(_), Ok(_)) => Ordering::Greater,
                    (Err(_), Err(_)) => x.cmp(y),
                };
                if order != Ordering::Equal {
                    return Some(order);
                }
            }
            a_pre.len().cmp(&b_pre.len())
        }
    })
}

/// The newest published release in a GitHub releases answer; pre-releases
/// count only when `prerelease` is set.
fn latest(body: &Value, prerelease: bool) -> Option<Release> {
    body.as_array()?
        .iter()
        .filter(|release| release["draft"] != true)
        .filter(|release| prerelease || release["prerelease"] != true)
        .filter_map(|release| {
            let tag = release["tag_name"].as_str()?;
            parse(tag)?;
            Some(Release {
                version: tag.trim_start_matches(['v', 'V']).to_owned(),
                url: release["html_url"].as_str()?.to_owned(),
            })
        })
        .max_by(|a, b| compare(&a.version, &b.version).unwrap_or(Ordering::Equal))
}

/// The release to offer over `current`, if any is newer.
fn newer(body: &Value, prerelease: bool, current: &str) -> Option<Release> {
    latest(body, prerelease)
        .filter(|release| compare(&release.version, current) == Some(Ordering::Greater))
}

fn fetch() -> Result<Value> {
    let output = Command::new("curl")
        .args([
            "-sS",
            "-L",
            "-m",
            TIMEOUT,
            "-H",
            "Accept: application/vnd.github+json",
            "-w",
            "\n%{http_code}",
            RELEASES,
        ])
        .output()
        .context("curl is not installed")?;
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
    let text = String::from_utf8_lossy(&output.stdout);
    let (body, code) = text.rsplit_once('\n').unwrap_or(("", &text));
    match code.trim() {
        "200" => serde_json::from_str(body).context("unreadable answer"),
        "403" | "429" => bail!("rate limited; try again later"),
        code => bail!("GitHub answered {code}"),
    }
}

/// Blocking: a newer release for this build on `channel`, if any.
fn check(channel: &str) -> Result<Option<Release>> {
    Ok(newer(
        &fetch()?,
        channel != "stable",
        env!("CARGO_PKG_VERSION"),
    ))
}

impl Shell {
    /// One quiet check at launch when automatic checks are on.
    pub(crate) fn check_updates_on_launch(cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let Ok(Some(channel)) = this.update(cx, |this, _| {
                let settings = &this.settings;
                settings
                    .flag("general.auto_update")
                    .then(|| settings.text("general.channel"))
            }) else {
                return;
            };
            let found = cx
                .background_executor()
                .spawn(async move { check(&channel) })
                .await;
            if let Ok(Some(release)) = found {
                let _ = this.update(cx, |this, cx| {
                    this.update = Some(release);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// The About button: check now and say what was found.
    pub(crate) fn check_updates_now(&mut self, key: &'static str, cx: &mut Context<Self>) {
        let channel = self.settings.text("general.channel");
        self.settings_ui.note = Some((key, "Checking…".into(), None));
        cx.spawn(async move |this, cx| {
            let found = cx
                .background_executor()
                .spawn(async move { check(&channel) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.settings_ui.note = Some(match found {
                    Ok(None) => (key, "Up to date".into(), None),
                    Ok(Some(release)) => {
                        let text = format!("Update available v{} — open", release.version);
                        let url = release.url.clone();
                        this.update = Some(release);
                        (key, text, Some(url))
                    }
                    Err(error) => (key, format!("Could not check: {error:#}"), None),
                });
                cx.notify();
            });
        })
        .detach();
    }

    /// A status bar link to a newer release found at launch.
    pub(crate) fn update_item(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let release = self.update.as_ref()?;
        let url = release.url.clone();
        Some(
            div()
                .id("update-available")
                .flex_none()
                .px(zpx(space::S6))
                .rounded(zpx(radius::SM))
                .cursor_pointer()
                .text_color(Tone::Accent.solid())
                .hover(|item| item.underline())
                .child(format!("v{} available", release.version))
                .on_click(cx.listener(move |_, _, _, cx| cx.open_url(&url)))
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_as_semver() {
        assert_eq!(compare("1.2.10", "1.2.9"), Some(Ordering::Greater));
        assert_eq!(compare("v0.2.0", "0.1.15"), Some(Ordering::Greater));
        assert_eq!(compare("1.0", "1.0.0"), Some(Ordering::Equal));
        assert_eq!(compare("1.0.0-rc.1", "1.0.0"), Some(Ordering::Less));
        assert_eq!(compare("1.0.0-rc.2", "1.0.0-rc.10"), Some(Ordering::Less));
        assert_eq!(compare("1.0.0-alpha", "1.0.0-beta"), Some(Ordering::Less));
        assert_eq!(compare("nightly", "1.0.0"), None);
    }

    const RELEASES_JSON: &str = r#"[
        {"tag_name": "v0.3.0-nightly.2", "prerelease": true, "draft": false,
         "html_url": "https://example.test/n2"},
        {"tag_name": "v0.4.0", "prerelease": false, "draft": true,
         "html_url": "https://example.test/draft"},
        {"tag_name": "nightly", "prerelease": true, "draft": false,
         "html_url": "https://example.test/rolling"},
        {"tag_name": "v0.2.1", "prerelease": false, "draft": false,
         "html_url": "https://example.test/021"},
        {"tag_name": "v0.2.0", "prerelease": false, "draft": false,
         "html_url": "https://example.test/020"}
    ]"#;

    #[test]
    fn picks_the_newest_release_for_the_channel() {
        let body: Value = serde_json::from_str(RELEASES_JSON).unwrap();
        let stable = latest(&body, false).unwrap();
        assert_eq!(stable.version, "0.2.1");
        assert_eq!(stable.url, "https://example.test/021");
        assert_eq!(latest(&body, true).unwrap().version, "0.3.0-nightly.2");
        assert_eq!(newer(&body, false, "0.2.1"), None);
        assert_eq!(newer(&body, false, "0.3.0"), None);
        assert_eq!(newer(&body, false, "0.2.0").unwrap().version, "0.2.1");
        assert!(latest(&serde_json::json!([]), true).is_none());
        assert!(latest(&serde_json::json!({"message": "Not Found"}), true).is_none());
    }
}
