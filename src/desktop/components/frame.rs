use super::zpx;
use crate::desktop::theme::{self, color, size};
use gpui::{Div, ParentElement, Styled, div, px};

/// An always-present ring around a card, invisible until focused, so focus
/// changes color only and never moves the layout. Takes the card's sizing.
pub(crate) fn frame(focused: bool, card: Div) -> Div {
    div()
        .h_full()
        .flex()
        .flex_col()
        .rounded(zpx(size::RADIUS + size::FOCUS - size::BORDER))
        .border(px(size::FOCUS - size::BORDER))
        .border_color(if focused {
            color(theme::ACCENT)
        } else {
            gpui::transparent_black()
        })
        .child(card)
}
