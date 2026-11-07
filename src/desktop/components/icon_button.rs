use super::{glyph, zpx};
use crate::desktop::theme::{self, color, size};
use gpui::{Div, ElementId, InteractiveElement, ParentElement, Stateful, Styled, div};

/// A square icon button; callers attach `on_click`.
pub(crate) fn icon_button(id: impl Into<ElementId>, icon: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .size(zpx(size::ROW))
        .flex_none()
        .rounded(zpx(size::CONTROL_RADIUS))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(|button| button.bg(color(theme::RAISED)))
        .child(glyph(icon, size::ICON, color(theme::MUTED)))
}
