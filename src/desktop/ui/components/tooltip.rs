use super::{line, menu::POP, zpx};
use crate::desktop::{
    platform::keys,
    ui::theme::{self, look, radius, size, space, token},
};
use gpui::{prelude::*, *};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::{Duration, Instant},
};

/// How long the pointer rests on a control before its tooltip shows.
const DELAY: Duration = Duration::from_millis(450);
/// The same for text that shows only because it is cut off.
const CUT_DELAY: Duration = Duration::from_millis(700);
/// The wait after another tooltip was showing within `WARM`.
const SETTLE: Duration = Duration::from_millis(100);
const WARM: Duration = Duration::from_millis(400);

const MAX_WIDTH: f32 = 380.;
const MAX_LINES: usize = 8;
/// Least distance to the window's edges.
const MARGIN: Pixels = px(8.);
/// Design pixels between the control and the tooltip, arrow included.
const GAP: f32 = 8.;
const ARROW: f32 = 5.;
const RISE: f32 = 5.;
/// The farthest a tooltip slides over from the one before it.
const GLIDE: f32 = 260.;

/// What a tooltip says. It finds its own side, size and position.
#[derive(Clone)]
pub(crate) struct Tooltip {
    text: SharedString,
    keys: Option<SharedString>,
    hint: Option<SharedString>,
    font: Option<SharedString>,
    beside: bool,
    cut_off: bool,
}

impl Tooltip {
    pub(crate) fn new(text: impl Into<SharedString>) -> Self {
        Self {
            text: text.into(),
            keys: None,
            hint: None,
            font: None,
            beside: false,
            cut_off: false,
        }
    }

    /// The control's shortcut, such as `Ctrl+Enter`, drawn as key caps; empty
    /// for none.
    pub(crate) fn keys(mut self, keys: impl Into<SharedString>) -> Self {
        self.keys = Some(keys.into()).filter(|keys| !keys.is_empty());
        self
    }

    /// A quieter second line.
    pub(crate) fn hint(mut self, hint: impl Into<Option<SharedString>>) -> Self {
        self.hint = hint.into();
        self
    }

    /// For paths, branches and other literal text.
    pub(crate) fn mono(mut self) -> Self {
        self.font = Some(theme::MONO.into());
        self
    }

    /// Prefers the left or right, for controls stacked in a list, so the
    /// tooltip doesn't cover the ones above and below.
    pub(crate) fn beside(mut self) -> Self {
        self.beside = true;
        self
    }

    /// Shows only while the control is too narrow for the text, in the
    /// control's own font.
    pub(crate) fn if_cut_off(mut self) -> Self {
        self.cut_off = true;
        self
    }

    fn delay(&self) -> Duration {
        if self.cut_off { CUT_DELAY } else { DELAY }
    }

    fn bubble(&self) -> Div {
        div()
            .flex()
            .flex_col()
            .gap(zpx(space::S2))
            .px(zpx(space::S10))
            .py(zpx(space::S6))
            .rounded(zpx(radius::MD))
            .bg(surfaces().0)
            .border(line())
            .border_color(token::border())
            .shadow_md()
            .whitespace_normal()
            .font_family(look::font())
            .font_weight(look::weight())
            .text_size(zpx(size::META))
            .line_height(zpx(size::META_LINE))
            .text_color(token::text())
            .child(
                div()
                    .max_w_full()
                    .flex()
                    .items_center()
                    .gap(zpx(space::S8))
                    .child(
                        div()
                            .min_w_0()
                            .line_clamp(MAX_LINES)
                            .text_ellipsis()
                            .when_some(self.font.clone(), |text, font| text.font_family(font))
                            .child(self.text.clone()),
                    )
                    .children(self.keys.as_ref().map(key_caps)),
            )
            .children(self.hint.clone().map(|hint| {
                div()
                    .max_w_full()
                    .line_clamp(MAX_LINES)
                    .text_ellipsis()
                    .text_color(token::text_muted())
                    .child(hint)
            }))
    }
}

