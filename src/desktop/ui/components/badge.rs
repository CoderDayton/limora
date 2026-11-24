use super::{dot, line, zpx};
use crate::desktop::ui::theme::{self, radius, size, space, token};
use gpui::{Div, FontWeight, Hsla, ParentElement, SharedString, Styled, div};

fn base(text: impl Into<SharedString>) -> Div {
    div()
        .flex_none()
        .flex()
        .items_center()
        .text_size(zpx(size::LABEL - 1.))
        .child(text.into())
}

pub(crate) fn count_badge(count: usize, tint: Option<Hsla>) -> Div {
    let text = if count > 99 {
        "99+".to_owned()
    } else {
        count.to_string()
    };
    let (fill, ink) = match tint {
        Some(tint) => (token::tint(tint), tint),
        None => (token::track(), token::text_secondary()),
    };
    base(text)
        .h(zpx(18.))
        .px(zpx(space::S6))
        .rounded_full()
        .bg(fill)
        .font_family(theme::MONO)
        .text_color(ink)
}

pub(crate) fn tag(text: impl Into<SharedString>, tint: Hsla) -> Div {
    base(text)
        .px(zpx(space::S4))
        .rounded(zpx(radius::XS))
        .border(line())
        .border_color(token::edge(tint))
        .font_family(theme::MONO)
        .text_size(zpx(size::LABEL - 1.5))
        .text_color(tint)
}

pub(crate) fn new_mark() -> Div {
    tag("new", token::Tone::Accent.solid())
}

pub(crate) fn status_badge(text: impl Into<SharedString>, tint: Hsla) -> Div {
    div()
        .flex_none()
        .h(zpx(20.))
        .pl(zpx(space::S6))
        .pr(zpx(space::S10))
        .flex()
        .items_center()
        .gap(zpx(space::S6))
        .rounded_full()
        .bg(token::tint(tint))
        .border(line())
        .border_color(token::edge(tint))
        .text_size(zpx(size::LABEL - 1.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(tint)
        .child(dot(tint).size(zpx(space::S6)))
        .child(text.into())
}
