use super::{glyph, line, zpx};
use crate::desktop::theme::{self, color, size};
use gpui::{Div, ParentElement, SharedString, Styled, div};

/// A centred placeholder for a region with nothing in it: an icon on a raised
/// tile, a title, and a hint. Callers add actions as children.
pub(crate) fn empty(
    icon: &'static str,
    title: impl Into<SharedString>,
    hint: impl Into<SharedString>,
) -> Div {
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(zpx(6.))
        .child(
            div()
                .size(zpx(64.))
                .mb(zpx(12.))
                .rounded(zpx(size::RADIUS + 4.))
                .bg(color(theme::RAISED))
                .border(line())
                .border_color(color(theme::BORDER))
                .flex()
                .items_center()
                .justify_center()
                .child(glyph(icon, 28., color(theme::MUTED))),
        )
        .child(div().text_color(color(theme::TEXT)).child(title.into()))
        .child(
            div()
                .text_size(zpx(size::SMALL))
                .text_color(color(theme::MUTED))
                .child(hint.into()),
        )
}
