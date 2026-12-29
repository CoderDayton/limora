//! The UI's line icons: the Lucide icons the app uses and a few of its own
//! (`ui/`), compiled in and served to GPUI's `svg()` by path
//! (`lucide/<name>.svg`), so they stay vector and take the text colour. See
//! `assets/lucide/LICENSE-LUCIDE`.
use gpui::{AssetSource, Result, SharedString};
use std::borrow::Cow;

macro_rules! icons {
    ($list:ident, $folder:literal: $($name:literal),* $(,)?) => {
        const $list: &[(&str, &[u8])] = &[$((
            concat!($folder, "/", $name, ".svg"),
            include_bytes!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/assets/",
                $folder,
                "/",
                $name,
                ".svg"
            )),
        )),*];
    };
}

icons!(
    ICONS, "lucide":
    "archive",
    "arrow-down",
    "arrow-up",
    "book-open",
    "bot",
    "bug",
    "camera",
    "check",
    "chevron-down",
    "chevron-left",
    "chevron-right",
    "chevron-up",
    "chevrons-down-up",
    "circle-check",
    "circle-dot",
    "circle-question-mark",
    "circle-slash",
    "circle-x",
    "clock",
    "cloud",
    "code",
    "columns-2",
    "copy",
    "copy-plus",
    "database",
    "ellipsis",
    "eye",
    "eye-off",
    "file-diff",
    "file-plus",
    "file-text",
    "folder",
    "folder-code",
    "folder-open",
    "folder-plus",
    "gamepad-2",
    "git-branch",
    "git-commit-horizontal",
    "git-merge",
    "git-pull-request",
    "git-pull-request-closed",
    "git-pull-request-create",
    "git-pull-request-draft",
    "globe",
    "heart",
    "history",
    "house",
    "keyboard",
    "laptop",
    "link",
    "list-checks",
    "maximize-2",
    "message-square",
    "minimize-2",
    "minus",
    "music",
    "palette",
    "panel-left",
    "panel-right",
    "pencil",
    "picture-in-picture-2",
    "pin",
    "plus",
    "rocket",
    "rotate-cw",
    "rows-2",
    "search",
    "server",
    "settings",
    "shield",
    "sliders-horizontal",
    "square",
    "square-arrow-out-up-right",
    "square-terminal",
    "star",
    "tag",
    "text-wrap",
    "trash-2",
    "undo-2",
    "unplug",
    "user-round",
    "x",
    "zap",
);

icons!(
    DRAWN, "ui":
    "flare-left-fill",
    "flare-left-line",
    "flare-right-fill",
    "flare-right-line",
    "lemur",
    "spinner",
    "zoom-in",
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
            let svg = std::str::from_utf8(svg).expect("icons are text");
            // Lucide's open with a licence comment.
            assert!(svg.contains("<svg"), "{name}");
        }
    }

    #[test]
    fn every_space_icon_is_bundled() {
        for (name, path) in crate::desktop::ui::theme::SPACE_ICONS {
            assert!(Assets.load(path).unwrap().is_some(), "{name}");
        }
    }
}
