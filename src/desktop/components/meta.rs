use super::zpx;
use crate::desktop::theme::{self, color, size};
use gpui::{Div, ParentElement, SharedString, Styled, div};

/// Muted mono text that truncates with an ellipsis.
pub(crate) fn meta(text: impl Into<SharedString>) -> Div {
    div()
        .font_family(theme::MONO)
        .text_size(zpx(size::META))
        .line_height(zpx(size::META_LINE))
        .text_color(color(theme::MUTED))
        .truncate()
        .child(text.into())
}