impl From<&'static str> for Tooltip {
    fn from(text: &'static str) -> Self {
        Self::new(text)
    }
}

/// The tooltip's surface and its key caps'.
fn surfaces() -> (Hsla, Hsla) {
    if look::light() {
        (token::menu_card(), token::raised())
    } else {
        (token::raised(), token::menu_card())
    }
}

/// The keys of a chord. A `+` at the end is a key itself, as in `Ctrl++`.
fn chord(text: &str) -> Vec<SharedString> {
    let split = text
        .char_indices()
        .rev()
        .skip(1)
        .find(|(_, letter)| *letter == '+');
    let (held, last) = match split {
        Some((at, _)) => (&text[..at], &text[at + 1..]),
        None => ("", text),
    };
    held.split('+')
        .chain([last])
        .filter(|key| !key.is_empty())
        .map(|key| match key {
            "Alt" => keys::keys("Option", "Alt").into(),
            key => key.to_owned().into(),
        })
        .collect()
}

fn key_caps(keys: &SharedString) -> Div {
    div()
        .flex_none()
        .flex()
        .gap(zpx(3.))
        .children(chord(keys).into_iter().map(|key| {
            div()
                .min_w(zpx(size::META_LINE))
                .px(zpx(5.))
                .flex()
                .justify_center()
                .rounded(zpx(radius::XS))
                .border(line())
                .border_color(token::border())
                .bg(surfaces().1)
                .text_size(zpx(size::LABEL))
                .line_height(zpx(size::META_LINE - 2.))
                .text_color(token::text_secondary())
                .child(key)
        }))
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Side {
    Above,
    Below,
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Spot {
    side: Side,
    bounds: Bounds<Pixels>,
    /// Where the arrow's tip points along the edge, in window coordinates.
    arrow: Pixels,
}

/// The first side of `anchor` with room for `size`, or the roomiest, slid
/// along that side to stay inside `window`. `unit` is one design pixel.
fn place(
    anchor: Bounds<Pixels>,
    size: Size<Pixels>,
    window: Size<Pixels>,
    beside: bool,
    unit: Pixels,
) -> Spot {
    let gap = unit * GAP;
    let spare = |side| match side {
        Side::Above => anchor.top() - gap - MARGIN - size.height,
        Side::Below => window.height - anchor.bottom() - gap - MARGIN - size.height,
        Side::Left => anchor.left() - gap - MARGIN - size.width,
        Side::Right => window.width - anchor.right() - gap - MARGIN - size.width,
    };
    let order = if beside {
        [Side::Right, Side::Left, Side::Below, Side::Above]
    } else {
        [Side::Above, Side::Below, Side::Right, Side::Left]
    };
    let side = order
        .into_iter()
        .find(|side| spare(*side) >= px(0.))
        .unwrap_or_else(|| {
            order
                .into_iter()
                .reduce(|best, side| {
                    if spare(side) > spare(best) {
                        side
                    } else {
                        best
                    }
                })
                .unwrap_or(Side::Below)
        });
    let middle = anchor.center();
    let wanted = match side {
        Side::Above => point(middle.x - size.width / 2., anchor.top() - gap - size.height),
        Side::Below => point(middle.x - size.width / 2., anchor.bottom() + gap),
        Side::Left => point(
            anchor.left() - gap - size.width,
            middle.y - size.height / 2.,
        ),
        Side::Right => point(anchor.right() + gap, middle.y - size.height / 2.),
    };
    let inside = |at: Pixels, length: Pixels, room: Pixels| {
        at.min(room - MARGIN - length).max(MARGIN).round()
    };
    let bounds = Bounds::new(
        point(
            inside(wanted.x, size.width, window.width),
            inside(wanted.y, size.height, window.height),
        ),
        size,
    );
    // Clear of the rounded corners.
    let inset = unit * (radius::MD.0 + ARROW);
    let along = |at: Pixels, from: Pixels, to: Pixels| {
        let half = (from + to) / 2.;
        at.max((from + inset).min(half)).min((to - inset).max(half))
    };
    let arrow = match side {
        Side::Above | Side::Below => along(middle.x, bounds.left(), bounds.right()),
        Side::Left | Side::Right => along(middle.y, bounds.top(), bounds.bottom()),
    };
    Spot {
        side,
        bounds,
        arrow,
    }
}

/// Where a control is drawn, kept across frames.
#[derive(Default)]
struct Control {
    /// The part of it in view.
    area: Cell<Bounds<Pixels>>,
    hitbox: RefCell<Option<Hitbox>>,
    text: RefCell<Option<(Pixels, TextStyle)>>,
}

impl Control {
    /// Whether the pointer is on it with nothing, such as a dialog, between.
    fn on_top(&self, window: &Window) -> bool {
        self.hitbox
            .borrow()
            .as_ref()
            .is_some_and(|hitbox| hitbox.is_hovered_at(window.mouse_position(), window))
    }
}

pub(crate) trait Tip: StatefulInteractiveElement + ParentElement {
    /// Shows `tooltip` beside this element while the pointer rests on it.
    fn tip(self, tooltip: impl Into<Tooltip>) -> Self {
        let tooltip = tooltip.into();
        let cut_off = tooltip.cut_off;
        let control: Rc<RefCell<Rc<Control>>> = Rc::default();
        let drawn = control.clone();
        self.child(
            canvas(
                move |area, window, _| {
                    let kept = window.with_global_id("tip".into(), |id, window| {
                        window.with_element_state(id, |kept: Option<Rc<Control>>, _| {
                            let kept = kept.unwrap_or_default();
                            (kept.clone(), kept)
                        })
                    });
                    kept.area.set(area.intersect(&window.content_mask().bounds));
                    *kept.hitbox.borrow_mut() =
                        Some(window.insert_hitbox(area, HitboxBehavior::Normal));
                    if cut_off {
                        *kept.text.borrow_mut() = Some((area.size.width, window.text_style()));
                    }
                    *drawn.borrow_mut() = kept;
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        )
        .tooltip(move |window, cx| {
            let control = control.borrow().clone();
            let tooltip = tooltip.clone();
            cx.new(|cx| Showing::new(tooltip, control, window, cx))
                .into()
        })
        .tooltip_show_delay(SETTLE)
    }
}

impl<E: StatefulInteractiveElement + ParentElement> Tip for E {}

/// The last tooltip that went away while showing.
#[derive(Clone, Copy)]
struct Last {
    at: Instant,
    spot: Spot,
}

impl Global for Last {}

/// A tooltip on screen, or about to be.
struct Showing {
    tooltip: Tooltip,
    control: Rc<Control>,
    visible: bool,
    before: Option<Spot>,
    spot: Rc<Cell<Option<Spot>>>,
    _wait: Option<Task<()>>,
    _keys: Subscription,
}

impl Showing {
    fn new(
        mut tooltip: Tooltip,
        control: Rc<Control>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let now = cx.background_executor().now();
        let before = cx
            .try_global::<Last>()
            .filter(|last| now.duration_since(last.at) < WARM)
            .map(|last| last.spot);
        let fits = tooltip.cut_off
            && !control
                .text
                .borrow()
                .as_ref()
                .is_some_and(|(room, style)| cut_off(&tooltip.text, *room, style, window));
        if tooltip.cut_off {
            tooltip.font = control
                .text
                .borrow()
                .as_ref()
                .map(|(_, style)| style.font_family.clone());
        }
        let wait = (!fits && before.is_none()).then(|| {
            let rest = tooltip.delay() - SETTLE;
            cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(rest).await;
                let _ = this.update_in(cx, |this, window, cx| {
                    this.visible = this.control.on_top(window);
                    cx.notify();
                });
            })
        });
        Self {
            tooltip,
            control,
            visible: !fits && before.is_some(),
            before,
            spot: Rc::default(),
            _wait: wait,
            _keys: cx.observe_keystrokes(|this, _, _, cx| this.dismiss(cx)),
        }
    }

    /// The pointer moved off the control.
    fn leave(&mut self, cx: &mut Context<Self>) {
        if let Some(spot) = self.spot.get().filter(|_| self.visible) {
            let at = cx.background_executor().now();
            cx.set_global(Last { at, spot });
        }
        self.dismiss(cx);
    }

    /// Gone until the pointer leaves and comes back.
    fn dismiss(&mut self, cx: &mut Context<Self>) {
        self._wait = None;
        if self.visible {
            self.visible = false;
            cx.notify();
        }
    }
}

fn cut_off(text: &SharedString, room: Pixels, style: &TextStyle, window: &mut Window) -> bool {
    let size = style.font_size.to_pixels(window.rem_size());
    let run = style.to_run(text.len());
    let full = window
        .text_system()
        .shape_line(text.clone(), size, &[run], None);
    full.width > room + px(0.5)
}

impl Render for Showing {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        let left = this.clone();
        let control = self.control.clone();
        let pointer = canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture
                        && !control.area.get().contains(&event.position)
                    {
                        let _ = left.update(cx, |this, cx| this.leave(cx));
                    }
                });
                window.on_mouse_event(move |_: &MouseDownEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture {
                        let _ = this.update(cx, |this, cx| this.dismiss(cx));
                    }
                });
            },
        );
        div().child(pointer).when(self.visible, |tip| {
            let mut floating = tooltip_at(self.tooltip.clone(), self.control.area.get());
            floating.before = self.before;
            floating.spot = self.spot.clone();
            tip.child(floating.with_spring(
                "in",
                SpringAnimation::new(POP).to(1f32).from(0f32),
                |mut floating, phase| {
                    floating.phase = phase;
                    floating
                },
            ))
        })
    }
}

