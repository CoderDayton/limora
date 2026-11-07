use super::zpx;
use gpui::{Div, Hsla, Styled, div};

/// A small round status light.
pub(crate) fn dot(tint: Hsla) -> Div {
    div().size(zpx(7.)).flex_none().rounded_full().bg(tint)
}
