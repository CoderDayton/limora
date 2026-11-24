use super::zpx;
use gpui::{Div, Hsla, Styled, div};

/// A status-bar entry: children in a row, tinted.
pub(crate) fn status_item(tint: Hsla) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(zpx(crate::desktop::ui::theme::space::S8))
        .text_color(tint)
}
