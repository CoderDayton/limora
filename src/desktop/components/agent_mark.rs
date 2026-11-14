use super::{
    motion::{Leaf, Leaves, animate, painted, stop_animating},
    zpx,
};
use crate::desktop::theme::{self, color, icon, size};
use gpui::{
    Context, Div, EntityId, FontWeight, Hsla, IntoElement, ParentElement, Render, Styled,
    Transformation, Window, div, point, px, radians, relative, svg,
};
use std::{
    f32::consts::{PI, TAU},
    time::{Duration, Instant},
};

const SWEEP: Duration = Duration::from_millis(1500);
const SHINE: Duration = Duration::from_millis(700);
const BREATHE: Duration = Duration::from_millis(2200);
const NUDGE_EVERY: Duration = Duration::from_millis(2600);
const NUDGE: Duration = Duration::from_millis(520);
const SHAKE: Duration = Duration::from_millis(480);
const FLASH: Duration = Duration::from_millis(600);
const BAND: f32 = 0.35;
const HEIGHT: f32 = 26.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mood {
    Quiet,
    Working,
    Fresh,
    Failed,
    Waiting,
}

impl Mood {
    fn tint(self) -> Hsla {
        color(match self {
            Mood::Quiet => theme::MUTED,
            Mood::Working => theme::OK,
            Mood::Fresh => theme::ACCENT,
            Mood::Failed => theme::DANGER,
            Mood::Waiting => theme::WARN,
        })
    }

    fn settles_after(self) -> Option<Duration> {
        match self {
            Mood::Quiet => Some(Duration::ZERO),
            Mood::Fresh => Some(SHINE),
            Mood::Failed => Some(SHAKE.max(FLASH)),
            Mood::Working | Mood::Waiting => None,
        }
    }

    fn label(self, count: usize) -> String {
        match (self, count) {
            (Mood::Waiting, 1) => "Needs you".into(),
            (Mood::Waiting, n) => format!("{n} need you"),
            (Mood::Failed, 1) => "Failed".into(),
            (Mood::Failed, n) => format!("{n} failed"),
            (Mood::Fresh, n) => format!("{n} new"),
            (Mood::Working, n) => format!("{n} working"),
            (Mood::Quiet, 0) => "No agents".into(),
            (Mood::Quiet, n) => format!("{n} idle"),
        }
    }
}

pub(crate) struct AgentMark {
    id: EntityId,
    mood: Mood,
    count: usize,
    since: Instant,
    animating: bool,
}

pub(crate) type AgentMarks = Leaves<AgentMark>;

impl Leaf for AgentMark {
    type Props = (Mood, usize);

    fn new((mood, count): Self::Props, cx: &mut Context<Self>) -> Self {
        Self {
            id: cx.entity_id(),
            mood,
            count,
            since: Instant::now(),
            animating: false,
        }
    }

    fn set(&mut self, (mood, count): Self::Props) {
        if mood != self.mood {
            self.since = Instant::now();
        }
        self.mood = mood;
        self.count = count;
    }
}

impl Drop for AgentMark {
    fn drop(&mut self) {
        stop_animating(self.id);
    }
}

fn phase(elapsed: Duration, period: Duration) -> f32 {
    (elapsed.as_secs_f32() % period.as_secs_f32()) / period.as_secs_f32()
}

fn once(elapsed: Duration, length: Duration) -> Option<f32> {
    (elapsed < length).then(|| elapsed.as_secs_f32() / length.as_secs_f32())
}

fn wobble(progress: f32, swings: f32) -> f32 {
    (progress * swings * PI).sin() * (1. - progress)
}

fn crossing(progress: f32) -> f32 {
    (progress * PI).sin()
}

fn band(progress: f32, tint: Hsla, opacity: f32) -> Div {
    div()
        .absolute()
        .top_0()
        .bottom_0()
        .w(relative(BAND))
        .left(relative(-BAND + (1. + BAND) * progress))
        .bg(tint.opacity(opacity * crossing(progress)))
}

impl AgentMark {
    fn keep_animating(&mut self, elapsed: Duration, cx: &mut Context<Self>) {
        let animating = self.mood.settles_after().is_none_or(|end| elapsed < end);
        if animating != self.animating {
            if animating {
                animate(self.id, cx);
            } else {
                stop_animating(self.id);
            }
            self.animating = animating;
        }
    }

