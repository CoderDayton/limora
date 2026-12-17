use super::{line, zpx};
use crate::desktop::ui::theme::{
    radius::{self, Radius},
    token,
};
use gpui::{Div, ElementId, Hsla, InteractiveElement, Stateful, Styled, div};

pub(crate) fn outlined(corner: Radius, fill: Hsla) -> Div {
    div()
        .rounded(zpx(corner))
        .bg(fill)
        .border(line())
        .border_color(token::border())
}

pub(crate) fn outlined_button(id: impl Into<ElementId>) -> Stateful<Div> {
    outlined(radius::MD, token::raised())
        .id(id)
        .flex()
        .items_center()
        .cursor_pointer()
        .hover(|button| button.bg(token::hover_raised()))
}
