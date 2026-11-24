use super::{line, outlined, zpx};
use crate::desktop::ui::theme::{radius, size, space, token};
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
        .rounded(zpx(radius::SM))
        .cursor_pointer()
}

pub(crate) fn segmented() -> Div {
    outlined(radius::MD, token::chrome())
        .p(zpx(space::S2))
        .flex()
        .gap(zpx(space::S2))
}

pub(crate) fn toggle_pill(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    on: bool,
) -> Stateful<Div> {
    chip(id, on).child(label.into())
}

pub(crate) fn chip(id: impl Into<ElementId>, on: bool) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .h(zpx(size::ROW - 4.))
        .px(zpx(space::S10))
        .flex()
        .items_center()
        .rounded(zpx(radius::MD))
        .border(line())
        .border_color(if on { token::focus() } else { token::border() })
        .when(on, |pill| pill.bg(token::selected()))
        .text_color(if on {
            token::text()
        } else {
            token::text_secondary()
        })
        .cursor_pointer()
        .hover(|pill| pill.bg(token::raised()))
}

pub(crate) fn pill(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    chosen: bool,
) -> Stateful<Div> {
    segment(id)
        .px(zpx(space::S12))
        .text_color(if chosen {
            token::text()
        } else {
            token::text_muted()
        })
        .when(chosen, |pill| pill.bg(token::raised()))
        .when(!chosen, |pill| {
            pill.hover(|pill| pill.text_color(token::text()))
        })
        .child(label.into())
}