/// `tooltip` drawn at once beside `anchor`, in window coordinates.
pub(crate) fn tooltip_at(tooltip: Tooltip, anchor: Bounds<Pixels>) -> Floating {
    Floating {
        tooltip,
        anchor,
        before: None,
        spot: Rc::default(),
        phase: 1.,
    }
}

/// Takes no room where it is placed and draws the tooltip beside its anchor.
pub(crate) struct Floating {
    tooltip: Tooltip,
    anchor: Bounds<Pixels>,
    /// The tooltip this one takes over from.
    before: Option<Spot>,
    spot: Rc<Cell<Option<Spot>>>,
    /// How far it has come in, from 0 to 1.
    phase: f32,
}

impl Floating {
    /// How far from its spot it starts: where a near neighbour's was, else
    /// a little toward the control.
    fn start(&self, spot: Spot, unit: Pixels) -> Point<Pixels> {
        if let Some(before) = self.before {
            let from = before.bounds.center() - spot.bounds.center();
            let near = before.side == spot.side && from.magnitude() < f64::from(unit * GLIDE);
            return if near { from } else { Point::default() };
        }
        let rise = unit * RISE;
        match spot.side {
            Side::Above => point(px(0.), rise),
            Side::Below => point(px(0.), -rise),
            Side::Left => point(rise, px(0.)),
            Side::Right => point(-rise, px(0.)),
        }
    }
}