    fn icon_motion(&self, elapsed: Duration) -> Transformation {
        match self.mood {
            Mood::Waiting => {
                let into = elapsed.as_secs_f32() % NUDGE_EVERY.as_secs_f32();
                let tilt = once(Duration::from_secs_f32(into), NUDGE)
                    .map_or(0., |progress| 0.22 * wobble(progress, 3.));
                Transformation::rotate(radians(tilt))
            }
            Mood::Failed => {
                let shift = once(elapsed, SHAKE).map_or(0., |progress| 3. * wobble(progress, 4.));
                Transformation::translate(point(px(shift), px(0.)))
            }
            _ => Transformation::rotate(radians(0.)),
        }
    }

    fn fill(&self, elapsed: Duration) -> f32 {
        match self.mood {
            Mood::Waiting => 0.06 + 0.1 * (0.5 - 0.5 * (phase(elapsed, BREATHE) * TAU).cos()),
            Mood::Failed => once(elapsed, FLASH).map_or(0., |progress| 0.3 * (1. - progress)),
            _ => 0.,
        }
    }

    fn motion(&self, elapsed: Duration) -> Option<Div> {
        let tint = self.mood.tint();
        match self.mood {
            Mood::Working => Some(
                div()
                    .absolute()
                    .left(zpx(6.))
                    .right(zpx(6.))
                    .bottom_0()
                    .h(zpx(2.))
                    .overflow_hidden()
                    .child(band(phase(elapsed, SWEEP), tint, 0.9)),
            ),
            Mood::Fresh => once(elapsed, SHINE).map(|progress| {
                div()
                    .absolute()
                    .inset_0()
                    .overflow_hidden()
                    .child(band(progress, tint, 0.35))
            }),
            _ => None,
        }
    }
}

impl Render for AgentMark {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let elapsed = self.since.elapsed();
        self.keep_animating(elapsed, cx);
        painted();
        let tint = self.mood.tint();
        div()
            .relative()
            .h(zpx(HEIGHT))
            .flex()
            .items_center()
            .gap(zpx(6.))
            .px(zpx(6.))
            .overflow_hidden()
            .rounded(zpx(size::CONTROL_RADIUS))
            .bg(tint.opacity(self.fill(elapsed)))
            .children(self.motion(elapsed))
            .child(
                svg()
                    .path(icon::AGENT)
                    .size(zpx(size::ICON))
                    .flex_none()
                    .text_color(tint)
                    .with_transformation(self.icon_motion(elapsed)),
            )
            .child(
                div()
                    .whitespace_nowrap()
                    .font_family(theme::SANS)
                    .text_size(zpx(size::SMALL))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(tint)
                    .child(self.mood.label(self.count)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_lasting_moods_keep_animating() {
        assert_eq!(Mood::Quiet.settles_after(), Some(Duration::ZERO));
        assert!(Mood::Fresh.settles_after().is_some());
        assert!(Mood::Failed.settles_after().is_some());
        for mood in [Mood::Working, Mood::Waiting] {
            assert_eq!(mood.settles_after(), None);
        }
    }

    #[test]
    fn motions_start_and_end_at_rest() {
        assert!(wobble(0., 3.).abs() < 1e-6);
        assert!(wobble(1., 3.).abs() < 1e-6);
        assert!(crossing(0.).abs() < 1e-6 && crossing(1.).abs() < 1e-6);
        assert_eq!(once(NUDGE, NUDGE), None);
        assert!((phase(BREATHE + BREATHE / 2, BREATHE) - 0.5).abs() < 1e-3);
    }

    #[test]
    fn labels_stay_short() {
        assert_eq!(Mood::Waiting.label(1), "Needs you");
        assert_eq!(Mood::Waiting.label(2), "2 need you");
        assert_eq!(Mood::Failed.label(1), "Failed");
        assert_eq!(Mood::Fresh.label(3), "3 new");
        assert_eq!(Mood::Working.label(2), "2 working");
        assert_eq!(Mood::Quiet.label(0), "No agents");
        assert_eq!(Mood::Quiet.label(4), "4 idle");
    }
}
