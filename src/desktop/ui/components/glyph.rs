use super::zpx;
use crate::desktop::ui::theme;
use gpui::{Div, Hsla, ParentElement, Styled, div, rgb, svg};
use std::{cell::RefCell, collections::HashMap, path::Path};

/// A line icon, by its asset path (see `theme::icon`), centered in a square
/// box and drawn in `tint`.
pub(crate) fn glyph(icon: &'static str, box_size: f32, tint: Hsla) -> Div {
    div()
        .size(zpx(box_size))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .child(svg().path(icon).size(zpx(box_size)).text_color(tint))
}

/// Distinct file names remembered before the cache starts over.
const KINDS: usize = 4096;

thread_local! {
    /// By file name and look. `devicons` asks the disk whether a name it
    /// does not know is a folder, so each name is looked up once.
    static KIND: RefCell<HashMap<(String, bool), (char, u32)>> = RefCell::default();
}

/// Forget every looked-up glyph.
pub(crate) fn clear_cache() {
    KIND.with_borrow_mut(HashMap::clear);
}

/// A file's `devicons` glyph and colour, for the current look.
pub(crate) fn file_kind(path: &Path) -> (char, u32) {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let light = theme::look::light();
    KIND.with_borrow_mut(|kinds| {
        if kinds.len() >= KINDS {
            kinds.clear();
        }
        *kinds.entry((name, light)).or_insert_with_key(|(name, _)| {
            let look = if light {
                devicons::Theme::Light
            } else {
                devicons::Theme::Dark
            };
            // The crate keys whole names (`makefile`, `license`) in lower
            // case, so `Makefile` and `LICENSE-MIT` are tried that way too.
            let lower = name.to_lowercase();
            let stem = lower.split('-').next().unwrap_or_default();
            let unknown = devicons::FileIcon::default();
            let look = Some(look);
            // A bare name the crate does not know is tested with `is_dir`
            // against the process's folder; that answer is not this file's.
            let folder = devicons::icon_for_file("/", &look);
            let icon = [name.as_str(), lower.as_str(), stem]
                .into_iter()
                .map(|name| devicons::icon_for_file(name, &look))
                .find(|icon| *icon != unknown && *icon != folder)
                .unwrap_or(unknown);
            let hex = icon.color.trim_start_matches('#');
            let tint = u32::from_str_radix(hex, 16).unwrap_or(0x7e8ea8);
            (icon.icon, if light { theme::deepen(tint) } else { tint })
        })
    })
}

/// A file's icon by its name, from `devicons`: a Nerd Font glyph in the
/// file type's colour, centered in a square box. `dim` fades it, for
/// ignored files. A kind `devicons` does not know gets the plain file icon.
pub(crate) fn file_glyph(path: &Path, box_size: f32, dim: bool) -> Div {
    let (icon, tint) = file_kind(path);
    if icon == devicons::FileIcon::default().icon {
        let tint = if dim {
            theme::token::text_faint()
        } else {
            theme::token::text_muted()
        };
        return glyph(theme::icon::FILE, box_size, tint);
    }
    let tint: Hsla = rgb(tint).into();
    div()
        .size(zpx(box_size))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .font_family(theme::ICONS)
        .text_size(zpx(box_size * 0.82))
        .line_height(zpx(box_size))
        .text_color(if dim {
            theme::token::dimmed(tint)
        } else {
            tint
        })
        .child(icon.to_string())
}

#[cfg(test)]
mod tests {
    use super::file_kind;
    use std::path::Path;

    #[test]
    fn files_of_one_kind_share_a_glyph_and_kinds_differ() {
        let rust = file_kind(Path::new("/src/main.rs"));
        assert_eq!(rust, file_kind(Path::new("lib.rs")));
        assert_ne!(rust, file_kind(Path::new("notes.md")));
        assert_ne!(rust, file_kind(Path::new("Cargo.toml")));
        // Whole names match whatever their case, with or without a suffix.
        let unknown = devicons::FileIcon::default().icon;
        let license = file_kind(Path::new("LICENSE"));
        assert_ne!(license.0, unknown);
        assert_eq!(license, file_kind(Path::new("LICENSE-APACHE")));
        assert_ne!(file_kind(Path::new("Makefile")).0, unknown);
        assert_ne!(file_kind(Path::new("Dockerfile")).0, unknown);
        // An unknown name still gets a glyph and a colour.
        let (glyph, tint) = file_kind(Path::new("no-such-kind.zzzz"));
        assert!(glyph != '\0' && tint != 0);
    }
}
