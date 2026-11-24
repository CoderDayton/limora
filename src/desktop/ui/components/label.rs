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

pub(crate) fn group_header(label: impl Into<SharedString>, right: Option<AnyElement>) -> Div {
    let label: SharedString = label.into();
    div()
        .mx(zpx(space::S6))
        .px(zpx(space::S10))
        .pt(zpx(space::S10))
        .pb(zpx(space::S4))
        .flex()
        .items_center()
        .justify_between()
        .font_family(theme::MONO)
        .text_size(zpx(size::LABEL - 1.))
        .text_color(token::text_faint())
        .child(label.to_uppercase())
        .children(right)
}
