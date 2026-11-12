use super::zpx;
use crate::desktop::theme::size;
use gpui::{Div, ElementId, InteractiveElement, Stateful, Styled, div};

pub(crate) fn segment(id: impl Into<ElementId>) -> Stateful<Div> {
    div()
        .id(id)
        .h(zpx(28.))
        .flex()
        .items_center()
        .rounded(zpx(size::CONTROL_RADIUS - 2.))
        .cursor_pointer()
}
