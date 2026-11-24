use super::{SNAPPY, line, mix, zpx};
use crate::desktop::ui::theme::token::{self, Tone};
use gpui::{
    AnimationExt, App, ClickEvent, ElementId, InteractiveElement, IntoElement, ParentElement,
    SharedString, SpringAnimation, StatefulInteractiveElement, Styled, Window, div,
};

pub(crate) fn switch(
    id: impl Into<SharedString>,
    on: bool,
    flip: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let id = id.into();
    let (off_fill, on_fill) = (token::raised(), Tone::Accent.solid());
    let (off_knob, on_knob) = (token::text_muted(), token::app());
    div()
        .id(ElementId::Name(id.clone()))
        .w(zpx(40.))
        .h(zpx(22.))
        .flex_none()
        .relative()
        .rounded_full()
        .cursor_pointer()
        .border(line())
        .border_color(token::border())
        .on_click(flip)
        .with_spring(
            ElementId::Name(format!("{id}-fill").into()),
            SpringAnimation::new(SNAPPY).to(on),
            move |track, phase| {
                let t = phase.0.clamp(0., 1.);
                track.bg(mix(off_fill, on_fill, t)).child(
                    div()
                        .absolute()
                        .top(zpx(2.))
                        .left(zpx(2. + 18. * phase.0))
                        .size(zpx(16.))
                        .rounded_full()
                        .bg(mix(off_knob, on_knob, t)),
                )
            },
        )
}
