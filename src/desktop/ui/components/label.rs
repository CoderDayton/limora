use super::zpx;
use crate::desktop::ui::theme::{self, size, space, token};
use gpui::{AnyElement, Div, ParentElement, SharedString, Styled, div};

/// Small mono caps heading, such as `SPACES`.
pub(crate) fn label(text: &'static str) -> Div {
    div()
        .font_family(theme::MONO)
        .text_size(zpx(size::LABEL))
        .line_height(zpx(size::LABEL_LINE))
        .text_color(token::text_muted())
        .child(text)
}

/// A quiet heading over a group of rows, with how many there are and what
/// acts on all of them.
pub(crate) fn group_header(
    label: impl Into<SharedString>,
    count: Option<usize>,
    right: Option<AnyElement>,
) -> Div {
    div()
        .px(zpx(space::S16))
        .pt(zpx(space::S10))
        .pb(zpx(space::S4))
        .flex()
        .items_center()
        .gap(zpx(space::S8))
        .text_size(zpx(size::LABEL))
        .line_height(zpx(size::META_LINE))
        .text_color(token::text_muted())
        .child(label.into())
        .children(count.map(|count| {
            div()
                .font_family(theme::MONO)
                .text_size(zpx(size::LABEL - 1.))
                .text_color(token::text_faint())
                .child(count.to_string())
        }))
        .child(div().flex_1())
        .children(right)
}
