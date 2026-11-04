//! Optional native GPUI terminal, attached to the independent core.
mod input;
mod paint;

use crate::{
    core::client::Client,
    terminal::{
        Size, presentation,
        surface::{Anchor, Frame, Position, Selection, Surface},
    },
};
use anyhow::Result;
use ghostty_vt::mouse;
use gpui::{
    App, Application, Bounds, ClipboardItem, ContentMask, Context, CursorStyle,
    ElementInputHandler, EntityInputHandler, FocusHandle, FontStyle, FontWeight, Hsla,
    KeyDownEvent, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PaintQuad,
    Pixels, Point, ScrollWheelEvent, ShapedLine, StrikethroughStyle, TextRun, TitlebarOptions,
    UTF16Selection, UnderlineStyle, Window, WindowBounds, WindowOptions, canvas, div, fill, font,
    point, prelude::*, px, quad, rgb, size, transparent_black,
};
use std::{path::Path, sync::Arc, time::Duration};

const FONT_SIZE: f32 = 15.;
const LINE_HEIGHT: f32 = 23.;
const FONT: &str = "DejaVu Sans Mono";
/// Safety net for a missed wake; output itself wakes the view.
const HEARTBEAT: Duration = Duration::from_millis(500);
/// Motion reports are coalesced to the latest position within this window.
const MOTION_DELAY: Duration = Duration::from_millis(8);

struct TerminalView {
    client: Client,
    generation: u64,
    surface: Surface,
    focus: FocusHandle,
    frame: Option<Arc<Frame>>,
    bounds: Bounds<Pixels>,
    cell_width: f32,
    last_size: Option<Size>,
    was_connected: bool,
    anchors: Option<(Anchor, Anchor)>,
    selection: Option<Selection>,
    selecting: bool,
    mouse: mouse::Encoder,
    pressed: Option<mouse::Button>,
    pending_motion: Option<Vec<u8>>,
    wheel_remainder: f32,
    preedit: String,
    preedit_selection: std::ops::Range<usize>,
    error: Option<String>,
}

