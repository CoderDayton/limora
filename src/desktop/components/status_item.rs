use super::zpx;
use crate::desktop::theme::color;
use gpui::{Div, Styled, div};

/// A status-bar entry: children in a row, tinted.
pub(crate) fn status_item(tint: u32) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(zpx(crate::desktop::theme::space::S8))
        .text_color(color(tint))
}
