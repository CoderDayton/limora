use super::zpx;
use crate::desktop::theme;
use gpui::{Div, FontWeight, Hsla, ParentElement, Styled, div};

/// An icon centered in a square box; Nerd Font icon glyphs fill about 0.9 of
/// the font size, so font size = box size.
pub(crate) fn glyph(icon: &'static str, box_size: f32, tint: Hsla) -> Div {
    div()
        .size(zpx(box_size))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .font_family(theme::ICONS)
        .font_weight(FontWeight::NORMAL)
        .text_size(zpx(box_size))
        .line_height(zpx(box_size))
        .text_color(tint)
        .child(icon)
}
