use super::{outlined, zpx};
use crate::desktop::theme::{self, color, size};
use gpui::{
    Div, ElementId, InteractiveElement, ParentElement, SharedString, Stateful, Styled, div,
    prelude::FluentBuilder as _,
};

fn segment(id: impl Into<ElementId>) -> Stateful<Div> {
    div()
        .id(id)
        .h(zpx(28.))
        .flex()
        .items_center()
        .rounded(zpx(size::CONTROL_RADIUS - 2.))
        .cursor_pointer()
}

pub(crate) fn segmented() -> Div {
    outlined(size::CONTROL_RADIUS, theme::CHROME)
        .p(zpx(2.))
        .flex()
        .gap(zpx(2.))
}

pub(crate) fn pill(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    chosen: bool,
) -> Stateful<Div> {
    segment(id)
        .px(zpx(12.))
        .text_color(color(if chosen { theme::TEXT } else { theme::MUTED }))
        .when(chosen, |pill| pill.bg(color(theme::RAISED)))
        .when(!chosen, |pill| {
            pill.hover(|pill| pill.text_color(color(theme::TEXT)))
        })
        .child(label.into())
}
