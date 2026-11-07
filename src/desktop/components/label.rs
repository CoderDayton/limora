use super::zpx;
use crate::desktop::theme::{self, color, size};
use gpui::{Div, ParentElement, Styled, div};

/// Small mono caps heading, such as `SPACES`.
pub(crate) fn label(text: &'static str) -> Div {
    div()
        .font_family(theme::MONO)
        .text_size(zpx(size::LABEL))
        .line_height(zpx(size::LABEL_LINE))
        .text_color(color(theme::MUTED))
        .child(text)
}
