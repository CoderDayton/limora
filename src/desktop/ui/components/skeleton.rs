use super::zpx;
use crate::desktop::ui::theme;
use gpui::{
    Animation, AnimationExt, ElementId, IntoElement, ParentElement, Styled, div, pulsating_between,
    relative,
};
use std::time::Duration;

pub(crate) fn skeleton(id: impl Into<ElementId>, widths: &[f32], height: f32) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap(zpx(theme::space::S10))
        .children(widths.iter().map(|width| {
            div()
                .w(relative(*width))
                .h(zpx(height))
                .rounded(zpx(theme::radius::XS))
                .bg(theme::token::raised())
        }))
        .with_animation(
            id,
            Animation::new(Duration::from_millis(1400))
                .repeat()
                .with_easing(pulsating_between(0.45, 1.)),
            |bars, delta| bars.opacity(delta),
        )
}
