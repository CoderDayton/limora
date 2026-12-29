mod create;
mod remove;

pub(crate) use create::Draft;
pub(crate) use remove::Removal;

use crate::desktop::ui::{
    components::{meta_wrapped, modal_notice as notice, switch, zpx},
    theme::{size, space},
};
use gpui::{App, ClickEvent, Div, ParentElement, SharedString, Styled, Window, div};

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
