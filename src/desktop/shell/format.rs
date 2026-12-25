//! Display text and tints derived from workspace state.
use crate::desktop::{
    ui::{
        components::zpx,
        program_icons,
        theme::token::{self, Tone},
    },
    workspace::{Session, State},
};
use gpui::{Div, Hsla, ParentElement, Styled, div, img};
use std::{
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub(crate) fn folder_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into(),
    )
}

/// `now`, `12m`, `3h`, `2d`.
/// An age as "2h", the clock time it began ("14:05"), or both, per
/// General → Time format.
pub(crate) fn age_text(age: Duration, format: &str) -> String {
    let clock = || {
        let started = std::time::SystemTime::now()
            .checked_sub(age)
            .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |since| since.as_secs());
        clock_time(started, offset_at(started))
    };
    match format {
        "clock" => clock(),
        "both" => format!("{} · {}", short_age(age), clock()),
        _ => short_age(age),
    }
}

/// `seconds` since the epoch as a 24-hour "HH:MM", shifted by `offset` seconds.
fn clock_time(seconds: u64, offset: i64) -> String {
    let local = (seconds as i64 + offset).rem_euclid(86_400);
    format!("{:02}:{:02}", local / 3600, local / 60 % 60)
}

/// The local zone's offset from UTC in seconds at `seconds` since the
/// epoch, so daylight saving applies to the moment shown; UTC on failure.
fn offset_at(seconds: u64) -> i64 {
    let time = seconds as nix::libc::time_t;
    let mut tm = std::mem::MaybeUninit::<nix::libc::tm>::zeroed();
    // SAFETY: both pointers are valid for the call; localtime_r is the
    // thread-safe form and fills `tm` when it returns non-null.
    let filled = unsafe { !nix::libc::localtime_r(&time, tm.as_mut_ptr()).is_null() };
    if filled {
        // SAFETY: localtime_r succeeded, so `tm` is initialised.
        unsafe { tm.assume_init() }.tm_gmtoff
    } else {
        0
    }
}

/// "+0130" or "-0500" as seconds.
#[cfg(test)]
fn parse_offset(text: &str) -> Option<i64> {
    let sign = match text.get(..1)? {
        "+" => 1,
        "-" => -1,
        _ => return None,
    };
    let hours: i64 = text.get(1..3)?.parse().ok()?;
    let minutes: i64 = text.get(3..5)?.parse().ok()?;
    Some(sign * (hours * 3600 + minutes * 60))
}

pub(crate) fn day_groups(
    times: impl IntoIterator<Item = SystemTime>,
    now: SystemTime,
) -> Vec<&'static str> {
    let day = |at: SystemTime| {
        let seconds = at
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());
        (seconds as i64 + offset_at(seconds)).div_euclid(86_400)
    };
    let today = day(now);
    let mut oldest = i64::MIN;
    times
        .into_iter()
        .map(|time| {
            oldest = oldest.max(today - day(time));
            day_label(oldest)
        })
        .collect()
}

fn day_label(days_ago: i64) -> &'static str {
    match days_ago {
        ..=0 => "Today",
        1 => "Yesterday",
        2..=6 => "This week",
        7..=30 => "This month",
        _ => "Earlier",
    }
}

pub(crate) fn short_age(age: Duration) -> String {
    match age.as_secs() / 60 {
        0 => "now".into(),
        minutes if minutes < 60 => format!("{minutes}m"),
        minutes if minutes < 60 * 24 => format!("{}h", minutes / 60),
        minutes => format!("{}d", minutes / (60 * 24)),
    }
}

pub(crate) fn state_tint(state: State) -> Hsla {
    match state {
        State::Live => Tone::Ok.solid(),
        State::Ended => token::text_faint(),
        State::Recovered => Tone::Recovered.solid(),
    }
}

/// The program in front on a session's terminal, such as `claude` in a shell.
pub(crate) fn front_program(session: &Session) -> &str {
    session.foreground.as_deref().unwrap_or(&session.program)
}

/// A session's program icon: its agent's or shell's mark, or a terminal for
/// anything else.
pub(crate) fn program_badge(session: &Session, tile: f32) -> Div {
    div()
        .relative()
        .size(zpx(tile))
        .flex_none()
        .child(img(program_icons::icon(front_program(session))).size_full())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_time_applies_the_zone_offset() {
        assert_eq!(super::clock_time(14 * 3600 + 5 * 60, 0), "14:05");
        assert_eq!(super::clock_time(30 * 60, -3600), "23:30");
        assert_eq!(super::parse_offset("+0130"), Some(5400));
        assert_eq!(super::parse_offset("-0500"), Some(-18000));
        assert_eq!(super::parse_offset("Z"), None);
    }

    #[test]
    fn the_offset_follows_daylight_saving_at_each_moment() {
        // January and July 2026: zones with daylight saving differ.
        for at in [1_768_478_400u64, 1_784_116_800] {
            let moment = if cfg!(target_os = "macos") {
                ["-r".to_owned(), at.to_string()]
            } else {
                ["-d".to_owned(), format!("@{at}")]
            };
            let date = std::process::Command::new("date")
                .args(moment)
                .arg("+%z")
                .output()
                .expect("date runs");
            let expected = super::parse_offset(String::from_utf8_lossy(&date.stdout).trim());
            assert_eq!(Some(super::offset_at(at)), expected, "at {at}");
        }
    }

    #[test]
    fn day_groups_never_go_back_to_a_newer_day() {
        let now = UNIX_EPOCH + Duration::from_secs(400 * 86_400);
        let ago = |days: u64| now - Duration::from_secs(days * 86_400);
        assert_eq!(
            day_groups([ago(0), ago(1), ago(0), ago(3), ago(1)], now),
            ["Today", "Yesterday", "Yesterday", "This week", "This week"]
        );
    }

    #[test]
    fn day_labels_group_by_calendar_distance() {
        let labels: Vec<_> = [-1, 0, 1, 2, 6, 7, 30, 31].map(day_label).into();
        assert_eq!(
            labels,
            [
                "Today",
                "Today",
                "Yesterday",
                "This week",
                "This week",
                "This month",
                "This month",
                "Earlier"
            ]
        );
    }

    #[test]
    fn short_age_picks_the_largest_whole_unit() {
        let minutes = |m: u64| Duration::from_secs(m * 60);
        assert_eq!(short_age(Duration::from_secs(59)), "now");
        assert_eq!(short_age(minutes(12)), "12m");
        assert_eq!(short_age(minutes(60)), "1h");
        assert_eq!(short_age(minutes(60 * 24 - 1)), "23h");
        assert_eq!(short_age(minutes(60 * 24 * 3)), "3d");
    }
}