pub(crate) struct Drawn {
    bubble: AnyElement,
    spot: Spot,
    shift: Point<Pixels>,
    opacity: f32,
    unit: Pixels,
}

impl Element for Floating {
    type RequestLayoutState = ();
    type PrepaintState = Drawn;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (window.request_layout(Style::default(), [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Drawn {
        let unit = zpx(1.).to_pixels(window.rem_size());
        let view = window.viewport_size();
        let widest = (view.width - MARGIN * 2.).min(unit * MAX_WIDTH).max(px(0.));
        let room = size(AvailableSpace::Definite(widest), AvailableSpace::MaxContent);
        // One that takes over from another stays solid.
        let opacity = match self.before {
            Some(_) => 1.,
            None => self.phase.clamp(0., 1.),
        };
        let bubble = || {
            self.tooltip
                .bubble()
                .max_w(widest)
                .opacity(opacity)
                .debug_selector(|| "tooltip".into())
        };
        let mut drawn = bubble().into_any_element();
        let mut extent = drawn.layout_as_root(room, window, cx);
        // Text wraps only inside a set width.
        if extent.width >= widest {
            drawn = bubble().w(widest).into_any_element();
            extent = drawn.layout_as_root(room, window, cx);
        }
        let spot = place(self.anchor, extent, view, self.tooltip.beside, unit);
        let shift = self.start(spot, unit) * (1. - self.phase);
        drawn.prepaint_at(spot.bounds.origin + shift, window, cx);
        self.spot.set(Some(spot));
        Drawn {
            bubble: drawn,
            spot,
            shift,
            opacity,
            unit,
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        drawn: &mut Drawn,
        window: &mut Window,
        cx: &mut App,
    ) {
        drawn.bubble.paint(window, cx);
        paint_arrow(drawn, window);
    }
}

fn paint_arrow(drawn: &Drawn, window: &mut Window) {
    let (spot, unit) = (drawn.spot, drawn.unit);
    let edge = line();
    let bounds = spot.bounds + drawn.shift;
    let (half, reach) = (unit * ARROW, unit * ARROW);
    // `out` runs away from the bubble, starting inside its border.
    let at = |along: Pixels, out: Pixels| match spot.side {
        Side::Above => point(
            spot.arrow + drawn.shift.x + along,
            bounds.bottom() - edge + out,
        ),
        Side::Below => point(
            spot.arrow + drawn.shift.x + along,
            bounds.top() + edge - out,
        ),
        Side::Left => point(
            bounds.right() - edge + out,
            spot.arrow + drawn.shift.y + along,
        ),
        Side::Right => point(
            bounds.left() + edge - out,
            spot.arrow + drawn.shift.y + along,
        ),
    };
    let corners = [at(-half, px(0.)), at(px(0.), reach), at(half, px(0.))];
    let mut fill = PathBuilder::fill();
    fill.add_polygon(&corners, true);
    if let Ok(path) = fill.build() {
        window.paint_path(path, surfaces().0.opacity(drawn.opacity));
    }
    let mut stroke = PathBuilder::stroke(edge);
    stroke.add_polygon(&corners, false);
    if let Ok(path) = stroke.build() {
        window.paint_path(path, token::border().opacity(drawn.opacity));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    const WINDOW: Size<Pixels> = Size {
        width: px(1000.),
        height: px(700.),
    };

    fn at(x: f32, y: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(30.), px(30.)))
    }

    fn spot(x: f32, y: f32, width: f32, beside: bool) -> Spot {
        place(at(x, y), size(px(width), px(32.)), WINDOW, beside, px(1.))
    }

    #[test]
    fn takes_the_first_side_with_room() {
        assert_eq!(spot(500., 300., 100., false).side, Side::Above);
        assert_eq!(spot(500., 8., 100., false).side, Side::Below);
        assert_eq!(spot(500., 668., 100., false).side, Side::Above);
        assert_eq!(spot(8., 300., 100., true).side, Side::Right);
        assert_eq!(spot(962., 300., 100., true).side, Side::Left);
    }

    #[test]
    fn stays_in_the_window_and_still_points_at_the_control() {
        for (x, y) in [(0., 0.), (970., 0.), (0., 670.), (970., 670.)] {
            for beside in [false, true] {
                let spot = spot(x, y, 200., beside);
                let bounds = spot.bounds;
                assert!(bounds.left() >= MARGIN && bounds.top() >= MARGIN);
                assert!(bounds.right() <= WINDOW.width - MARGIN);
                assert!(bounds.bottom() <= WINDOW.height - MARGIN);
                assert!(!bounds.intersects(&at(x, y)));
                let (from, to) = match spot.side {
                    Side::Above | Side::Below => (x, x + 30.),
                    Side::Left | Side::Right => (y, y + 30.),
                };
                assert!(spot.arrow >= px(from) && spot.arrow <= px(to), "{spot:?}");
            }
        }
    }

    #[test]
    fn one_too_big_for_every_side_starts_at_the_margin() {
        let spot = place(
            at(500., 300.),
            size(px(2000.), px(900.)),
            WINDOW,
            false,
            px(1.),
        );
        assert_eq!(spot.bounds.origin, point(MARGIN, MARGIN));
    }

    #[test]
    fn chords_split_into_keys() {
        assert_eq!(chord("Ctrl+Enter"), ["Ctrl", "Enter"]);
        assert_eq!(chord("+"), ["+"]);
        assert_eq!(chord("Ctrl+-"), ["Ctrl", "-"]);
        assert_eq!(chord("Ctrl++"), ["Ctrl", "+"]);
        assert_eq!(chord("Ctrl+Shift+["), ["Ctrl", "Shift", "["]);
    }

    struct Two;

    impl Render for Two {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let control = |id: &'static str| div().id(id).size(px(40.));
            div()
                .size_full()
                .pt(px(100.))
                .pl(px(100.))
                .flex()
                .child(control("one").tip(Tooltip::new("First").keys("Alt+C")))
                .child(control("two").tip("Second"))
                .child(
                    control("fits")
                        .w(px(200.))
                        .tip(Tooltip::new("Third").if_cut_off()),
                )
        }
    }

    fn rest(x: f32, ms: u64, cx: &mut VisualTestContext) -> Option<Bounds<Pixels>> {
        cx.simulate_mouse_move(point(px(x), px(120.)), None, Modifiers::default());
        cx.executor().advance_clock(Duration::from_millis(ms));
        cx.run_until_parked();
        cx.debug_bounds("tooltip")
    }

    #[gpui::test]
    fn waits_once_then_follows_the_pointer_to_the_next_control(cx: &mut TestAppContext) {
        let (_, cx) = cx.add_window_view(|_, _| Two);
        assert!(rest(120., 200, cx).is_none());
        assert!(rest(120., 300, cx).is_some());
        assert!(rest(160., 150, cx).is_some());
        // Its text is not cut off.
        assert!(rest(250., 1000, cx).is_none());
        assert!(rest(120., 200, cx).is_none());
    }

    struct Covered(bool);

    impl Render for Covered {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .child(div().id("under").size(px(200.)).tip("Under"))
                .when(self.0, |root| {
                    root.child(div().absolute().inset_0().occlude())
                })
        }
    }

    #[gpui::test]
    fn stays_away_when_a_dialog_covers_the_control(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, _| Covered(false));
        assert!(rest(120., 200, cx).is_none());
        view.update(cx, |view, cx| {
            view.0 = true;
            cx.notify();
        });
        cx.executor().advance_clock(Duration::from_millis(1000));
        cx.run_until_parked();
        assert!(cx.debug_bounds("tooltip").is_none());
    }

