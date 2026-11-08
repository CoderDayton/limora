use super::{line, meta, zpx};
use crate::desktop::theme::{self, color, size};
use gpui::{
    Div, ElementId, FontWeight, InteractiveElement, ParentElement, SharedString, Stateful,
    StatefulInteractiveElement, Styled, div,
};

/// A dimmed layer over the whole window that blocks what is under it, with
/// its child centred. Callers attach `on_click` to dismiss.
pub(crate) fn modal_backdrop(id: impl Into<ElementId>) -> Stateful<Div> {
    div()
        .id(id)
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .bg(color(0x000000).opacity(0.55))
        .occlude()
}

/// A dialog's panel. Clicks inside it never reach the backdrop.
pub(crate) fn modal_panel(id: impl Into<ElementId>, width: f32) -> Stateful<Div> {
    div()
        .id(id)
        .on_click(|_, _, cx| cx.stop_propagation())
        .w(zpx(width))
        .p(zpx(24.))
        .flex()
        .flex_col()
        .gap(zpx(14.))
        .rounded(zpx(size::RADIUS + 4.))
        .bg(color(theme::PANE))
        .border(line())
        .border_color(color(theme::BORDER))
        .shadow_lg()
}

/// A dialog's title.
pub(crate) fn modal_title(text: impl Into<SharedString>) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .truncate()
        .text_size(zpx(22.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(text.into())
}

/// A key name in a small outlined chip, such as "Enter".
pub(crate) fn key_hint(key: &'static str) -> Div {
    div()
        .flex_none()
        .px(zpx(7.))
        .rounded(zpx(6.))
        .border(line())
        .border_color(color(theme::BORDER))
        .child(meta(key))
}

/// A dialog button. `tint` fills it (a primary or destructive action);
/// without one it is outlined.
pub(crate) fn modal_button(
    id: impl Into<ElementId>,
    text: &'static str,
    tint: Option<u32>,
) -> Stateful<Div> {
    let button = div()
        .id(id)
        .h(zpx(size::ROW + 4.))
        .px(zpx(14.))
        .flex()
        .items_center()
        .gap(zpx(10.))
        .rounded(zpx(size::CONTROL_RADIUS))
        .border(line())
        .cursor_pointer()
        .child(text);
    match tint {
        Some(tint) => button
            .bg(color(tint))
            .border_color(color(tint))
            .text_color(color(theme::APP))
            .font_weight(FontWeight::SEMIBOLD)
            .hover(|button| button.opacity(0.9)),
        None => button
            .bg(color(theme::RAISED))
            .border_color(color(theme::BORDER))
            .hover(|button| button.bg(color(theme::TEXT).opacity(0.08))),
    }
}
