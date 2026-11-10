//! Display text and tints derived from workspace state.
use crate::desktop::{
    components::zpx,
    programs,
    theme::{self, color},
    workspace::{Session, State},
};
use gpui::{Div, Hsla, ParentElement, Styled, div, img};
use std::{path::Path, time::Duration};

pub(super) fn folder_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into(),
    )
}

/// `now`, `12m`, `3h`, `2d`.
/// An age as "2h", the clock time it began ("14:05"), or both, per
/// General → Time format.
pub(super) fn age_text(age: Duration, format: &str) -> String {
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

pub(super) fn short_age(age: Duration) -> String {
    match age.as_secs() / 60 {
        0 => "now".into(),
        minutes if minutes < 60 => format!("{minutes}m"),
        minutes if minutes < 60 * 24 => format!("{}h", minutes / 60),
        minutes => format!("{}d", minutes / (60 * 24)),
    }
}

pub(super) fn state_tint(state: State) -> Hsla {
    match state {
        State::Live => color(theme::OK),
        State::Ended => color(theme::FAINT),
        State::Recovered => color(theme::RECOVERED),
    }
}

/// The program in front on a session's terminal, such as `claude` in a shell.
pub(super) fn front_program(session: &Session) -> &str {
    session.foreground.as_deref().unwrap_or(&session.program)
}

/// A session's program icon: its agent's or shell's mark, or a terminal for
/// anything else.
pub(super) fn program_badge(session: &Session, tile: f32) -> Div {
    div()
        .relative()
        .size(zpx(tile))
        .flex_none()
        .child(img(programs::icon(front_program(session))).size_full())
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
            let date = std::process::Command::new("date")
                .args(["-d", &format!("@{at}"), "+%z"])
                .output()
                .expect("date runs");
            let expected = super::parse_offset(String::from_utf8_lossy(&date.stdout).trim());
            assert_eq!(Some(super::offset_at(at)), expected, "at {at}");
        }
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
