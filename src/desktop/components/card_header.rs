use super::{line, zpx};
use crate::desktop::theme::{self, color, size};
use gpui::{Div, Styled, div};

/// A card's top row; all cards share its height so they line up.
pub(crate) fn card_header() -> Div {
    div()
        .h(zpx(size::HEADER))
        .flex_none()
        .flex()
        .items_center()
        .border_b(line())
        .border_color(color(theme::BORDER))
}
