//! The UI's line icons: the Hugeicons the app uses, compiled in and served to
//! GPUI's `svg()` by path (`hugeicons/<name>.svg`), so they stay vector and take
//! the text colour. See `assets/hugeicons/LICENSE-HUGEICONS`.
use gpui::{AssetSource, Result, SharedString};
use std::borrow::Cow;

macro_rules! icons {
    ($($name:literal),* $(,)?) => {
        const ICONS: &[(&str, &[u8])] = &[$((
            concat!("hugeicons/", $name, ".svg"),
            include_bytes!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/assets/hugeicons/",
                $name,
                ".svg"
            )),
        )),*];
    };
}

icons!(
    "home-01",
    "rocket-01",
    "source-code",
    "code-folder",
    "laptop-programming",
    "bug-01",
    "flash",
    "globe",
    "cloud",
    "database",
    "server-stack-01",
    "shield-01",
    "book-open-01",
    "paint-board",
    "camera-01",
    "music-note-01",
    "game-controller-01",
    "star",
    "favourite",
    "settings-01",
    "help-circle",
    "keyboard",
    "command-line",
    "folder-01",
    "file-01",
    "git-branch",
    "arrow-right-01",
    "arrow-down-01",
    "arrow-up-01",
    "robot-01",
    "refresh",
    "add-01",
    "cancel-01",
    "layout-2-column",
    "layout-2-row",
    "maximize-01",
    "minimize-01",
    "more-horizontal",
    "pencil-edit-01",
    "delete-02",
    "copy-01",
    "sidebar-left",
    "search-01",
    "filter-horizontal",
    "unfold-less",
    "minus-sign",
    "square",
);

/// Drawn for the app rather than taken from Hugeicons: a ring with a turning
/// arc, a pushpin, and a slashed circle.
const DRAWN: &[(&str, &[u8])] = &[
    (
        "ui/spinner.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/ui/spinner.svg"
        )),
    ),
    (
        "ui/pin.svg",
        include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/ui/pin.svg")),
    ),
    (
        "ui/detach.svg",
        include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/ui/detach.svg")),
    ),
    (
        "ui/zoom-in.svg",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/ui/zoom-in.svg"
        )),
    ),
];

pub(super) struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        Ok(ICONS
            .iter()
            .chain(DRAWN)
            .find(|(name, _)| *name == path)
            .map(|(_, svg)| Cow::Borrowed(*svg)))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        Ok(ICONS
            .iter()
            .chain(DRAWN)
            .filter(|(name, _)| name.starts_with(path))
            .map(|(name, _)| SharedString::from(*name))
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_is_an_svg() {
        for (name, svg) in ICONS.iter().chain(DRAWN) {
            assert!(svg.starts_with(b"<svg"), "{name}");
        }
    }
}
