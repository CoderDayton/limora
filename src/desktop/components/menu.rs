use super::{glyph, icon_button, line, zpx};
use crate::desktop::theme::{
    icon, radius, size, space,
    token::{self, Tone},
};
use gpui::{
    App, ClickEvent, Div, ElementId, InteractiveElement, IntoElement, MouseButton, ParentElement,
    SharedString, Stateful, Styled, Window, deferred, div, prelude::FluentBuilder as _,
};
use std::rc::Rc;

/// A popup menu's panel; callers position it and add [`menu_item`]s.
pub(crate) fn menu(id: impl Into<ElementId>, width: f32) -> Stateful<Div> {
    div()
        .id(id)
        .occlude()
        .w(zpx(width))
        .p(zpx(space::S4))
        .flex()
        .flex_col()
        .gap(zpx(space::S2))
        .rounded(zpx(radius::LG))
        .bg(token::raised())
        .border(line())
        .border_color(token::border())
        .shadow_lg()
}

pub(crate) fn more_menu(
    id: impl Into<ElementId>,
    open: bool,
    toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    popup: impl IntoElement,
) -> Div {
    div()
        .relative()
        .child(
            icon_button(id, icon::MORE)
                .when(!open, |button| button.tooltip("More"))
                .toggled(open)
                .on_click(toggle),
        )
        .when(open, |more| {
            more.child(
                deferred(div().absolute().top(zpx(34.)).right_0().child(popup)).with_priority(2),
            )
        })
}

/// A transparent layer under an open menu that closes it on a press outside.
/// A left press is swallowed, so it only closes, which also lets a button that
/// opened the menu close it again. A right press passes through, so
/// right-clicking another target opens its own menu there.
pub(crate) fn dismiss_layer(
    id: impl Into<ElementId>,
    close: impl Fn(&mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let close = Rc::new(close);
    let on_left = close.clone();
    div()
        .id(id)
        .absolute()
        .inset_0()
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            cx.stop_propagation();
            on_left(window, cx);
        })
        .on_mouse_down(MouseButton::Right, move |_, window, cx| close(window, cx))
}

/// One action in a [`menu`]: an icon and a label, tinted for a destructive
/// action. Callers attach `on_click`.
pub(crate) fn menu_item(
    id: impl Into<ElementId>,
    icon: &'static str,
    text: impl Into<SharedString>,
    danger: bool,
) -> Stateful<Div> {
    let tint = if danger {
        Tone::Danger.solid()
    } else {
        token::text_secondary()
    };
    div()
        .id(id)
        .h(zpx(size::ROW))
        .px(zpx(space::S10))
        .flex()
        .items_center()
        .gap(zpx(space::S10))
        .rounded(zpx(radius::SM))
        .cursor_pointer()
        .text_size(zpx(size::SMALL))
        .text_color(tint)
        .hover(move |item| {
            item.bg(if danger {
                Tone::Danger.tint()
            } else {
                token::hover()
            })
        })
        .child(glyph(icon, size::ICON_SMALL, tint))
        .child(text.into())
}

/// A thin rule between groups of [`menu_item`]s.
pub(crate) fn menu_separator() -> Div {
    div()
        .my(zpx(space::S4))
        .mx(zpx(space::S4))
        .h(line())
        .bg(token::border())
}
