mod create;
mod remove;

pub(crate) use create::Draft;
pub(crate) use remove::Removal;

use crate::desktop::ui::{
    components::{
        glyph, line, meta, meta_wrapped, modal_confirm as confirm, modal_note as muted,
        modal_notice as notice, switch, zpx,
    },
    paths,
    theme::{icon, radius, size, space, token},
};
use gpui::{App, ClickEvent, Div, ParentElement, SharedString, Styled, Window, div};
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
