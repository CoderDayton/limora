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
        State::Recovered => color(theme::WARN),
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
    fn short_age_picks_the_largest_whole_unit() {
        let minutes = |m: u64| Duration::from_secs(m * 60);
        assert_eq!(short_age(Duration::from_secs(59)), "now");
        assert_eq!(short_age(minutes(12)), "12m");
        assert_eq!(short_age(minutes(60)), "1h");
        assert_eq!(short_age(minutes(60 * 24 - 1)), "23h");
        assert_eq!(short_age(minutes(60 * 24 * 3)), "3d");
    }
}
