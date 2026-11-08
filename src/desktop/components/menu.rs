use super::{glyph, line, zpx};
use crate::desktop::theme::{self, color, size};
use gpui::{
    Div, ElementId, InteractiveElement, ParentElement, SharedString, Stateful, Styled, div,
};

/// A popup menu's panel; callers position it and add [`menu_item`]s.
pub(crate) fn menu(id: impl Into<ElementId>, width: f32) -> Stateful<Div> {
    div()
        .id(id)
        .occlude()
        .w(zpx(width))
        .p(zpx(5.))
        .flex()
        .flex_col()
        .gap(zpx(1.))
        .rounded(zpx(size::CONTROL_RADIUS + 2.))
        .bg(color(theme::RAISED))
        .border(line())
        .border_color(color(theme::BORDER))
        .shadow_lg()
}

/// One action in a [`menu`]: an icon and a label, tinted for a destructive
/// action. Callers attach `on_click`.
pub(crate) fn menu_item(
    id: impl Into<ElementId>,
    icon: &'static str,
    text: impl Into<SharedString>,
    danger: bool,
) -> Stateful<Div> {
    let tint = if danger { theme::DANGER } else { theme::SUBTLE };
    div()
        .id(id)
        .h(zpx(size::ROW))
        .px(zpx(9.))
        .flex()
        .items_center()
        .gap(zpx(10.))
        .rounded(zpx(size::CONTROL_RADIUS - 2.))
        .cursor_pointer()
        .text_size(zpx(size::SMALL))
        .text_color(color(tint))
        .hover(move |item| {
            item.bg(if danger {
                color(theme::DANGER).opacity(0.12)
            } else {
                color(theme::TEXT).opacity(0.06)
            })
        })
        .child(glyph(icon, size::ICON_SMALL, color(tint)))
        .child(text.into())
}

/// A thin rule between groups of [`menu_item`]s.
pub(crate) fn menu_separator() -> Div {
    div()
        .my(zpx(4.))
        .mx(zpx(4.))
        .h(line())
        .bg(color(theme::BORDER))
}
