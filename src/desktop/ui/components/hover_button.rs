use super::{glyph, zpx};
use crate::desktop::ui::theme::{self, size};
use gpui::{
    Div, ElementId, InteractiveElement, ParentElement, SharedString, Stateful, Styled, div,
};

/// A bare icon that brightens under the pointer. Unless `shown`, it stays
/// hidden until the pointer is over `group`; it keeps its space while hidden,
/// so revealing it moves nothing. Callers attach `on_click`.
///
/// GPUI shapes text before it knows what is hovered, so a hover text colour
/// never shows. The bright icon is a second copy faded in instead.
pub(crate) fn hover_button(
    id: impl Into<ElementId>,
    group: impl Into<SharedString>,
    icon: &'static str,
    shown: bool,
) -> Stateful<Div> {
    let id = id.into();
    let own = SharedString::from(format!("{id}"));
    let button = div()
        .id(id)
        .group(own.clone())
        .relative()
        .size(zpx(size::ICON_SMALL + 4.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .child(glyph(icon, size::ICON_SMALL, theme::token::text_faint()))
        .child(
            glyph(icon, size::ICON_SMALL, theme::token::text())
                .absolute()
                .opacity(0.)
                .group_hover(own, |bright| bright.opacity(1.)),
        );
    if shown {
        button
    } else {
        button
            .opacity(0.)
            .group_hover(group, |button| button.opacity(1.))
    }
}
