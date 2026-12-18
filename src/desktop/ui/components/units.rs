use crate::desktop::ui::theme::{self, radius::Radius, size};
use gpui::{Pixels, Rems, px, rems};

/// What `zpx` accepts: a plain length, or a corner radius.
pub(crate) trait Design {
    fn design(self) -> f32;
}

impl Design for f32 {
    fn design(self) -> f32 {
        self
    }
}

impl Design for Radius {
    fn design(self) -> f32 {
        self.0 * theme::look::corners()
    }
}

/// A size in design pixels at 100% zoom. Chrome sizes are rems, so the window's
/// rem size (`theme::zoom::rem`) scales them all; the terminal uses real pixels.
pub(crate) fn zpx(size: impl Design) -> Rems {
    rems(size.design() / theme::zoom::BASE)
}

/// A corner radius for a session pane, which has its own setting.
pub(crate) fn pane_zpx(radius: Radius) -> Rems {
    rems(radius.0 * theme::look::pane_corners() / theme::zoom::BASE)
}

/// Hairline borders stay one logical pixel at any zoom; scaled ones blur.
pub(crate) fn line() -> Pixels {
    px(size::BORDER)
}
