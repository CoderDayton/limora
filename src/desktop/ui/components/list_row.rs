use super::zpx;
use crate::desktop::ui::theme::{self, size, space};
use gpui::{Div, ElementId, InteractiveElement, Stateful, Styled, div};

pub(crate) fn list_row(id: impl Into<ElementId>) -> Stateful<Div> {
    div()
        .id(id)
        .mx(zpx(space::S6))
        .flex()
        .items_center()
        .rounded(zpx(size::CONTROL_RADIUS))
        .cursor_pointer()
        .hover(|row| row.bg(theme::token::raised()))
}
