use crate::desktop::ui::theme::{self, size};
use gpui::{Pixels, Rems, px, rems};

/// A size in design pixels at 100% zoom. Chrome sizes are rems, so the window's
/// rem size (`theme::zoom::rem`) scales them all; the terminal uses real pixels.
pub(crate) fn zpx(design: f32) -> Rems {
    rems(design / theme::zoom::BASE)
}

/// Hairline borders stay one logical pixel at any zoom; scaled ones blur.
pub(crate) fn line() -> Pixels {
    px(size::BORDER)
}
