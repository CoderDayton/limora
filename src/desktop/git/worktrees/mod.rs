mod create;
mod remove;

pub(crate) use create::Draft;
pub(crate) use remove::Removal;

use crate::desktop::ui::{
    components::{glyph, line, meta, meta_wrapped, modal_button, switch, zpx},
    paths,
    theme::{
        icon, radius, size, space,
        token::{self, Tone},
    },
};
use gpui::{
    App, ClickEvent, Div, ParentElement, SharedString, Stateful, StatefulInteractiveElement,
    Styled, Window, div, prelude::FluentBuilder,
};
use std::path::Path;

fn path_row(path: &Path) -> Div {
    div()
        .px(zpx(space::S12))
        .py(zpx(space::S10))
        .flex()
        .items_center()
        .gap(zpx(space::S10))
        .rounded(zpx(radius::MD))
        .bg(token::raised())
        .border(line())
        .border_color(token::border())
        .child(glyph(icon::FOLDER, size::ICON_SMALL, token::text_muted()))
        .child(meta(paths::tilde(path)).min_w_0().truncate())
}

fn notice(glyph_icon: &'static str, text: impl Into<SharedString>) -> Div {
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

fn muted(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(zpx(size::SMALL))
        .text_color(token::text_muted())
        .child(text.into())
}

fn switch_row(
    id: &'static str,
    text: impl Into<SharedString>,
    detail: Option<&'static str>,
    on: bool,
    flip: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    div()
        .flex()
        .items_center()
        .gap(zpx(space::S12))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(div().text_size(zpx(size::SMALL)).child(text.into()))
                .children(detail.map(meta_wrapped)),
        )
        .child(switch(id, on, flip))
}

fn confirm(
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
