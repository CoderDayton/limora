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
    "archive-02",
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
    "arrow-up-02",
    "arrow-down-02",
    "robot-01",
    "refresh",
    "add-01",
    "cancel-01",
    "layout-2-column",
    "layout-2-row",
    "arrow-expand-01",
    "arrow-shrink-01",
    "change-screen-mode",
    "link-square-02",
    "folder-02",
    "folder-open",
    "folder-add",
    "file-add",
    "file-duplicate",
    "more-horizontal",
    "pencil-edit-01",
    "delete-02",
    "copy-01",
    "sidebar-left",
    "search-01",
    "clock-04",
    "view",
    "view-off-slash",
    "filter-horizontal",
    "unfold-less",
    "minus-sign",
    "square",
);

macro_rules! drawn {
    ($($name:literal),* $(,)?) => {
        const DRAWN: &[(&str, &[u8])] = &[$((
            concat!("ui/", $name, ".svg"),
            include_bytes!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/assets/ui/",
                $name,
                ".svg"
            )),
        )),*];
    };
}

drawn!(
    "chevron-left",
    "chevron-right",
    "chevron-down",
    "chevron-up",
    "spinner",
    "pin",
    "detach",
    "zoom-in",
    "wrap",
    "flare-left-fill",
    "flare-left-line",
    "flare-right-fill",
    "flare-right-line",
    "undo",
    "tag",
    "commit",
);

pub(crate) struct Assets;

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
