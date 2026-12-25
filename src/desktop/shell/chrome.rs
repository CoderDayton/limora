//! The window's own title bar parts, drawn when the compositor leaves the
//! decorations to the app: empty parts of the top row drag the window, buttons
//! minimize, maximize and close it, and thin strips along its edges resize it.
//! On a Mac the system keeps its own buttons and edges; the top row leaves room
//! for the buttons and drags the window.
use super::Shell;
use crate::desktop::{
    platform::keys::MAC,
    ui::{
        components::{icon_button, zpx},
        theme::icon,
    },
};
use gpui::{
    AnyElement, Context, Decorations, Div, InteractiveElement, IntoElement, MouseButton,
    ParentElement, ResizeEdge, Styled, Window, div, px,
};

/// How wide the strips that grab the window's edges are, in pixels.
const EDGE: f32 = 4.;
/// How far along each side a corner grab reaches.
const CORNER: f32 = 10.;

/// Whether the app draws the window's title bar.
pub(crate) fn app_drawn(window: &Window) -> bool {
    matches!(window.window_decorations(), Decorations::Client { .. })
}

/// Make `part` drag the window, and maximize or restore it on a double click.
/// Only for parts with nothing clickable in them.
pub(crate) fn drag_region(part: Div) -> Div {
    part.on_mouse_down(MouseButton::Left, |event, window, _| {
        if !MAC && !app_drawn(window) {
            return;
        }
        match event.click_count {
            // What System Settings says a double click does.
            2 if MAC => window.titlebar_double_click(),
            2 => window.zoom_window(),
            _ => window.start_window_move(),
        }
    })
}

/// Room for the Mac's close, minimize and zoom buttons at the start of the top
/// left header. In real pixels: they don't grow with the UI zoom.
pub(crate) fn lights_room(window: &Window) -> Option<Div> {
    (MAC && !window.is_fullscreen()).then(|| drag_region(div().flex_none().h_full().w(px(60.))))
}

impl Shell {
    /// Minimize, maximize or restore, and close, at the top right; none when
    /// the system draws them.
    pub(crate) fn window_controls(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !app_drawn(window) {
            return None;
        }
        let maximized = window.is_maximized();
        let close = icon_button("window-close", icon::CLOSE)
            .tooltip("Close window")
            .danger()
            .on_click(cx.listener(|this, _, window, cx| this.close_window(window, cx)));
        let (glyph, tooltip) = if maximized {
            (icon::WINDOW_RESTORE, "Restore")
        } else {
            (icon::WINDOW_MAXIMIZE, "Maximize")
        };
        Some(
            div()
                .h_full()
                .flex()
                .items_center()
                .gap(zpx(2.))
                .ml(zpx(8.))
                .child(
                    icon_button("window-minimize", icon::MINIMIZE)
                        .tooltip("Minimize")
                        .on_click(cx.listener(|_, _, window, _| window.minimize_window())),
                )
                .child(
                    icon_button("window-maximize", glyph)
                        .tooltip(tooltip)
                        .on_click(cx.listener(|_, _, window, _| window.zoom_window())),
                )
                .child(close)
                .into_any_element(),
        )
    }

    /// Strips along the window's edges that start a resize; none while the
    /// system draws the frame or the window fills the screen.
    pub(crate) fn resize_edges(&self, window: &Window) -> Vec<AnyElement> {
        if !app_drawn(window) || window.is_maximized() || window.is_fullscreen() {
            return Vec::new();
        }
        let strip = |edge: ResizeEdge, place: fn(Div) -> Div, cursor: fn(Div) -> Div| {
            let strip = div().absolute().occlude();
            cursor(place(strip))
                .on_mouse_down(MouseButton::Left, move |_, window, _| {
                    window.start_window_resize(edge)
                })
                .into_any_element()
        };
        vec![
            strip(
                ResizeEdge::Top,
                |s| s.top_0().left(zpx(CORNER)).right(zpx(CORNER)).h(zpx(EDGE)),
                |s| s.cursor_ns_resize(),
            ),
            strip(
                ResizeEdge::Bottom,
                |s| {
                    s.bottom_0()
                        .left(zpx(CORNER))
                        .right(zpx(CORNER))
                        .h(zpx(EDGE))
                },
                |s| s.cursor_ns_resize(),
            ),
            strip(
                ResizeEdge::Left,
                |s| s.left_0().top(zpx(CORNER)).bottom(zpx(CORNER)).w(zpx(EDGE)),
                |s| s.cursor_ew_resize(),
            ),
            strip(
                ResizeEdge::Right,
                |s| {
                    s.right_0()
                        .top(zpx(CORNER))
                        .bottom(zpx(CORNER))
                        .w(zpx(EDGE))
                },
                |s| s.cursor_ew_resize(),
            ),
            strip(
                ResizeEdge::TopLeft,
                |s| s.top_0().left_0().size(zpx(CORNER)),
                |s| s.cursor_nwse_resize(),
            ),
            strip(
                ResizeEdge::TopRight,
                |s| s.top_0().right_0().size(zpx(CORNER)),
                |s| s.cursor_nesw_resize(),
            ),
            strip(
                ResizeEdge::BottomLeft,
                |s| s.bottom_0().left_0().size(zpx(CORNER)),
                |s| s.cursor_nesw_resize(),
            ),
            strip(
                ResizeEdge::BottomRight,
                |s| s.bottom_0().right_0().size(zpx(CORNER)),
                |s| s.cursor_nwse_resize(),
            ),
        ]
    }
}
