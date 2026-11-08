//! Display text and tints derived from workspace state.
use crate::desktop::{
    theme::{self, color},
    workspace::{Space, State},
};
use gpui::Hsla;
use std::{path::Path, time::Duration};

pub(super) fn folder_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into(),
    )
}

/// `2 live · 1 recovered`, or `no open sessions`, for a space row.
pub(super) fn summary(space: &Space) -> String {
    let parts: Vec<String> = [(State::Live, "live"), (State::Recovered, "recovered")]
        .into_iter()
        .filter_map(|(state, word)| {
            let count = space.count(state);
            (count > 0).then(|| format!("{count} {word}"))
        })
        .collect();
    if parts.is_empty() {
        return "no open sessions".into();
    }
    parts.join(" · ")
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
