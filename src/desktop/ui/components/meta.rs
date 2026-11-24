use super::zpx;
use crate::desktop::ui::theme::{self, size};
use gpui::{Div, ParentElement, SharedString, Styled, div};

/// Muted mono text that truncates with an ellipsis.
pub(crate) fn meta(text: impl Into<SharedString>) -> Div {
    meta_wrapped(text).truncate()
}

pub(crate) fn meta_wrapped(text: impl Into<SharedString>) -> Div {
    meta_style().child(text.into())
}

pub(crate) fn meta_style() -> Div {
    div()
        .font_family(theme::MONO)
        .text_size(zpx(size::META))
        .line_height(zpx(size::META_LINE))
        .text_color(theme::token::text_muted())
}
