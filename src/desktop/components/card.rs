use super::{line, zpx};
use crate::desktop::theme::{self, color, size};
use gpui::{Div, Styled, div};

/// The shared surface for the sidebar, the terminal, and Files. Goes inside
/// [`super::frame`]; its hairline turns accent when focused.
pub(crate) fn card(focused: bool) -> Div {
    div()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .rounded(zpx(size::RADIUS))
        .border(line())
        .border_color(color(if focused {
            theme::ACCENT
        } else {
            theme::BORDER
        }))
        .bg(color(theme::PANE))
        .overflow_hidden()
}
