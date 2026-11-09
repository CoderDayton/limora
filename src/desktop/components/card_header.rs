use super::{line, zpx};
use crate::desktop::theme::{self, color, size};
use gpui::{Div, Styled, div};

/// A panel's top row; all panels share its height and the panel shade.
pub(crate) fn card_header() -> Div {
    div()
        .h(zpx(size::HEADER))
        .flex_none()
        .flex()
        .items_center()
        .bg(color(theme::PANE))
        .border_b(line())
        .border_color(color(theme::BORDER))
}
