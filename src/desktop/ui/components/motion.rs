//! Small motions shared by the chrome: springs that settle quickly with a
//! touch of overshoot, colour blends, and a chevron that turns as it opens.
use super::zpx;
use crate::desktop::ui::theme::{self, icon, radius, size};
use gpui::{
    AnimationExt, App, AppContext, Context, Entity, EntityId, Hsla, IntoElement, ParentElement,
    Render, SpringAnimation, SpringConfig, Styled, Transformation, Window, div, radians, svg,
};
use std::{
    cell::RefCell,
    collections::HashMap,
    f32::consts::{FRAC_PI_2, TAU},
    sync::{
        LazyLock,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    time::{Duration, Instant},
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

const SPIN_TURN: Duration = Duration::from_millis(900);
const SPIN_STEPS: u32 = 27;
const SPIN_IDLE_PROBE: u32 = 15;

thread_local! {
    static ANIMATED: RefCell<Vec<EntityId>> = const { RefCell::new(Vec::new()) };
}
static STEP: AtomicU32 = AtomicU32::new(0);
static TICKING: AtomicBool = AtomicBool::new(false);
static PAINTED: AtomicBool = AtomicBool::new(false);

fn tick(cx: &mut App) {
    if TICKING.swap(true, Ordering::Relaxed) {
        return;
    }
    cx.spawn(async move |cx| {
        let mut unseen = 0;
        loop {
            cx.background_executor().timer(SPIN_TURN / SPIN_STEPS).await;
            let animated = ANIMATED.with_borrow(|animated| animated.clone());
            if animated.is_empty() {
                break;
            }
            if !theme::look::motion() {
                continue;
            }
            if PAINTED.swap(false, Ordering::Relaxed) {
                unseen = 0;
            } else {
                unseen += 1;
                if unseen % SPIN_IDLE_PROBE != 0 {
                    continue;
                }
            }
            STEP.store(
                (STEP.load(Ordering::Relaxed) + 1) % SPIN_STEPS,
                Ordering::Relaxed,
            );
            cx.update(|cx| {
                for view in animated {
                    cx.notify(view);
                }
            });
        }
        TICKING.store(false, Ordering::Relaxed);
    })
    .detach();
}

pub(crate) fn animate(view: EntityId, cx: &mut App) {
    ANIMATED.with_borrow_mut(|animated| {
        if !animated.contains(&view) {
            animated.push(view);
        }
    });
    tick(cx);
}

pub(crate) fn stop_animating(view: EntityId) {
    let _ = ANIMATED.try_with(|animated| animated.borrow_mut().retain(|id| *id != view));
}

pub(crate) fn painted() {
    PAINTED.store(true, Ordering::Relaxed);
}

pub(crate) struct Spinner {
    id: EntityId,
    side: f32,
    tint: Hsla,
}

impl Spinner {
    pub(crate) fn new(side: f32, tint: Hsla, cx: &mut Context<Self>) -> Self {
        let id = cx.entity_id();
        animate(id, cx);
        Self { id, side, tint }
    }
}

impl Leaf for Spinner {
    type Props = (f32, Hsla);

    fn new((side, tint): Self::Props, cx: &mut Context<Self>) -> Self {
        Spinner::new(side, tint, cx)
    }

    fn set(&mut self, (side, tint): Self::Props) {
        self.side = side;
        self.tint = tint;
    }
}

/// A pane outline fading in and out; every pulse shares one clock so panes
/// breathe together.
pub(crate) struct Pulse {
    id: EntityId,
    tint: Hsla,
    period: u32,
}

pub(super) static EPOCH: LazyLock<Instant> = LazyLock::new(Instant::now);
const PULSE_FLOOR: f32 = 0.22;

fn breath(elapsed_ms: u128, period_ms: u32) -> f32 {
    let period = u128::from(period_ms.max(1));
    let turn = (elapsed_ms % period) as f32 / period as f32;
    PULSE_FLOOR + (1. - PULSE_FLOOR) * (0.5 - 0.5 * (turn * TAU).cos())
}

impl Leaf for Pulse {
    type Props = (Hsla, u32);

    fn new((tint, period): Self::Props, cx: &mut Context<Self>) -> Self {
        let id = cx.entity_id();
        animate(id, cx);
        Self { id, tint, period }
    }

    fn set(&mut self, (tint, period): Self::Props) {
        self.tint = tint;
        self.period = period;
    }
}

impl Drop for Pulse {
    fn drop(&mut self) {
        stop_animating(self.id);
    }
}

impl Render for Pulse {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        painted();
        let alpha = if theme::look::motion() {
            breath(EPOCH.elapsed().as_millis(), self.period)
        } else {
            1.
        };
        div()
            .absolute()
            .inset_0()
            .rounded(zpx(radius::XL))
            .border(zpx(1.5))
            .border_color(self.tint.opacity(alpha))
    }
}

pub(crate) type Pulses = Leaves<Pulse>;

pub(crate) struct Glow {
    on: bool,
    tint: Hsla,
    radius: radius::Radius,
}

impl Leaf for Glow {
    type Props = (Hsla, radius::Radius);

    fn new((tint, radius): Self::Props, _: &mut Context<Self>) -> Self {
        Self {
            on: false,
            tint,
            radius,
        }
    }

    fn set(&mut self, (tint, radius): Self::Props) {
        self.tint = tint;
        self.radius = radius;
    }
}

impl Glow {
    pub(crate) fn hover(glow: &Entity<Glow>) -> impl Fn(&bool, &mut Window, &mut App) + 'static {
        let glow = glow.downgrade();
        move |over, _, cx| {
            let _ = glow.update(cx, |glow, cx| {
                if glow.on != *over {
                    glow.on = *over;
                    cx.notify();
                }
            });
        }
    }
}

