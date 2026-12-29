//! Drawing the floating space: its window, its preview and its button.
use super::{Float, Grab, Grip, Place, View, bar::BAR};
use crate::desktop::{
    shell::{Shell, layout::DraggedEdge},
    terminal::{dragged, preview::Preview},
    ui::{
        components::{POP, dot, icon_button, keep_focus, key, line, pane_zpx, zpx},
        theme::{
            self, icon, radius, size, space,
            token::{self, Tone},
        },
    },
};
use gpui::{
    AnimationExt, AnyElement, AppContext, BoxShadow, Context, DispatchPhase, Div, DragMoveEvent,
    InteractiveElement, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, ParentElement,
    Pixels, Point, Render, SpringAnimation, Stateful, StatefulInteractiveElement, Styled, Window,
    canvas, div, point, prelude::FluentBuilder, px,
};

/// How wide the strips that grab the edges are, and how far a corner reaches.
const EDGE: f32 = 8.;
const CORNER: f32 = 16.;
/// The preview's width, how short and tall its screen gets, and the bar
/// under it.
const PREVIEW: f32 = 294.;
const PREVIEW_SCREEN: (f32, f32) = (110., 220.);
const PREVIEW_BAR: f32 = 36.;
/// How far the window and the preview travel as they appear.
const RISE: f32 = 6.;

impl Render for Grip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// The app window's size in design pixels.
fn area(window: &Window) -> (f32, f32) {
    let scale = f32::from(window.rem_size()) / theme::zoom::BASE;
    let size = window.viewport_size();
    (
        f32::from(size.width) / scale,
        f32::from(size.height) / scale,
    )
}

/// Wide and soft, deepest under the window, with a tighter one at its edge.
fn shadows() -> Vec<BoxShadow> {
    let strength = if theme::look::light() { 0.4 } else { 1. };
    [(24., 56., 0.6), (4., 14., 0.35)]
        .map(|(down, blur, dark)| BoxShadow {
            color: gpui::black().opacity(dark * strength),
            offset: point(px(0.), px(down)),
            blur_radius: px(blur),
            spread_radius: px(0.),
            inset: false,
        })
        .to_vec()
}

impl Shell {
    fn float_place(&self, window: &Window) -> Place {
        let area = area(window);
        self.float
            .as_ref()
            .and_then(|float| float.place)
            .unwrap_or_else(|| Place::centered(area))
            .within(area)
    }

    /// The floating window or its preview; nothing while minimized.
    pub(crate) fn float_layer(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let view = self.float.as_ref().map(|float| float.view);
        if view != Some(View::Preview) {
            self.float_preview = None;
        }
        match view? {
            View::Open => Some(self.float_window(window, cx)),
            View::Minimized => None,
            View::Preview => self.preview_window(window, cx),
        }
    }

