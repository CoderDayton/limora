use crate::desktop::theme::{self, color};
use gpui::{Div, Styled, div};

/// The surface for the sidebar, the terminal and Files: flat and docked to
/// the window, with no frame of its own. Dividers between them and the
/// shared header height line the tops up.
pub(crate) fn panel() -> Div {
    div()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .bg(color(theme::PANE))
        .overflow_hidden()
}
