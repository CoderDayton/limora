use super::{glyph, line, meta, zpx};
use crate::desktop::ui::theme::{
    radius, size, space,
    token::{self, Tone},
};
use gpui::{
    App, ClickEvent, Div, ElementId, FontWeight, InteractiveElement, ParentElement, SharedString,
    Stateful, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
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
        .bg(token::scrim())
        .occlude()
}

/// A dialog's panel. Clicks inside it never reach the backdrop.
pub(crate) fn modal_panel(id: impl Into<ElementId>, width: f32) -> Stateful<Div> {
    div()
        .id(id)
        .on_click(|_, _, cx| cx.stop_propagation())
        .w(zpx(width))
        .p(zpx(space::S24))
        .flex()
        .flex_col()
        .gap(zpx(space::S14))
        .rounded(zpx(radius::XXL))
        .bg(token::pane())
        .border(line())
        .border_color(token::border())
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
        .px(zpx(space::S8))
        .rounded(zpx(radius::SM))
        .border(line())
        .border_color(token::border())
        .child(meta(key))
}

pub(crate) fn modal_button(
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
    tone: Option<Tone>,
) -> Stateful<Div> {
    let text = text.into();
    let button = div()
        .id(id)
        .h(zpx(size::ROW + 4.))
        .px(zpx(space::S14))
        .flex()
        .items_center()
        .gap(zpx(space::S10))
        .rounded(zpx(size::CONTROL_RADIUS))
        .border(line())
        .cursor_pointer()
        .child(text);
    match tone {
        Some(tone) => button
            .bg(tone.solid())
            .border_color(tone.solid())
            .text_color(token::app())
            .font_weight(FontWeight::SEMIBOLD)
            .hover(|button| button.opacity(0.9)),
        None => button
            .bg(token::raised())
            .border_color(token::border())
            .hover(|button| button.bg(token::hover_raised())),
    }
}

pub(crate) fn modal_confirm(
    id: &'static str,
    text: &'static str,
    tone: Tone,
    ready: bool,
    press: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    modal_button(id, text, Some(tone)).map(|button| {
        if ready {
            button.on_click(press)
        } else {
            button.opacity(0.45).cursor_default()
        }
    })
}

pub(crate) fn modal_notice(glyph_icon: &'static str, text: impl Into<SharedString>) -> Div {
    div()
        .px(zpx(space::S12))
        .py(zpx(space::S8))
        .flex()
        .items_center()
        .gap(zpx(space::S10))
        .rounded(zpx(radius::MD))
        .bg(Tone::Danger.tint())
        .text_size(zpx(size::SMALL))
        .text_color(Tone::Danger.solid())
        .child(glyph(glyph_icon, size::ICON_SMALL, Tone::Danger.solid()))
        .child(div().flex_1().min_w_0().child(text.into()))
}

pub(crate) fn modal_note(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(zpx(size::SMALL))
        .text_color(token::text_muted())
        .child(text.into())
}