    struct InNoWrap;

    impl Render for InNoWrap {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .whitespace_nowrap()
                .child(tooltip_at(Tooltip::new("long/".repeat(60)), at(500., 300.)))
        }
    }

    #[gpui::test]
    fn long_text_wraps_where_the_text_around_it_does_not(cx: &mut TestAppContext) {
        let (_, cx) = cx.add_window_view(|_, _| InNoWrap);
        let bounds = cx.debug_bounds("tooltip").unwrap();
        assert!(bounds.size.height > px(50.), "{bounds:?}");
    }

    #[gpui::test]
    fn a_key_or_a_press_puts_it_away(cx: &mut TestAppContext) {
        let (_, cx) = cx.add_window_view(|_, _| Two);
        assert!(rest(120., 500, cx).is_some());
        cx.simulate_keystrokes("a");
        assert!(cx.debug_bounds("tooltip").is_none());

        rest(10., 1000, cx);
        assert!(rest(120., 200, cx).is_none());
        cx.simulate_mouse_down(
            point(px(120.), px(120.)),
            MouseButton::Left,
            Modifiers::default(),
        );
        cx.executor().advance_clock(Duration::from_millis(1000));
        cx.run_until_parked();
        assert!(cx.debug_bounds("tooltip").is_none());
    }
}
