use super::{glyph, line, zpx};
use crate::desktop::ui::theme::{self, size, space};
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
        .gap(zpx(space::S6))
        .child(
            div()
                .size(zpx(64.))
                .mb(zpx(space::S12))
                .rounded(zpx(theme::radius::XXL))
                .bg(theme::token::raised())
                .border(line())
                .border_color(theme::token::border())
                .flex()
                .items_center()
                .justify_center()
                .child(glyph(icon, 28., theme::token::text_muted())),
        )
        .child(div().text_color(theme::token::text()).child(title.into()))
        .child(
            div()
                .text_size(zpx(size::SMALL))
                .text_color(theme::token::text_muted())
                .child(hint.into()),
        )
}
