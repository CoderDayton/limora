//! Drawing the floating space: its window, its preview and its button.
use super::{Float, Grab, Grip, Place, View};
use crate::desktop::{
    shell::{
        Rename, Shell,
        format::{front_program, program_badge},
        layout::DraggedEdge,
    },
    tabs::panes::focus_ring,
    terminal::{
        card::{
            TAB_GAP, TAB_TOP, bar_line, connected, flare, level_with_tabs, lit_button, tab_label,
        },
        preview::Preview,
    },
    ui::{
        components::{
            POP, dot, glyph, hover_button, icon_button, keep_focus, key, line, pane_zpx, zpx,
        },
        theme::{
            self, icon, radius, size, space,
            token::{self, Tone},
        },
    },
};
use gpui::{
    AnimationExt, AnyElement, AppContext, ClickEvent, Context, Div, DragMoveEvent,
    InteractiveElement, IntoElement, MouseButton, MouseDownEvent, ParentElement, Render,
    SharedString, SpringAnimation, Stateful, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder,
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
/// A crowded tab stays wide enough for a short name; the strip scrolls.
const TAB_LEAST: f32 = 96.;
/// The least room left in the title bar to drag the window by.
const HANDLE: f32 = 40.;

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
        let ring = pulse.is_none() && self.float_front().is_some();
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
            .shadow_xl()
            .child(self.float_bar(maximized, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .children(terminal),
            )
            .when(ring, |frame| frame.child(focus_ring()))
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

    /// The title bar: tabs, room to drag the window by, and its buttons.
    fn float_bar(&self, maximized: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let tabs: Vec<_> = self
            .float
            .iter()
            .flat_map(|float| &float.tabs)
            .map(|tab| self.float_tab(tab, cx))
            .collect();
        let handle = div()
            .id("float-handle")
            .flex_1()
            .min_w(zpx(HANDLE))
            .h_full()
            .on_mouse_down(MouseButton::Left, cx.listener(Self::grab_float))
            .on_click(cx.listener(|this, event: &ClickEvent, _, cx| {
                if event.click_count() == 2 {
                    this.maximize_float(cx);
                }
            }))
            .when(!maximized, |handle| {
                handle.on_drag(Grip(0, 0), |grip, _, _, cx| cx.new(|_| *grip))
            });
        keep_focus(div())
            .relative()
            .flex_none()
            .h(zpx(size::HEADER))
            .px(zpx(space::S8))
            .flex()
            .items_center()
            .gap(zpx(space::S4))
            .rounded_t(pane_zpx(radius::XL))
            .bg(token::chrome())
            .child(bar_line())
            .child(
                div()
                    .id("float-tabs")
                    .h_full()
                    .min_w_0()
                    .flex_shrink_1()
                    .flex()
                    .items_end()
                    .px(zpx(TAB_GAP))
                    .gap(zpx(TAB_GAP))
                    .overflow_x_scroll()
                    .track_scroll(&self.float_scroll)
                    .children(tabs),
            )
            .child(level_with_tabs(
                icon_button("float-new-tab", icon::PLUS)
                    .tooltip("New floating tab")
                    .on_click(cx.listener(|this, _, window, cx| this.new_floating(window, cx))),
            ))
            .child(handle)
            .child(self.float_buttons(maximized, cx))
    }

    fn float_buttons(&self, maximized: bool, cx: &mut Context<Self>) -> Div {
        let (size_icon, size_tip) = if maximized {
            (icon::WINDOW_RESTORE, "Restore")
        } else {
            (icon::WINDOW_MAXIMIZE, "Maximize")
        };
        div()
            .h_full()
            .flex_none()
            .flex()
            .items_center()
            .gap(zpx(space::S2))
            .child(
                icon_button("float-preview", icon::FLOAT)
                    .tooltip("Picture in picture")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.shrink_float(View::Preview, window, cx)
                    })),
            )
            .child(
                icon_button("float-minimize", icon::MINIMIZE)
                    .tooltip("Minimize")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.shrink_float(View::Minimized, window, cx)
                    })),
            )
            .child(
                icon_button("float-maximize", size_icon)
                    .tooltip(size_tip)
                    .on_click(cx.listener(|this, _, _, cx| this.maximize_float(cx))),
            )
            .child(
                icon_button("float-close", icon::CLOSE)
                    .tooltip("Close")
                    .danger()
                    .on_click(cx.listener(|this, _, window, cx| {
                        if let Some(float) = &this.float {
                            this.end_floating(float.tabs.clone(), window, cx);
                        }
                    })),
            )
    }

    fn float_tab(&self, selector: &str, cx: &mut Context<Self>) -> AnyElement {
        let active = self
            .float
            .as_ref()
            .is_some_and(|float| float.active == selector);
        let id = SharedString::from(format!("float-tab-{selector}"));
        let session = self.snapshot.session(selector).map(|(_, session)| session);
        let badge = match session {
            Some(session) => program_badge(session, size::ICON_SMALL),
            None => glyph(icon::TERMINAL, size::ICON_SMALL, token::text_muted()),
        };
        let name = match self.rename_field(&Rename::Tab(selector.to_owned()), cx) {
            Some(field) => field.w(zpx(size::TAB)).into_any_element(),
            None => tab_label(self.float_title(selector), active, false).into_any_element(),
        };
        let light = (!active).then(|| self.light(&[selector], cx)).flatten();
        let (open, close, middle) = (
            selector.to_owned(),
            selector.to_owned(),
            selector.to_owned(),
        );
        let fill = theme::terminal_background();
        let tab = div()
            .id(id.clone())
            .group(id.clone())
            .relative()
            .flex_shrink_1()
            .h(zpx(size::HEADER - TAB_TOP))
            .max_w(zpx(size::TAB))
            .min_w(zpx(TAB_LEAST))
            .pl(zpx(space::S12))
            .pr(zpx(space::S8))
            .flex()
            .items_center()
            .gap(zpx(space::S8))
            .rounded_t(zpx(radius::MD))
            .text_size(zpx(size::SMALL))
            .when(active, |tab| connected(tab, fill))
            .when(!active, |tab| {
                tab.hover(|tab| tab.bg(token::text().opacity(0.04)))
            })
            .child(badge)
            .child(name)
            .child(lit_button(
                light,
                id.clone(),
                hover_button(
                    SharedString::from(format!("close-{id}")),
                    id,
                    icon::CLOSE,
                    active,
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.end_floating(vec![close.clone()], window, cx);
                })),
            ))
            // Middle click closes, as the close button does.
            .on_mouse_up(
                MouseButton::Middle,
                cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.end_floating(vec![middle.clone()], window, cx);
                }),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                if event.click_count() >= 2 {
                    this.rename_selector(&open, window, cx);
                } else {
                    this.show_floating(open.clone(), window, cx);
                }
            }));
        if !active {
            return tab.into_any_element();
        }
        div()
            .relative()
            .flex()
            .flex_shrink_1()
            .child(tab)
            .child(flare(true, fill))
            .child(flare(false, fill))
            .into_any_element()
    }

    /// A tab's name; its program's until a title or name is known.
    fn float_title(&self, selector: &str) -> String {
        let title = self.pane_title(selector);
        if !title.is_empty() {
            return title;
        }
        match self.snapshot.session(selector) {
            Some((_, session)) => front_program(session).to_owned(),
            None => "Terminal".to_owned(),
        }
    }

    /// Remember where a drag starts, and give the window the keyboard.
    fn grab_float(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.float_grab = Some(Grab {
            at: event.position,
            place: self.float_place(window),
        });
        self.restore_float(window, cx);
    }

    fn drag_float(
        &mut self,
        event: &DragMoveEvent<Grip>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let grip = *event.drag(cx);
        let (Some(grab), Some(float)) = (self.float_grab, &mut self.float) else {
            return;
        };
        let scale = f32::from(window.rem_size()) / theme::zoom::BASE;
        let by = event.event.position - grab.at;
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
        let screen =
            (PREVIEW * (height - size::HEADER) / width).clamp(PREVIEW_SCREEN.0, PREVIEW_SCREEN.1);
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
