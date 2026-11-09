use super::zpx;
use gpui::{Div, Hsla, ParentElement, Styled, div, svg};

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
