use super::zpx;
use crate::desktop::theme::{self, color, size};
use gpui::{Div, ElementId, InteractiveElement, Stateful, Styled, div};

pub(crate) fn list_row(id: impl Into<ElementId>) -> Stateful<Div> {
    div()
        .id(id)
        .mx(zpx(6.))
        .flex()
        .items_center()
        .rounded(zpx(size::CONTROL_RADIUS))
        .cursor_pointer()
        .hover(|row| row.bg(color(theme::RAISED)))
}
