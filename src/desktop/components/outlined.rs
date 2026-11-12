use super::{line, zpx};
use crate::desktop::theme::{self, color, size};
use gpui::{Div, ElementId, InteractiveElement, Stateful, Styled, div};

pub(crate) fn outlined(radius: f32, fill: u32) -> Div {
    div()
        .rounded(zpx(radius))
        .bg(color(fill))
        .border(line())
        .border_color(color(theme::BORDER))
}

pub(crate) fn outlined_button(id: impl Into<ElementId>) -> Stateful<Div> {
    outlined(size::CONTROL_RADIUS, theme::RAISED)
        .id(id)
        .flex()
        .items_center()
        .cursor_pointer()
        .hover(|button| button.bg(color(theme::TEXT).opacity(0.08)))
}
