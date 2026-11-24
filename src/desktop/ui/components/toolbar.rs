use super::{line, zpx};
use crate::desktop::ui::theme::{size, space, token};
use gpui::{Div, Styled, div};

pub(crate) fn toolbar() -> Div {
    div()
        .h(zpx(size::HEADER))
        .flex_none()
        .px(zpx(space::S12))
        .flex()
        .items_center()
        .gap(zpx(space::S8))
        .border_b(line())
        .border_color(token::border())
        .text_size(zpx(size::SMALL))
}
