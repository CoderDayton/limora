use super::zpx;
use crate::desktop::ui::theme;
use gpui::{
    App, AppContext, Bounds, Context, Div, InteractiveElement, IntoElement, ParentElement, Pixels,
    Point, SharedString, Stateful, StatefulInteractiveElement, Styled, Window, canvas, div,
    relative,
};
use std::{cell::Cell, rc::Rc};

const WIDTH: f32 = 180.;
const HEIGHT: f32 = 22.;
const KNOB: f32 = 14.;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Steps {
    pub min: f32,
    pub max: f32,
    pub step: f32,
}

impl Steps {
    pub(crate) fn snap(&self, value: f32) -> f32 {
        let steps = ((value - self.min) / self.step).round();
        (self.min + steps * self.step).clamp(self.min, self.max)
    }

    fn at(&self, x: Pixels, bounds: Bounds<Pixels>) -> f32 {
        let width = f32::from(bounds.size.width).max(1.);
        let ratio = (f32::from(x - bounds.left()) / width).clamp(0., 1.);
        self.snap(self.min + ratio * (self.max - self.min))
    }
}

#[derive(Clone)]
struct Dragged(SharedString);

impl gpui::Render for Dragged {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

type Change = Rc<dyn Fn(&f32, &mut Window, &mut App)>;

pub(crate) fn slider(
    id: impl Into<SharedString>,
    value: f32,
    steps: Steps,
    on_change: impl Fn(&f32, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let id = id.into();
    let ratio = ((value - steps.min) / (steps.max - steps.min)).clamp(0., 1.);
    let bounds: Rc<Cell<Bounds<Pixels>>> = Rc::default();
    let measured = bounds.clone();
    let on_change: Change = Rc::new(on_change);
    let (pressed, moved) = (on_change.clone(), on_change);
    let dragged = id.clone();
    div()
        .id(id.clone())
        .relative()
        .w(zpx(WIDTH))
        .h(zpx(HEIGHT))
        .flex()
        .items_center()
        .cursor_pointer()
        .child(
            canvas(move |area, _, _| measured.set(area), |_, _, _, _| {})
                .absolute()
                .inset_0(),
        )
        .child(
            div()
                .w_full()
                .h(zpx(4.))
                .rounded_full()
                .bg(theme::token::track())
                .child(
                    div()
                        .h_full()
                        .w(relative(ratio))
                        .rounded_full()
                        .bg(theme::token::Tone::Accent.solid()),
                ),
        )
        .child(
            div()
                .absolute()
                .top(zpx((HEIGHT - KNOB) / 2.))
                .left(relative(ratio))
                .ml(zpx(-KNOB / 2.))
                .size(zpx(KNOB))
                .rounded_full()
                .bg(theme::token::text())
                .border_2()
                .border_color(theme::token::Tone::Accent.solid()),
        )
        .on_mouse_down(
            gpui::MouseButton::Left,
            move |event: &gpui::MouseDownEvent, window, cx| {
                pressed(&steps.at(event.position.x, bounds.get()), window, cx);
            },
        )
        .on_drag(Dragged(id), |dragged, _: Point<Pixels>, _, cx| {
            cx.new(|_| dragged.clone())
        })
        .on_drag_move(move |event: &gpui::DragMoveEvent<Dragged>, window, cx| {
            if event.drag(cx).0 == dragged {
                moved(&steps.at(event.event.position.x, event.bounds), window, cx);
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    const STEPS: Steps = Steps {
        min: 1.,
        max: 2.,
        step: 0.05,
    };

    #[test]
    fn values_snap_to_the_step_and_stay_in_range() {
        assert!((STEPS.snap(1.333) - 1.35).abs() < 1e-5);
        assert_eq!(STEPS.snap(9.), 2.);
        assert_eq!(STEPS.snap(-3.), 1.);
    }

    #[test]
    fn a_point_on_the_track_picks_the_nearest_step() {
        let track = Bounds::new(
            gpui::point(gpui::px(100.), gpui::px(0.)),
            gpui::size(gpui::px(200.), gpui::px(22.)),
        );
        assert_eq!(STEPS.at(gpui::px(100.), track), 1.);
        assert_eq!(STEPS.at(gpui::px(300.), track), 2.);
        assert!((STEPS.at(gpui::px(200.), track) - 1.5).abs() < 1e-5);
        assert_eq!(STEPS.at(gpui::px(0.), track), 1.);
    }
}