impl Render for Glow {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let _bench = crate::desktop::bench::render(crate::desktop::bench::View::Glow);
        let tint = self.tint;
        div()
            .absolute()
            .inset_0()
            .rounded(zpx(self.radius))
            .with_spring(
                "glow",
                SpringAnimation::new(SNAPPY).to(self.on),
                move |fill, phase| fill.bg(tint.opacity(phase.0.clamp(0., 1.))),
            )
    }
}

impl Drop for Spinner {
    fn drop(&mut self) {
        stop_animating(self.id);
    }
}

impl Render for Spinner {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let _bench = crate::desktop::bench::render(crate::desktop::bench::View::Spinner);
        painted();
        let step = if theme::look::motion() {
            STEP.load(Ordering::Relaxed)
        } else {
            0
        };
        let turn = step as f32 / SPIN_STEPS as f32;
        svg()
            .path(icon::SPINNER)
            .size(zpx(self.side))
            .flex_none()
            .text_color(self.tint)
            .with_transformation(Transformation::rotate(radians(turn * TAU)))
    }
}

pub(crate) trait Leaf: Render + Sized {
    type Props: Clone + PartialEq + 'static;
    fn new(props: Self::Props, cx: &mut Context<Self>) -> Self;
    fn set(&mut self, props: Self::Props);
}

type Drawn<V> = HashMap<u64, (Entity<V>, <V as Leaf>::Props)>;

pub(crate) struct Leaves<V: Leaf> {
    drawn: RefCell<Drawn<V>>,
    last: RefCell<Drawn<V>>,
}

impl<V: Leaf> Default for Leaves<V> {
    fn default() -> Self {
        Self {
            drawn: RefCell::default(),
            last: RefCell::default(),
        }
    }
}

impl<V: Leaf> Leaves<V> {
    pub(crate) fn begin(&self) {
        let drawn = self.drawn.take();
        *self.last.borrow_mut() = drawn;
    }

    pub(crate) fn end(&self) {
        self.last.borrow_mut().clear();
    }

    pub(crate) fn get(&self, id: u64, props: V::Props, cx: &mut App) -> Entity<V> {
        let found = self.last.borrow_mut().remove(&id);
        let found = found.or_else(|| self.drawn.borrow().get(&id).cloned());
        let leaf = match found {
            Some((leaf, was)) => {
                if was != props {
                    let props = props.clone();
                    leaf.update(cx, |leaf, cx| {
                        leaf.set(props);
                        cx.notify();
                    });
                }
                leaf
            }
            None => {
                let props = props.clone();
                cx.new(|cx| V::new(props, cx))
            }
        };
        self.drawn.borrow_mut().insert(id, (leaf.clone(), props));
        leaf
    }
}

pub(crate) type Spinners = Leaves<Spinner>;
pub(crate) type Glows = Leaves<Glow>;

/// The faint fill a button or chip takes on while lit.
pub(crate) fn lit() -> Hsla {
    theme::token::raised()
}
