//! Small motions shared by the chrome: springs that settle quickly with a
//! touch of overshoot, colour blends, and a chevron that turns as it opens.
use super::zpx;
use crate::desktop::theme::{self, color, icon, size};
use gpui::{
    Animation, AnimationExt, Hsla, IntoElement, ParentElement, SpringAnimation, SpringConfig,
    Styled, Transformation, div, radians, svg,
};
use std::{
    f32::consts::{FRAC_PI_2, TAU},
    time::Duration,
};

/// Quick and slightly bouncy: hover, press and toggles.
pub(crate) const SNAPPY: SpringConfig = SpringConfig::new(520., 32., 1.);
/// Softer, for turns and swings that should visibly settle.
pub(crate) const SWING: SpringConfig = SpringConfig::new(260., 17., 1.);

/// `from` blended towards `to` by `amount`, which is clamped to 0..=1.
pub(crate) fn mix(from: Hsla, to: Hsla, amount: f32) -> Hsla {
    let t = amount.clamp(0., 1.);
    let lerp = |a: f32, b: f32| a + (b - a) * t;
    Hsla {
        h: lerp(from.h, to.h),
        s: lerp(from.s, to.s),
        l: lerp(from.l, to.l),
        a: lerp(from.a, to.a),
    }
}

/// A chevron pointing right that turns to point down while `open`.
pub(crate) fn chevron(id: impl Into<gpui::ElementId>, open: bool, tint: Hsla) -> impl IntoElement {
    div().size(zpx(size::ICON_SMALL)).flex_none().child(
        svg()
            .path(icon::CHEVRON_RIGHT)
            .size(zpx(size::ICON_SMALL))
            .text_color(tint)
            .with_spring(
                id,
                SpringAnimation::new(SNAPPY).to(open),
                |chevron, phase| {
                    chevron
                        .with_transformation(Transformation::rotate(radians(phase.0 * FRAC_PI_2)))
                },
            ),
    )
}

/// The side of the spinner that marks a working agent, wherever it shows.
pub(crate) const WORKING: f32 = 16.;

/// An arc that turns while something is going on.
pub(crate) fn spinner(id: impl Into<gpui::ElementId>, side: f32, tint: Hsla) -> impl IntoElement {
    svg()
        .path(icon::SPINNER)
        .size(zpx(side))
        .flex_none()
        .text_color(tint)
        .with_animation(
            id,
            Animation::new(Duration::from_millis(900)).repeat(),
            |arc, turn| arc.with_transformation(Transformation::rotate(radians(turn * TAU))),
        )
}

/// The faint fill a button or chip takes on while lit.
pub(crate) fn lit() -> Hsla {
    color(theme::RAISED)
}