    fn float_window(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let float = self.float.as_ref();
        let maximized = float.is_some_and(|float| float.maximized);
        let terminal = float
            .and_then(|float| self.panes.get(&float.active))
            .map(|pane| pane.view.clone());
        let place = self.float_place(window);
        let active = float.map_or("", |float| float.active.as_str());
        let pulse = self.pulse(active, cx);
        let pulse = pulse.map(|props| self.pulses.get(key("float-pulse", active), props, cx));
        div()
            .id("float")
            .absolute()
            .map(|frame| {
                if maximized {
                    frame
                        .top(zpx(size::GAP))
                        .left(zpx(size::GAP))
                        .right(zpx(size::GAP))
                        .bottom(zpx(size::GAP + self.status_height()))
                } else {
                    frame
                        .left(zpx(place.x))
                        .top(zpx(place.y))
                        .w(zpx(place.width))
                        .h(zpx(place.height))
                }
            })
            .occlude()
            .flex()
            .flex_col()
            .rounded(pane_zpx(radius::XL))
            .border(line())
            .border_color(token::border())
            .bg(theme::terminal_background())
            .shadow(shadows())
            .child(self.float_bar(maximized, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .children(terminal),
            )
            .child(self.drag_sensor(cx))
            .children(pulse)
            .when(!maximized, |frame| {
                frame.child(resize_mark()).children(self.float_edges(cx))
            })
            .on_drag_move(cx.listener(Self::drag_float))
            .with_spring(
                "float-pop",
                SpringAnimation::new(POP).to(true).from(false),
                move |frame, phase| {
                    let frame = frame.opacity(phase.0.clamp(0., 1.));
                    // Maximized, a margin would resize the terminal.
                    match maximized {
                        true => frame,
                        false => frame.mt(zpx(RISE * (1. - phase.0))),
                    }
                },
            )
            .into_any_element()
    }

    /// Remember where a drag starts, and give the window the keyboard.
    pub(super) fn grab_float(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.float_grab = Some(Grab {
            at: event.position,
            place: self.float_place(window),
            loose: false,
            moved: false,
        });
        self.restore_float(window, cx);
    }

    /// A press in the terminal; the pointer may drag the window from there.
    pub(super) fn grab_screen(&mut self, window: &Window) {
        if self.float.as_ref().is_some_and(|float| !float.maximized) {
            self.float_grab = Some(Grab {
                at: window.mouse_position(),
                place: self.float_place(window),
                loose: true,
                moved: false,
            });
        }
    }

    /// Follows the pointer wherever a drag from the terminal takes it.
    fn drag_sensor(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let shell = cx.entity().downgrade();
        canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture {
                        let _ = shell.update(cx, |this, cx| this.drag_screen(event, window, cx));
                    }
                });
            },
        )
        .absolute()
        .size_0()
    }

    /// Move the window with a drag that began in the terminal.
    fn drag_screen(&mut self, event: &MouseMoveEvent, window: &Window, cx: &mut Context<Self>) {
        let Some(grab) = self.float_grab.as_mut().filter(|grab| grab.loose) else {
            return;
        };
        if event.pressed_button != Some(MouseButton::Left) {
            self.float_grab = None;
            return;
        }
        grab.moved |= dragged(grab.at, event.position);
        if grab.moved {
            self.move_float(Grip(0, 0), event.position, window, cx);
        }
    }

    fn drag_float(
        &mut self,
        event: &DragMoveEvent<Grip>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_float(*event.drag(cx), event.event.position, window, cx);
    }

    fn move_float(
        &mut self,
        grip: Grip,
        to: Point<Pixels>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(grab), Some(float)) = (self.float_grab, &mut self.float) else {
            return;
        };
        let scale = f32::from(window.rem_size()) / theme::zoom::BASE;
        let by = to - grab.at;
        let by = (f32::from(by.x) / scale, f32::from(by.y) / scale);
        let place = Some(grab.place.dragged(grip, by, area(window)));
        if float.place != place {
            float.place = place;
            cx.notify();
        }
    }

    /// Strips over the edges and corners that resize the window.
    fn float_edges(&self, cx: &mut Context<Self>) -> Vec<Stateful<Div>> {
        let out = zpx(-EDGE / 2.);
        let grips = [
            Grip(0, -1),
            Grip(0, 1),
            Grip(-1, 0),
            Grip(1, 0),
            Grip(-1, -1),
            Grip(1, -1),
            Grip(-1, 1),
            Grip(1, 1),
        ];
        grips
            .into_iter()
            .enumerate()
            .map(|(index, grip)| {
                let Grip(x, y) = grip;
                let strip = keep_focus(div())
                    .id(("float-edge", index))
                    .absolute()
                    .occlude()
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::grab_float))
                    .on_drag(grip, |grip, _, _, cx| cx.new(|_| *grip));
                let strip = match x {
                    -1 => strip.left(out),
                    1 => strip.right(out),
                    _ => strip.left(zpx(CORNER / 2.)).right(zpx(CORNER / 2.)),
                };
                let strip = match y {
                    -1 => strip.top(out),
                    1 => strip.bottom(out),
                    _ => strip.top(zpx(CORNER / 2.)).bottom(zpx(CORNER / 2.)),
                };
                match (x, y) {
                    (0, _) => strip.h(zpx(EDGE)).cursor_ns_resize(),
                    (_, 0) => strip.w(zpx(EDGE)).cursor_ew_resize(),
                    _ if x == y => strip.size(zpx(CORNER)).cursor_nwse_resize(),
                    _ => strip.size(zpx(CORNER)).cursor_nesw_resize(),
                }
            })
            .collect()
    }

    /// The active tab's screen, small and live, in the terminals' corner.
    fn preview_window(&mut self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let float = self.float.as_ref()?;
        let terminal = self.panes.get(&float.active)?.view.clone();
        let shown = self
            .float_preview
            .clone()
            .filter(|preview| preview.read(cx).shows(&terminal));
        let preview = shown.unwrap_or_else(|| cx.new(|cx| Preview::new(terminal, cx)));
        self.float_preview = Some(preview.clone());
        let float = self.float.as_ref()?;
        // Beside the panel on the right, when one shows.
        let panel = if self.on_left(DraggedEdge::Sidebar) {
            self.files.then_some(self.files_width)
        } else {
            self.sidebar.then_some(self.sidebar_width)
        };
        let right = (panel.unwrap_or(0.) + space::S16)
            .min(area(window).0 - PREVIEW - space::S16)
            .max(0.);
        // The window's own shape, so its screen fills the picture.
        let (width, height) = match float.maximized {
            true => area(window),
            false => {
                let place = self.float_place(window);
                (place.width, place.height)
            }
        };
        let screen = (PREVIEW * (height - BAR) / width).clamp(PREVIEW_SCREEN.0, PREVIEW_SCREEN.1);
        Some(
            keep_focus(div())
                .id("float-pip")
                .absolute()
                .right(zpx(right))
                .bottom(zpx(self.status_height() + space::S16))
                .w(zpx(PREVIEW))
                .occlude()
                .flex()
                .flex_col()
                .rounded(pane_zpx(radius::XL))
                .border(line())
                .border_color(Tone::Accent.solid().opacity(0.5))
                .bg(theme::terminal_background())
                .shadow_xl()
                .child(
                    div()
                        .h(zpx(screen))
                        .p(zpx(space::S8))
                        .overflow_hidden()
                        .child(preview),
                )
                .child(self.preview_bar(float, cx))
                .with_spring(
                    "float-pip-pop",
                    SpringAnimation::new(POP).to(true).from(false),
                    |frame, phase| {
                        frame
                            .opacity(phase.0.clamp(0., 1.))
                            .mb(zpx(-RISE * (1. - phase.0)))
                    },
                )
                .into_any_element(),
        )
    }

    /// Under the preview: its tab, how many more there are, and the way back.
    fn preview_bar(&self, float: &Float, cx: &mut Context<Self>) -> Div {
        let more = float.tabs.len().saturating_sub(1);
        div()
            .flex_none()
            .h(zpx(PREVIEW_BAR))
            .pl(zpx(space::S12))
            .pr(zpx(space::S2))
            .flex()
            .items_center()
            .gap(zpx(space::S8))
            .border_t(line())
            .border_color(token::border())
            .text_size(zpx(size::META))
            .when(self.float_live(), |bar| bar.child(dot(Tone::Ok.solid())))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .child(self.float_title(&float.active)),
            )
            .when(more > 0, |bar| {
                bar.child(
                    div()
                        .flex_none()
                        .text_color(token::text_muted())
                        .child(format!("+{more}")),
                )
            })
            .child(div().flex_1())
            .child(
                icon_button("float-restore", icon::MAXIMIZE)
                    .tooltip("Back to window")
                    .on_click(cx.listener(|this, _, window, cx| this.restore_float(window, cx))),
            )
    }

    /// The status bar's height, none while it is hidden.
    fn status_height(&self) -> f32 {
        match self.settings.text("status.size").as_str() {
            "hidden" => 0.,
            "compact" => size::FOOTER - 8.,
            _ => size::FOOTER,
        }
    }

    /// The sidebar's button, with a dot while it hides something running.
    pub(crate) fn float_button(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let view = self.float.as_ref().map(|float| float.view);
        let tooltip = match view {
            None => "Floating terminal",
            Some(View::Open) => "Minimize floating terminal",
            Some(View::Minimized | View::Preview) => "Show floating terminal",
        };
        let live = view == Some(View::Minimized) && self.float_live();
        div()
            .relative()
            .child(
                icon_button("open-float", icon::FLOAT)
                    .tooltip(tooltip)
                    .toggled(view == Some(View::Open))
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_float(window, cx))),
            )
            .when(live, |button| {
                button.child(
                    dot(Tone::Ok.solid())
                        .absolute()
                        .top(zpx(space::S4))
                        .right(zpx(space::S4)),
                )
            })
    }
}

/// The corner mark that says the window resizes.
fn resize_mark() -> Div {
    div()
        .absolute()
        .right(zpx(space::S6))
        .bottom(zpx(space::S6))
        .size(zpx(space::S8))
        .border_r(zpx(1.5))
        .border_b(zpx(1.5))
        .rounded_br(zpx(radius::Radius(3.)))
        .border_color(token::text_faint())
}
