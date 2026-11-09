use super::zpx;
use crate::desktop::theme::{self, color};
use gpui::{Div, Hsla, ParentElement, Styled, div, relative};

/// A thin bar filled to `percent` (clamped to 0–100); callers set the width.
pub(crate) fn meter(percent: f32, fill: Hsla) -> Div {
    div()
        .h(zpx(5.))
        .flex_none()
        .rounded_full()
        .overflow_hidden()
        .bg(color(theme::TEXT).opacity(0.1))
        .child(
            div()
                .h_full()
                .w(relative(percent.clamp(0., 100.) / 100.))
                .rounded_full()
                .bg(fill),
        )
}
