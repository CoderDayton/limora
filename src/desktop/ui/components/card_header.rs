use super::{line, zpx};
use crate::desktop::ui::theme::{self, size};
use gpui::{Div, Styled, div};

/// A panel's top row; all panels share its height and the panel shade.
pub(crate) fn card_header() -> Div {
    div()
        .h(zpx(size::HEADER))
        .flex_none()
        .flex()
        .items_center()
        .bg(theme::token::pane())
        .border_b(line())
        .border_color(theme::token::border())
}
