use super::{
    motion::{Leaf, Leaves, animate, painted, stop_animating},
    zpx,
};
use crate::desktop::theme::{self, color, icon, size};
use gpui::{
    Context, EntityId, FontWeight, Hsla, IntoElement, ParentElement, Render, Styled,
    Transformation, Window, div, point, prelude::FluentBuilder as _, px, radians, svg,
};
use std::{
    f32::consts::{PI, TAU},
    time::{Duration, Instant},
};

const SIDE: f32 = 32.;
const BADGE: f32 = 16.;
const TURN: Duration = Duration::from_millis(1400);
const PULSE: Duration = Duration::from_millis(1600);
const NUDGE_EVERY: Duration = Duration::from_millis(2600);
const NUDGE: Duration = Duration::from_millis(520);
const SHAKE: Duration = Duration::from_millis(480);
const BURST: Duration = Duration::from_millis(520);
const BREATHE: Duration = Duration::from_millis(2600);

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
            Mood::Failed => Some(SHAKE.max(BURST)),
            Mood::Working | Mood::Fresh | Mood::Waiting => None,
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

struct Halo {
    grow: f32,
    opacity: f32,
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

    fn halo(&self, elapsed: Duration) -> Option<Halo> {
        let burst = |progress: f32| Halo {
            grow: 0.75 * progress,
            opacity: 0.55 * (1. - progress),
        };
        match self.mood {
            Mood::Waiting => Some(burst(phase(elapsed, PULSE))),
            Mood::Failed => once(elapsed, BURST).map(burst),
            Mood::Fresh => Some(once(elapsed, BURST).map_or_else(
                || Halo {
                    grow: 0.3,
                    opacity: 0.14 + 0.12 * (phase(elapsed, BREATHE) * TAU).sin(),
                },
                burst,
            )),
            Mood::Quiet | Mood::Working => None,
        }
    }

    fn badge(&self, elapsed: Duration) -> impl IntoElement {
        let quiet = self.mood == Mood::Quiet;
        let tint = self.mood.tint();
        let label = if self.count > 99 {
            "99+".to_owned()
        } else {
            self.count.to_string()
        };
        let spread = |halo: &Halo| zpx(-BADGE * halo.grow / 2.);
        div()
            .absolute()
            .top(zpx(-1.))
            .right(zpx(-7.))
            .when_some(self.halo(elapsed), |at, halo| {
                at.child(
                    div()
                        .absolute()
                        .top(spread(&halo))
                        .bottom(spread(&halo))
                        .left(spread(&halo))
                        .right(spread(&halo))
                        .rounded_full()
                        .bg(tint.opacity(halo.opacity)),
                )
            })
            .child(
                div()
                    .relative()
                    .h(zpx(BADGE))
                    .min_w(zpx(BADGE))
                    .px(zpx(4.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .border(zpx(2.))
                    .border_color(color(theme::CHROME))
                    .bg(if quiet { color(theme::RAISED) } else { tint })
                    .text_color(color(if quiet { theme::MUTED } else { theme::APP }))
                    .text_size(zpx(10.5))
                    .line_height(zpx(BADGE - 4.))
                    .font_weight(FontWeight::BOLD)
                    .child(label),
            )
    }
}

impl Render for AgentMark {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let elapsed = self.since.elapsed();
        self.keep_animating(elapsed, cx);
        painted();
        let tint = self.mood.tint();
        let glyph = color(if self.mood == Mood::Quiet {
            theme::MUTED
        } else {
            theme::SUBTLE
        });
        div()
            .relative()
            .size(zpx(SIDE))
            .flex()
            .items_center()
            .justify_center()
            .when(self.mood == Mood::Working, |mark| {
                let turn = phase(elapsed, TURN) * TAU;
                mark.child(
                    div().absolute().inset_0().child(
                        svg()
                            .path(icon::ORBIT)
                            .size(zpx(SIDE))
                            .text_color(tint)
                            .with_transformation(Transformation::rotate(radians(turn))),
                    ),
                )
            })
            .child(
                svg()
                    .path(icon::AGENT)
                    .size(zpx(size::ICON))
                    .flex_none()
                    .text_color(glyph)
                    .with_transformation(self.icon_motion(elapsed)),
            )
            .when(self.count > 0, |mark| mark.child(self.badge(elapsed)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_lasting_moods_keep_animating() {
        assert_eq!(Mood::Quiet.settles_after(), Some(Duration::ZERO));
        assert!(Mood::Failed.settles_after().is_some());
        for mood in [Mood::Working, Mood::Fresh, Mood::Waiting] {
            assert_eq!(mood.settles_after(), None);
        }
    }

    #[test]
    fn motions_start_and_end_at_rest() {
        assert!(wobble(0., 3.).abs() < 1e-6);
        assert!(wobble(1., 3.).abs() < 1e-6);
        assert_eq!(once(NUDGE, NUDGE), None);
        assert!((phase(PULSE + PULSE / 2, PULSE) - 0.5).abs() < 1e-3);
    }
}
