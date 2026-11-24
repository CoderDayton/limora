use super::{line, zpx};
use crate::desktop::ui::theme;
use gpui::{Div, Styled, div};

pub(crate) fn divider(height: f32) -> Div {
    div()
        .w(line())
        .h(zpx(height))
        .flex_none()
        .bg(theme::token::border())
}