impl TerminalView {
    fn new(root: &Path, selector: &str, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let font_id = window.text_system().resolve_font(&font(FONT));
        let cell_width = window
            .text_system()
            .advance(font_id, px(FONT_SIZE), 'm')
            .map(|size| f32::from(size.width))
            .unwrap_or(9.);
        let focus = cx.focus_handle();
        focus.focus(window);
        let (wake, woken) = async_channel::bounded::<()>(1);
        let heartbeat = wake.clone();
        let executor = cx.background_executor().clone();
        cx.background_executor()
            .spawn(async move {
                loop {
                    executor.timer(HEARTBEAT).await;
                    if let Err(async_channel::TrySendError::Closed(_)) = heartbeat.try_send(()) {
                        break;
                    }
                }
            })
            .detach();
        cx.spawn(async move |this, cx| {
            while woken.recv().await.is_ok() {
                if this.update(cx, |this, cx| this.tick(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        Self {
            client: Client::connect_with_wake(
                root,
                selector,
                Arc::new(move || {
                    let _ = wake.try_send(());
                }),
            ),
            generation: 0,
            surface: Surface::new().expect("create render state"),
            focus,
            frame: None,
            bounds: Bounds::default(),
            cell_width,
            last_size: None,
            was_connected: false,
            anchors: None,
            selection: None,
            selecting: false,
            mouse: mouse::Encoder::new().expect("create mouse encoder"),
            pressed: None,
            pending_motion: None,
            wheel_remainder: 0.,
            preedit: String::new(),
            preedit_selection: 0..0,
            error: None,
        }
    }

    fn tick(&mut self, cx: &mut Context<Self>) {
        if self.client.poll() {
            if self.client.generation() != self.generation {
                // A new attachment may carry a new engine; row ids do not carry over.
                self.generation = self.client.generation();
                if let Err(error) = self.surface.reset() {
                    self.error = Some(format!("Render failed: {error:#}"));
                }
                self.anchors = None;
                self.selecting = false;
            }
            if self.client.connected() != self.was_connected {
                self.last_size = None;
                self.mouse.reset();
                self.pressed = None;
                self.pending_motion = None;
                self.preedit.clear();
                self.preedit_selection = 0..0;
                self.error = None;
                self.was_connected = self.client.connected();
            }
            self.capture();
            cx.notify();
        }
    }

    fn capture(&mut self) {
        if let Some(engine) = self.client.engine() {
            match self.surface.capture(engine) {
                Ok(frame) => self.frame = Some(Arc::new(frame)),
                Err(error) => self.error = Some(format!("Render failed: {error:#}")),
            }
        }
        self.relocate();
    }

    /// Re-derive the painted selection from its row anchors; drop it once off screen.
    fn relocate(&mut self) {
        let located = self
            .anchors
            .zip(self.frame.as_ref())
            .and_then(|((anchor, head), frame)| {
                Some(Selection {
                    anchor: frame.locate(anchor)?,
                    head: frame.locate(head)?,
                })
            });
        if located.is_none() {
            self.anchors = None;
            self.selecting = false;
        }
        self.selection = located;
    }

    fn anchor(&self, point: Point<Pixels>) -> Option<Anchor> {
        self.frame.as_ref()?.anchor(self.position(point))
    }

    fn fit(&mut self, bounds: Bounds<Pixels>) {
        self.bounds = bounds;
        if !self.client.connected() {
            return;
        }
        let cols = (f32::from(bounds.size.width) / self.cell_width)
            .floor()
            .clamp(1., u16::MAX as f32) as u16;
        let rows = (f32::from(bounds.size.height) / LINE_HEIGHT)
            .floor()
            .clamp(1., u16::MAX as f32) as u16;
        match Size::new(cols, rows) {
            Ok(size) if self.last_size != Some(size) => match self.client.resize(size) {
                Ok(()) => self.last_size = Some(size),
                Err(error) => self.error = Some(error.to_string()),
            },
            Err(error) => self.error = Some(error.to_string()),
            _ => {}
        }
    }

    fn send(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        self.flush_motion(cx);
        self.deliver(bytes, cx);
    }

    fn flush_motion(&mut self, cx: &mut Context<Self>) {
        if let Some(bytes) = self.pending_motion.take() {
            self.deliver(bytes, cx);
        }
    }

    fn deliver(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        if !self.client.connected() {
            self.error = Some("Input disabled while disconnected".into());
        } else if let Err(error) = self.client.input(bytes) {
            self.error = Some(error.to_string());
        } else {
            self.error = None;
            self.anchors = None;
            if let Some(engine) = self.client.engine_mut() {
                engine.follow_output();
            }
            self.capture();
        }
        cx.notify();
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        if let (Some(frame), Some(selection)) = (&self.frame, self.selection) {
            let text = frame.selected_text(selection);
            if !text.is_empty() {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
            }
        }
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text())
            && let Some(engine) = self.client.engine()
        {
            match presentation::encode_paste(engine, &text) {
                Ok(bytes) => self.send(bytes, cx),
                Err(error) => {
                    self.error = Some(error.to_string());
                    cx.notify();
                }
            }
        }
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        if let Some(engine) = self.client.engine_mut() {
            engine.follow_output();
        }
        self.capture();
        cx.notify();
    }

    fn position(&self, point: Point<Pixels>) -> Position {
        let rows = self.frame.as_ref().map_or(1, |frame| frame.cells.len());
        let col = (f32::from(point.x - self.bounds.left()) / self.cell_width)
            .floor()
            .max(0.) as usize;
        let row = (f32::from(point.y - self.bounds.top()) / LINE_HEIGHT)
            .floor()
            .max(0.) as usize;
        let row = row.min(rows.saturating_sub(1));
        let cols = self
            .frame
            .as_ref()
            .and_then(|frame| frame.cells.get(row))
            .map_or(1, |line| line.len());
        Position {
            row,
            col: col.min(cols.saturating_sub(1)),
        }
    }

    fn report_mouse(
        &mut self,
        action: mouse::Action,
        button: Option<mouse::Button>,
        position: Point<Pixels>,
        modifiers: Modifiers,
        cx: &mut Context<Self>,
    ) {
        if let Some(bytes) = self.encode_mouse(action, button, position, modifiers, cx) {
            self.send(bytes, cx);
        }
    }

    fn encode_mouse(
        &mut self,
        action: mouse::Action,
        button: Option<mouse::Button>,
        position: Point<Pixels>,
        modifiers: Modifiers,
        cx: &mut Context<Self>,
    ) -> Option<Vec<u8>> {
        let engine = self.client.engine()?;
        let mut event = mouse::Event::new().ok()?;
        // The encoder takes integer cell sizes; scale x so columns match the painted grid.
        let cell_width = self.cell_width.round().max(1.);
        let scale = cell_width / self.cell_width;
        let mut mods = ghostty_vt::key::Mods::empty();
        if modifiers.shift {
            mods |= ghostty_vt::key::Mods::SHIFT;
        }
        if modifiers.control {
            mods |= ghostty_vt::key::Mods::CTRL;
        }
        if modifiers.alt {
            mods |= ghostty_vt::key::Mods::ALT;
        }
        event
            .set_action(action)
            .set_button(button)
            .set_mods(mods)
            .set_position(mouse::Position {
                x: (f32::from(position.x - self.bounds.left()) * scale).max(0.),
                y: f32::from(position.y - self.bounds.top()).max(0.),
            });
        let geometry = mouse::EncoderSize {
            screen_width: (f32::from(self.bounds.size.width) * scale).round().max(1.) as u32,
            screen_height: f32::from(self.bounds.size.height).round().max(1.) as u32,
            cell_width: cell_width as u32,
            cell_height: LINE_HEIGHT as u32,
            padding_top: 0,
            padding_bottom: 0,
            padding_left: 0,
            padding_right: 0,
        };
        match engine.encode_mouse(&mut self.mouse, &event, geometry, self.pressed.is_some()) {
            Ok(bytes) if !bytes.is_empty() => Some(bytes),
            Err(error) => {
                self.error = Some(error.to_string());
                cx.notify();
                None
            }
            _ => None,
        }
    }

    fn tracking(&self) -> bool {
        self.client.connected()
            && self
                .client
                .engine()
                .is_some_and(|engine| engine.mouse_tracking().unwrap_or(false))
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window);
        if self.tracking() && !event.modifiers.shift {
            let button = mouse_button(event.button);
            self.pressed = button;
            self.report_mouse(
                mouse::Action::Press,
                button,
                event.position,
                event.modifiers,
                cx,
            );
        } else if event.button == MouseButton::Left
            && let Some(anchor) = self.anchor(event.position)
        {
            self.anchors = Some((anchor, anchor));
            self.relocate();
            self.selecting = self.anchors.is_some();
            cx.notify();
        }
    }

    fn mouse_up(&mut self, event: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.selecting {
            self.selecting = false;
            return;
        }
        if self.tracking() && self.pressed.is_some() {
            self.report_mouse(
                mouse::Action::Release,
                mouse_button(event.button),
                event.position,
                event.modifiers,
                cx,
            );
        }
        self.pressed = None;
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.selecting {
            if let (Some((anchor, _)), Some(head)) = (self.anchors, self.anchor(event.position)) {
                self.anchors = Some((anchor, head));
                self.relocate();
            }
            cx.notify();
        } else if self.tracking()
            && let Some(bytes) = self.encode_mouse(
                mouse::Action::Motion,
                self.pressed,
                event.position,
                event.modifiers,
                cx,
            )
        {
            // Keep only the latest position; one report per window, not per event.
            if self.pending_motion.replace(bytes).is_none() {
                cx.spawn(async |this, cx| {
                    cx.background_executor().timer(MOTION_DELAY).await;
                    let _ = this.update(cx, |this, cx| this.flush_motion(cx));
                })
                .detach();
            }
        }
    }

    fn wheel(&mut self, event: &ScrollWheelEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.wheel_remainder -= f32::from(event.delta.pixel_delta(px(LINE_HEIGHT)).y) / LINE_HEIGHT;
        let rows = self.wheel_remainder.trunc() as isize;
        self.wheel_remainder -= rows as f32;
        if rows == 0 {
            return;
        }
        if self.tracking() && !event.modifiers.shift {
            let button = if rows < 0 {
                mouse::Button::Four
            } else {
                mouse::Button::Five
            };
            // One request for the whole gesture keeps the control queue free for keys.
            let mut bytes = Vec::new();
            for _ in 0..rows.unsigned_abs().min(12) {
                if let Some(report) = self.encode_mouse(
                    mouse::Action::Press,
                    Some(button),
                    event.position,
                    event.modifiers,
                    cx,
                ) {
                    bytes.extend(report);
                }
            }
            if !bytes.is_empty() {
                self.send(bytes, cx);
            }
        } else {
            if let Some(engine) = self.client.engine_mut() {
                engine.scroll_view(rows);
            }
            self.capture();
            cx.notify();
        }
    }
}

fn mouse_button(button: MouseButton) -> Option<mouse::Button> {
    match button {
        MouseButton::Left => Some(mouse::Button::Left),
        MouseButton::Right => Some(mouse::Button::Right),
        MouseButton::Middle => Some(mouse::Button::Middle),
        _ => None,
    }
}

fn button(
    label: &'static str,
    action: impl Fn(&mut TerminalView, &mut Window, &mut Context<TerminalView>) + 'static,
    cx: &Context<TerminalView>,
) -> impl IntoElement {
    div()
        .id(label)
        .px_3()
        .py_1()
        .rounded_md()
        .cursor_pointer()
        .text_size(px(12.))
        .text_color(rgb(0xa8b4c7))
        .hover(|style| style.bg(rgb(0x263244)).text_color(rgb(0xe5ecf6)))
        .child(label)
        .on_click(cx.listener(move |view, _, window, cx| action(view, window, cx)))
}

impl Render for TerminalView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let prepaint = cx.entity();
        let painter = cx.entity();
        let notice = self
            .error
            .as_deref()
            .unwrap_or(self.client.notice())
            .to_owned();
        let grid = self
            .client
            .engine()
            .and_then(|engine| engine.size().ok())
            .map(|size| format!("{} × {}", size.cols, size.rows))
            .unwrap_or_default();
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(0x101722))
            .text_color(rgb(0xdbe4f1))
            .font_family(FONT)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
            .child(
                div()
                    .h(px(54.))
                    .flex_none()
                    .px_5()
                    .flex()
                    .items_center()
                    .justify_between()
                    .border_b_1()
                    .border_color(rgb(0x243044))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(
                                div()
                                    .size(px(26.))
                                    .rounded_md()
                                    .bg(rgb(0x8be0b1))
                                    .text_color(rgb(0x12231c))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child("L"),
                            )
                            .child(div().text_size(px(16.)).child("limora"))
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(0x8493a8))
                                    .child("/  Terminal"),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_1()
                            .child(button("Copy", |view, _, cx| view.copy(cx), cx))
                            .child(button("Paste", |view, _, cx| view.paste(cx), cx))
                            .child(button("Follow", |view, _, cx| view.follow(cx), cx))
                            .child(button("Detach", |_, window, _| window.remove_window(), cx)),
                    ),
            )
            .child(
                div()
                    .id("terminal")
                    .flex_1()
                    .min_h_0()
                    .p_4()
                    .overflow_hidden()
                    .bg(rgb(0x0c1119))
                    .cursor(CursorStyle::IBeam)
                    .on_any_mouse_down(cx.listener(Self::mouse_down))
                    .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
                    .on_mouse_up(MouseButton::Middle, cx.listener(Self::mouse_up))
                    .on_mouse_up(MouseButton::Right, cx.listener(Self::mouse_up))
                    .on_mouse_up_out(MouseButton::Left, cx.listener(Self::mouse_up))
                    .on_mouse_up_out(MouseButton::Middle, cx.listener(Self::mouse_up))
                    .on_mouse_up_out(MouseButton::Right, cx.listener(Self::mouse_up))
                    .on_mouse_move(cx.listener(Self::mouse_move))
                    .on_scroll_wheel(cx.listener(Self::wheel))
                    .child(
                        canvas(
                            move |bounds, window, cx| {
                                prepaint.update(cx, |view, _| view.fit(bounds));
                                paint::prepare(prepaint.read(cx), window)
                            },
                            move |bounds, prepared, window, cx| {
                                let view = painter.read(cx);
                                window.handle_input(
                                    &view.focus,
                                    ElementInputHandler::new(bounds, painter.clone()),
                                    cx,
                                );
                                paint::draw(bounds, prepared, window, cx);
                            },
                        )
                        .size_full(),
                    ),
            )
            .child(
                div()
                    .h(px(34.))
                    .flex_none()
                    .px_5()
                    .border_t_1()
                    .border_color(rgb(0x243044))
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_size(px(11.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().size(px(6.)).rounded_full().bg(
                                if self.client.connected() {
                                    rgb(0x8be0b1)
                                } else {
                                    rgb(0xd7ad70)
                                },
                            ))
                            .child(notice),
                    )
                    .child(
                        div()
                            .text_color(rgb(0x8493a8))
                            .child(format!("{grid}   ·   Ctrl+Shift+C / V")),
                    ),
            )
    }
}

pub fn run(root: &Path, selector: &str) -> Result<()> {
    let root = root.canonicalize()?;
    let selector = selector.to_owned();
    let failure = std::rc::Rc::new(std::cell::RefCell::new(None));
    let failed = failure.clone();
    Application::new().run(move |cx| {
        let bounds = Bounds::centered(None, size(px(1060.), px(720.)), cx);
        if let Err(error) = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("Limora · Terminal".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            |window, cx| cx.new(|cx| TerminalView::new(&root, &selector, window, cx)),
        ) {
            *failed.borrow_mut() = Some(error);
            cx.quit();
        }
        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() {
                // X11 runs close callbacks while its client state is borrowed;
                // quitting inline re-borrows it and panics. Quit on the next turn.
                cx.spawn(async |cx| {
                    let _ = cx.update(|cx| cx.quit());
                })
                .detach();
            }
        })
        .detach();
        cx.activate(true);
    });
    if let Some(error) = failure.borrow_mut().take() {
        return Err(error);
    }
    Ok(())
}
