pub(crate) mod card;
mod context_menu;
mod find;
mod glyphs;
pub(crate) mod images;
pub(crate) mod input;
mod link_input;
pub(crate) mod links;
mod paint;
pub(crate) mod preview;
mod smooth;
mod words;

use crate::desktop::{bench, files, settings, ui::theme};
use crate::{
    client::{Client, Mirror, Phase},
    terminal::{
        Effect, Size, presentation,
        surface::{Anchor, Cell, Frame, Position, Selection},
    },
};
use anyhow::Result;
use ghostty_vt::mouse;
use gpui::{
    App, Bounds, ClipboardItem, ContentMask, Context, CursorStyle, ElementInputHandler,
    EntityInputHandler, FocusHandle, FontStyle, FontWeight, Hsla, KeyDownEvent, Modifiers,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PaintQuad, Pixels, Point,
    ScrollEvent, ShapedLine, StrikethroughStyle, TextRun, UTF16Selection, UnderlineStyle, Window,
    canvas, div, fill, font, point, prelude::*, px, quad, rgb, size, transparent_black,
};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

/// Safety net for a missed wake; output itself wakes the view.
const HEARTBEAT: Duration = Duration::from_millis(500);
/// Motion reports are coalesced to the latest position within this window.
const MOTION_DELAY: Duration = Duration::from_millis(8);
/// How long a blinking cursor stays shown, then hidden.
const BLINK: Duration = Duration::from_millis(530);
/// A grid size must hold this long before the shell sees it. Shells redraw
/// their prompt for the size they were told, so a redraw that lands after a
/// newer resize leaves stray lines behind.
const RESIZE_SETTLE: Duration = Duration::from_millis(100);
/// A session first shown at another width stays hidden until its output has
/// been quiet this long after the resize, or for at most `REVEAL_MAX`.
const REVEAL_QUIET: Duration = Duration::from_millis(40);
const REVEAL_MAX: Duration = Duration::from_millis(400);
const REVEAL_POLL: Duration = Duration::from_millis(10);
/// How long the scrollbar set to show on scroll stays after the view moves.
const SCROLLBAR_SHOWN: Duration = Duration::from_millis(1000);
const SCROLLBAR_WIDTH: f32 = 6.;
const SCROLLBAR_MIN: f32 = 24.;

pub(crate) struct TerminalView {
    client: Client,
    generation: u64,
    /// The view's [`source`](crate::terminal::client::View) as last seen.
    source: u64,
    pub(crate) focus: FocusHandle,
    pub(crate) frame: Option<Arc<Frame>>,
    /// The lean and the line above published with `frame`.
    lean: f64,
    above: Option<Arc<Vec<Cell>>>,
    pub(crate) bounds: Bounds<Pixels>,
    cell_width: f32,
    pub(crate) font_size: f32,
    pub(crate) line_height: f32,
    /// Family, weights, spacing and ligatures from the settings.
    text: settings::TerminalFont,
    last_size: Option<Size>,
    pending_size: Option<Size>,
    /// The pane's grid, kept while hidden so a reconnect resizes to it.
    target: Option<Size>,
    revealed: bool,
    revealing: bool,
    /// Counts output wakes, to tell when the shell has finished redrawing.
    outputs: u64,
    was_connected: bool,
    /// The mirror's last error, as last shown.
    fault: Option<String>,
    anchors: Option<(Anchor, Anchor)>,
    selection: Option<Selection>,
    /// Row paint kept across frames; see [`paint::RowCache`].
    rows: paint::RowCache,
    selecting: bool,
    /// Where the left button went down; a selection starts only once the
    /// pointer leaves that cell, so a plain click selects nothing.
    press: Option<Anchor>,
    pressed: Option<mouse::Button>,
    /// In the floating space a plain drag moves the window, and Shift
    /// selects.
    pub(crate) floating: bool,
    /// A press that may become such a drag, until the button is let go.
    held: Option<Held>,
    pending_motion: Option<Report>,
    wheel_remainder: f32,
    glide: smooth::Glide,
    /// When the view last scrolled through history, and the repaint that
    /// hides the scrollbar after.
    scrolled: Option<Instant>,
    scrollbar_fade: Option<gpui::Task<()>>,
    /// Whether a blinking cursor is in its shown half.
    blink_shown: bool,
    /// The blink timer; runs only while this pane is focused with blink on.
    blinker: Option<gpui::Task<()>>,
    /// The link under the pointer and where the pointer was.
    hover: Option<(links::Hovered, Point<Pixels>)>,
    /// A clicked link's actions, open at the click.
    link_menu: Option<(links::Hovered, Point<Pixels>)>,
    /// Where the right-click menu is open.
    context_menu: Option<Point<Pixels>>,
    /// Counts menu openings; a fresh id replays the opening animation.
    menu_opens: usize,
    /// The link a plain left press went down on.
    link_press: Option<links::Hovered>,
    /// The session's folder, for relative paths when the shell reports none.
    cwd: Option<PathBuf>,
    /// The session's own process, whose terminal may have Claude Code in front.
    pid: Option<u32>,
    pasted: Option<(PastedKey, Option<PathBuf>)>,
    /// The link answer for the last cell under the pointer, and the links
    /// of its line; cleared with each new frame.
    link_cell: Option<((usize, usize), Option<links::Hovered>)>,
    link_line: Option<links::Line>,
    /// The cell size last sent to the session; cleared by a new attachment.
    sent_cell: Option<(u16, u16)>,
    images: images::Images,
    preedit: String,
    preedit_selection: std::ops::Range<usize>,
    error: Option<String>,
    find: find::FindBar,
}

/// Claude's process and its record's time, which the pasted images folder
/// is kept against.
type PastedKey = (u32, Option<std::time::SystemTime>);

/// One cell: the font's advance plus the letter spacing setting.
fn cell_width(window: &Window, text: &settings::TerminalFont) -> f32 {
    let font_id = window.text_system().resolve_font(&text.font());
    let advance = window
        .text_system()
        .advance(font_id, px(text.size), 'm')
        .map(|size| f32::from(size.width))
        .unwrap_or(9.);
    (advance + text.spacing).max(1.)
}

impl TerminalView {
    /// Colors, scrollback length, bright bold and images, which live in the
    /// engine and the surface rather than in painting. The mirror applies
    /// them now and to every new attachment.
    pub(crate) fn apply_screen_settings(&self) {
        let (colors, ground) = (theme::terminal_colors(), theme::ground());
        let (bold_bright, scrollback, images) = (
            self.text.bold_bright,
            self.text.scrollback,
            self.text.images,
        );
        self.client.setup(move |mirror| {
            mirror.set_images(images);
            // Refused only while disconnected; the next attachment asks again.
            let _ = mirror.ground(ground);
            let result = mirror
                .surface()
                .set_bold_bright(bold_bright)
                .and_then(|()| mirror.set_colors(&colors))
                .and_then(|()| match mirror.engine_mut() {
                    Some(engine) => engine.set_scrollback_lines(Some(scrollback)),
                    None => Ok(()),
                });
            if let Err(error) = result {
                mirror.report(Some(format!("Settings not applied: {error:#}")));
            }
        });
    }

    /// Apply the terminal font settings; the grid follows on the next layout.
    pub(crate) fn set_font(
        &mut self,
        settings: &settings::Settings,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let text = settings.terminal_font();
        if text == self.text {
            return;
        }
        self.font_size = text.size;
        self.line_height = text.line_height;
        self.cell_width = cell_width(window, &text);
        self.text = text;
        self.apply_screen_settings();
        self.sync_blink(window, cx);
        cx.notify();
    }

    /// Start the blink timer when this pane is focused with blink on, and
    /// stop it, cursor shown, otherwise.
    fn sync_blink(&mut self, window: &Window, cx: &mut Context<Self>) {
        if !(self.text.blink && self.focused(window)) {
            self.blinker = None;
            self.blink_shown = true;
            return;
        }
        if self.blinker.is_some() {
            return;
        }
        self.blinker = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(BLINK).await;
                let alive = this.update(cx, |this, cx| {
                    this.blink_shown = !this.blink_shown;
                    cx.notify();
                });
                if alive.is_err() {
                    break;
                }
            }
        }));
    }

    pub(crate) fn new(
        root: &Path,
        selector: &str,
        settings: &settings::Settings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let text = settings.terminal_font();
        let cell_width = cell_width(window, &text);
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        // The cursor fills or hollows as focus comes and goes, and only the
        // focused pane runs a blink timer.
        cx.on_focus(&focus, window, |this, window, cx| {
            this.sync_blink(window, cx);
            cx.notify();
        })
        .detach();
        cx.on_blur(&focus, window, |this, window, cx| {
            this.sync_blink(window, cx);
            cx.notify();
        })
        .detach();
        // Focus was taken above, before the listeners existed.
        cx.defer_in(window, |this, window, cx| this.sync_blink(window, cx));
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
        let find = find::FindBar::new(window, cx);
        let this = Self {
            client: Client::connect_with_wake(
                root,
                selector,
                Arc::new(move || {
                    let _ = wake.try_send(());
                }),
            ),
            generation: 0,
            source: 0,
            focus,
            frame: None,
            lean: 0.,
            above: None,
            bounds: Bounds::default(),
            cell_width,
            font_size: text.size,
            line_height: text.line_height,
            text,
            last_size: None,
            pending_size: None,
            target: None,
            revealed: false,
            revealing: false,
            outputs: 0,
            was_connected: false,
            fault: None,
            anchors: None,
            selection: None,
            rows: paint::RowCache::default(),
            selecting: false,
            press: None,
            pressed: None,
            floating: false,
            held: None,
            pending_motion: None,
            wheel_remainder: 0.,
            glide: smooth::Glide::default(),
            scrolled: None,
            scrollbar_fade: None,
            blink_shown: true,
            blinker: None,
            hover: None,
            link_menu: None,
            context_menu: None,
            menu_opens: 0,
            link_press: None,
            cwd: None,
            pid: None,
            pasted: None,
            sent_cell: None,
            link_cell: None,
            link_line: None,
            images: images::Images::default(),
            preedit: String::new(),
            preedit_selection: 0..0,
            error: None,
            find,
        };
        this.apply_screen_settings();
        this
    }

    /// Take the mirror's newest view: its frame, images, effects and state.
    /// Nothing here parses output or waits on the engine.
    fn tick(&mut self, cx: &mut Context<Self>) {
        if self.client.poll() {
            self.outputs += 1;
            self.carry_out(cx);
            if self.client.generation() != self.generation {
                // A new attachment may carry a new engine; row ids do not carry over.
                self.generation = self.client.generation();
                self.sent_cell = None;
                self.anchors = None;
                self.selecting = false;
            }
            if self.client.connected() != self.was_connected {
                self.last_size = None;
                self.client.run(|mirror| mirror.mouse().reset());
                self.pressed = None;
                self.pending_motion = None;
                self.preedit.clear();
                self.preedit_selection = 0..0;
                self.error = None;
                self.was_connected = self.client.connected();
                if let Some(target) = self.target {
                    self.resize(target);
                }
            }
            let view = self.client.view();
            if view.source != self.source {
                // Older rows, or the live ones again: other row ids.
                self.source = view.source;
                self.anchors = None;
                self.selecting = false;
            }
            let (frame, fault, placements) = (
                view.frame.clone(),
                view.fault.clone(),
                Arc::clone(&view.placements),
            );
            (self.lean, self.above) = (view.lean, view.above.clone());
            if fault != self.fault {
                self.error = fault.clone();
                self.fault = fault;
            }
            if self.text.images {
                let cell = (self.cell_width, self.line_height);
                self.images
                    .update(&placements, cell, self.sent_cell.unwrap_or((0, 0)));
            } else {
                self.images.clear();
            }
            let same = match (&self.frame, &frame) {
                (Some(old), Some(new)) => Arc::ptr_eq(old, new),
                (None, None) => true,
                _ => false,
            };
            if !same {
                self.frame = frame;
                self.forget_links();
            }
            self.relocate();
            cx.notify();
        }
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
        if located.is_none() && self.anchors.take().is_some() {
            self.selecting = false;
        }
        self.selection = located;
    }

    fn anchor(&self, point: Point<Pixels>) -> Option<Anchor> {
        self.frame.as_ref()?.anchor(self.position(point))
    }

    fn fit(&mut self, bounds: Bounds<Pixels>, cx: &mut Context<Self>) {
        self.bounds = bounds;
        if !self.client.connected() {
            return;
        }
        self.share_cell_size();
        let cols = (f32::from(bounds.size.width) / self.cell_width)
            .floor()
            .clamp(1., u16::MAX as f32) as u16;
        let rows = (f32::from(bounds.size.height) / self.line_height)
            .floor()
            .clamp(1., u16::MAX as f32) as u16;
        let size = match Size::new(cols, rows) {
            Ok(size) => size,
            Err(error) => {
                self.error = Some(error.to_string());
                return;
            }
        };
        self.target = Some(size);
        if self.last_size.is_none() {
            let current = self.client.view().size;
            self.resize(size);
            if self.revealed || current == Some(size) {
                self.revealed = true;
            } else {
                self.reveal_when_settled(size, cx);
            }
            return;
        }
        if self.last_size == Some(size) {
            self.pending_size = None;
        } else if self.pending_size != Some(size) {
            self.pending_size = Some(size);
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(RESIZE_SETTLE).await;
                this.update(cx, |this, _| {
                    if this.pending_size == Some(size) {
                        this.resize(size);
                    }
                })
            })
            .detach();
        }
    }

    /// Show a session first opened at another width once its shell has
    /// redrawn, so its old layout never flashes.
    fn reveal_when_settled(&mut self, size: Size, cx: &mut Context<Self>) {
        if self.revealing {
            return;
        }
        self.revealing = true;
        cx.spawn(async move |this, cx| {
            let started = Instant::now();
            let (mut seen, mut changed) = (None, started);
            loop {
                cx.background_executor().timer(REVEAL_POLL).await;
                let Ok((resized, outputs)) = this.update(cx, |this, _| {
                    (this.client.view().size == Some(size), this.outputs)
                }) else {
                    return;
                };
                if seen != Some(outputs) {
                    (seen, changed) = (Some(outputs), Instant::now());
                }
                if (resized && changed.elapsed() >= REVEAL_QUIET) || started.elapsed() >= REVEAL_MAX
                {
                    break;
                }
            }
            let _ = this.update(cx, |this, cx| {
                this.revealed = true;
                this.revealing = false;
                cx.notify();
            });
        })
        .detach();
    }

    /// Keep a hidden pane at the visible pane's grid.
    pub(crate) fn match_size(&mut self, size: Size) {
        self.target = Some(size);
        self.resize(size);
    }

    pub(crate) fn size(&self) -> Option<Size> {
        self.last_size
    }

    pub(crate) fn revealed(&self) -> bool {
        self.revealed
    }

    /// Tell the session a cell's size in pixels once per attachment and
    /// font, for Kitty images.
    fn share_cell_size(&mut self) {
        let cell = (
            self.cell_width.round() as u16,
            self.line_height.round() as u16,
        );
        if self.sent_cell != Some(cell) && self.client.cell_size(cell.0, cell.1).is_ok() {
            self.sent_cell = Some(cell);
        }
    }

    fn resize(&mut self, size: Size) {
        self.pending_size = None;
        if !self.client.connected() || self.last_size == Some(size) {
            return;
        }
        match self.client.resize(size) {
            Ok(()) => self.last_size = Some(size),
            Err(error) => self.error = Some(error.to_string()),
        }
    }

    fn send(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        self.send_with(move |_| Ok(bytes), cx);
    }

    pub(crate) fn press_enter(&mut self) {
        let _ = self.client.attempt(|mirror| mirror.send(b"\r".to_vec()));
    }

    /// Send the latest pointer motion. It neither clears the selection nor
    /// shows the cursor, as typing does.
    fn flush_motion(&mut self) {
        if let Some(report) = self.pending_motion.take() {
            let _ = self.client.attempt(move |mirror| {
                let bytes = report.encode(mirror, 1)?;
                mirror.send(bytes)
            });
        }
    }

    /// Act on what new output asked of the window: bells, clipboard writes
    /// and notifications.
    fn carry_out(&mut self, cx: &mut Context<Self>) {
        for effect in self.client.take_effects() {
            match effect {
                Effect::Bell => cx.emit(PaneCommand::Bell),
                Effect::Clipboard { text, primary } if self.text.osc52 => {
                    let item = ClipboardItem::new_string(text);
                    if primary {
                        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
                        cx.write_to_primary(item);
                    } else {
                        cx.write_to_clipboard(item);
                    }
                }
                Effect::Clipboard { .. } => {}
                // An agent's own notices come from its status, not here.
                Effect::Notify { title, body } => {
                    if self.agent_status().iter().next().is_none() {
                        let title = if title.is_empty() {
                            "Limora".into()
                        } else {
                            title
                        };
                        cx.emit(ProgramNotice { title, body });
                    }
                }
            }
        }
    }

    /// Send what `encode` makes of the engine's modes. It runs on the
    /// mirror, in the order typed, so this thread never touches the engine.
    fn send_with(
        &mut self,
        encode: impl FnOnce(&mut Mirror) -> Result<Vec<u8>> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        self.flush_motion();
        let queued = self.client.attempt(move |mirror| {
            let bytes = encode(mirror)?;
            mirror.send(bytes)
        });
        match queued {
            Err(_) => self.error = Some("Input disabled while disconnected".into()),
            Ok(()) => {
                self.error = None;
                self.anchors = None;
                self.glide.stop();
                // Typing shows the cursor again.
                self.blink_shown = true;
            }
        }
        cx.notify();
    }

    /// The selected text, without the indent every line shares when the
    /// setting asks for that.
    fn selected_text(&self) -> Option<String> {
        let (frame, selection) = (self.frame.as_ref()?, self.selection?);
        let text = frame.selected_text(selection);
        let text = if self.text.trim_gutter {
            trim_gutter(&text)
        } else {
            text
        };
        (!text.is_empty()).then_some(text)
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = self.selected_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.paste_text(&text, cx);
        }
    }

    /// Paste the primary selection, as a middle click does on Linux.
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    fn paste_primary(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_primary().and_then(|item| item.text()) {
            self.paste_text(&text, cx);
        }
    }

    /// Type dropped paths at the prompt, as a paste, and take focus.
    fn drop_paths(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.paste_text(&text, cx);
        window.focus(&self.focus, cx);
        cx.emit(PaneCommand::Activate);
    }

    fn paste_text(&mut self, text: &str, cx: &mut Context<Self>) {
        let text = text.to_owned();
        self.send_with(
            move |mirror| match mirror.engine() {
                Some(engine) => presentation::encode_paste(engine, &text),
                None => Ok(Vec::new()),
            },
            cx,
        );
    }

    fn position(&self, point: Point<Pixels>) -> Position {
        let rows = self.frame.as_ref().map_or(1, |frame| frame.cells.len());
        let col = (f32::from(point.x - self.bounds.left()) / self.cell_width)
            .floor()
            .max(0.) as usize;
        let row = (f32::from(point.y - self.bounds.top() - self.shift()) / self.line_height)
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
        let report = self.mouse_report(action, button, position, modifiers);
        self.send_with(move |mirror| report.encode(mirror, 1), cx);
    }

    /// A pointer event as plain data; the mirror encodes it.
    fn mouse_report(
        &self,
        action: mouse::Action,
        button: Option<mouse::Button>,
        position: Point<Pixels>,
        modifiers: Modifiers,
    ) -> Report {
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
        let geometry = mouse::EncoderSize {
            screen_width: (f32::from(self.bounds.size.width) * scale).round().max(1.) as u32,
            screen_height: f32::from(self.bounds.size.height).round().max(1.) as u32,
            cell_width: cell_width as u32,
            cell_height: self.line_height as u32,
            padding_top: 0,
            padding_bottom: 0,
            padding_left: 0,
            padding_right: 0,
        };
        Report {
            action,
            button,
            mods,
            x: (f32::from(position.x - self.bounds.left()) * scale).max(0.),
            y: f32::from(position.y - self.bounds.top()).max(0.),
            geometry,
            pressed: self.pressed.is_some(),
        }
    }

    fn tracking(&self) -> bool {
        self.text.mouse_capture && self.client.connected() && self.client.view().mouse_tracking
    }

    /// Whether the wheel sends arrow keys, for pagers such as `less`.
    fn wheel_arrows(&self) -> bool {
        self.text.alternate_scroll && self.client.connected() && self.client.view().alternate_scroll
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        cx.emit(PaneCommand::Activate);
        // Map the press against what is on screen now, not the last paint.
        self.tick(cx);
        self.context_menu = None;
        if self.press_link(event, cx) {
            return;
        }
        // Right-click is Limora's, even over a program that takes the mouse.
        if event.button == MouseButton::Right {
            self.right_click(event, cx);
        } else if self.floating && event.button == MouseButton::Left && !event.modifiers.shift {
            self.held = Some(Held {
                at: event.position,
                modifiers: event.modifiers,
                moved: false,
            });
            if self.anchors.take().is_some() {
                self.relocate();
                cx.notify();
            }
            cx.emit(PaneCommand::Grab);
        } else if self.tracking() && !event.modifiers.shift {
            let button = mouse_button(event.button);
            self.pressed = button;
            self.report_mouse(
                mouse::Action::Press,
                button,
                event.position,
                event.modifiers,
                cx,
            );
        } else if event.button == MouseButton::Middle {
            #[cfg(any(target_os = "linux", target_os = "freebsd"))]
            self.paste_primary(cx);
        } else if event.button == MouseButton::Left
            && let Some(anchor) = self.anchor(event.position)
        {
            // A double-click selects a word, a triple-click its line.
            let span = self
                .frame
                .as_ref()
                .filter(|_| event.click_count >= 2)
                .and_then(|frame| {
                    let at = self.position(event.position);
                    let (start, end) = if event.click_count == 2 {
                        words::word(frame, at, &self.text.word_separators)
                    } else {
                        words::line(frame, at)
                    };
                    Some((frame.anchor(start)?, frame.anchor(end)?))
                });
            // Otherwise a click clears any selection; dragging starts a new one.
            self.anchors = span;
            self.press = span.is_none().then_some(anchor);
            self.relocate();
            self.selecting = true;
            cx.notify();
        }
    }

    /// A press let go: a click for the program or a link, unless it moved
    /// the window.
    fn let_go(&mut self, held: Held, event: &MouseUpEvent, cx: &mut Context<Self>) {
        if held.moved || dragged(held.at, event.position) {
            self.link_press = None;
        } else if self.tracking() {
            let button = mouse_button(MouseButton::Left);
            self.pressed = button;
            self.report_mouse(mouse::Action::Press, button, held.at, held.modifiers, cx);
            self.report_mouse(
                mouse::Action::Release,
                button,
                event.position,
                event.modifiers,
                cx,
            );
            self.pressed = None;
        } else {
            self.release_link(event.position, cx);
        }
    }

    fn mouse_up(&mut self, event: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if event.button == MouseButton::Left
            && let Some(held) = self.held.take()
        {
            self.let_go(held, event, cx);
            return;
        }
        if self.selecting {
            self.selecting = false;
            self.press = None;
            // A selection is the primary selection, as Linux apps expect.
            #[cfg(any(target_os = "linux", target_os = "freebsd"))]
            if let Some(text) = self.selected_text() {
                cx.write_to_primary(ClipboardItem::new_string(text));
            }
            if self.text.copy_on_select {
                self.copy(cx);
            }
            self.release_link(event.position, cx);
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
        if let Some(held) = &mut self.held {
            held.moved |= dragged(held.at, event.position);
            return;
        }
        if self.selecting {
            self.tick(cx);
            if let (Some(from), Some(head)) = (self.press, self.anchor(event.position))
                && (self.anchors.is_some() || head != from)
            {
                self.anchors = Some((from, head));
                self.relocate();
            }
            cx.notify();
            return;
        }
        self.hover_link(event.position, event.modifiers, cx);
        if self.tracking() && {
            let report = self.mouse_report(
                mouse::Action::Motion,
                self.pressed,
                event.position,
                event.modifiers,
            );
            // Keep only the latest position; one report per window, not per event.
            self.pending_motion.replace(report).is_none()
        } {
            cx.spawn(async |this, cx| {
                cx.background_executor().timer(MOTION_DELAY).await;
                let _ = this.update(cx, |this, _| this.flush_motion());
            })
            .detach();
        }
    }

    fn wheel(&mut self, event: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        // Shift always scrolls the strip of panes. Otherwise the terminal
        // takes the wheel only while it has somewhere to scroll to (or a
        // program asked for it); with nothing to move, the strip gets it.
        if event.modifiers.shift {
            return;
        }
        // Both go: a menu left open would point at text that scrolled away.
        if self.hover.take().is_some()
            | self.link_menu.take().is_some()
            | self.context_menu.take().is_some()
        {
            cx.notify();
        }
        let dy = f32::from(event.delta.pixel_delta(px(self.line_height)).y);
        let (up, down) = self.client.view().scroll;
        let arrows = self.wheel_arrows();
        let takes = dy != 0. && (arrows || self.tracking() || if dy < 0. { down } else { up });
        if !takes {
            return;
        }
        cx.stop_propagation();
        // Wheel notches move the chosen rows each; touchpads move by pixels.
        let moved = match event.delta {
            gpui::ScrollDelta::Lines(lines) => {
                let speed = if event.modifiers.alt {
                    self.text.scroll_fast
                } else {
                    self.text.scroll_speed
                };
                lines.y * speed
            }
            delta => f32::from(delta.pixel_delta(px(self.line_height)).y) / self.line_height,
        };
        if self.text.smooth_scroll && !arrows && !self.tracking() {
            let notch = matches!(event.delta, gpui::ScrollDelta::Lines(_));
            self.glide_by(-moved, notch, window, cx);
            return;
        }
        self.wheel_remainder -= moved;
        let rows = self.wheel_remainder.trunc() as isize;
        self.wheel_remainder -= rows as f32;
        if rows == 0 {
            return;
        }
        if self.tracking() {
            let button = if rows < 0 {
                mouse::Button::Four
            } else {
                mouse::Button::Five
            };
            // One request for the whole gesture keeps the control queue free for keys.
            let report = self.mouse_report(
                mouse::Action::Press,
                Some(button),
                event.position,
                event.modifiers,
            );
            let times = rows.unsigned_abs().min(12);
            self.send_with(move |mirror| report.encode(mirror, times), cx);
        } else if arrows {
            self.send_with(move |mirror| input::arrow_keys(mirror, rows), cx);
        } else {
            self.scroll_view(rows);
            cx.notify();
        }
    }

    fn hovered(&mut self, hovered: &bool, window: &mut Window, cx: &mut Context<Self>) {
        if !*hovered && self.hover.take().is_some() {
            cx.notify();
        }
        // Not from this pane's own find bar; the shell decides the rest.
        if *hovered
            && self.text.focus_follows_mouse
            && !self.focused(window)
            && !self.find_focused(window, cx)
        {
            cx.emit(PaneCommand::Hovered);
        }
    }

    /// The scrollback thumb, in the pane's right padding.
    fn scrollbar(&mut self, cx: &mut Context<Self>) -> Option<gpui::Div> {
        match self.text.scrollbar.as_str() {
            "never" => return None,
            "always" => {}
            _ => {
                let left = self
                    .scrolled
                    .and_then(|at| SCROLLBAR_SHOWN.checked_sub(at.elapsed()))
                    .filter(|left| !left.is_zero())?;
                self.scrollbar_fade = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(left).await;
                    let _ = this.update(cx, |_, cx| cx.notify());
                }));
            }
        }
        let bar = self.client.view().scrollbar?;
        let track = f32::from(self.bounds.size.height);
        let (top, height) = thumb(bar.offset, bar.len, bar.total, track)?;
        Some(
            div()
                .absolute()
                .top(px(self.text.padding + 4. + top))
                .right(px((self.text.padding + 10. - SCROLLBAR_WIDTH) / 2.))
                .w(px(SCROLLBAR_WIDTH))
                .h(px(height))
                .rounded(px(SCROLLBAR_WIDTH / 2.))
                .bg(theme::token::text_muted().opacity(0.5)),
        )
    }

    /// Scroll the view through history; the mirror publishes the new frame.
    fn scroll_view(&mut self, rows: isize) {
        self.scrolled = Some(Instant::now());
        self.glide.stop();
        self.client.run(move |mirror| mirror.scroll(rows));
    }
}

/// A pointer event as plain data, encoded on the mirror against the
/// engine's mouse modes.
#[derive(Clone, Copy)]
struct Report {
    action: mouse::Action,
    button: Option<mouse::Button>,
    mods: ghostty_vt::key::Mods,
    x: f32,
    y: f32,
    geometry: mouse::EncoderSize,
    pressed: bool,
}

impl Report {
    /// The report's bytes, `times` over; empty when the program takes none.
    fn encode(self, mirror: &mut Mirror, times: usize) -> Result<Vec<u8>> {
        let Some((engine, encoder)) = mirror.pointer() else {
            return Ok(Vec::new());
        };
        let mut event = mouse::Event::new()?;
        event
            .set_action(self.action)
            .set_button(self.button)
            .set_mods(self.mods)
            .set_position(mouse::Position {
                x: self.x,
                y: self.y,
            });
        let mut bytes = Vec::new();
        for _ in 0..times {
            bytes.extend(engine.encode_mouse(encoder, &event, self.geometry, self.pressed)?);
        }
        Ok(bytes)
    }
}

/// A left press in a floating terminal, not yet a click or a drag.
struct Held {
    at: Point<Pixels>,
    modifiers: Modifiers,
    moved: bool,
}

/// Whether the pointer went far enough from a press to be dragging.
pub(crate) fn dragged(from: Point<Pixels>, to: Point<Pixels>) -> bool {
    let by = to - from;
    f32::from(by.x).hypot(f32::from(by.y)) > 4.
}

/// Workspace shortcuts typed in the pane; the shell carries them out.
#[derive(Clone, Copy, Debug)]
pub(crate) enum PaneCommand {
    NewTab,
    CycleTab(isize),
    ToggleSidebar,
    ToggleFiles,
    /// A new session beside this pane; `stacked` puts it below.
    Split {
        stacked: bool,
    },
    /// Focus the tab's next or previous pane.
    CyclePane(isize),
    /// Switch the tab between tiled and scrolling.
    ToggleLayout,
    /// Zoom the window and its terminals in, out, or back to the screen's
    /// default.
    ZoomIn,
    ZoomOut,
    ZoomReset,
    /// Make terminal text a point bigger or smaller, or back to the
    /// default (`None`); the rest of the window stays as it is.
    ZoomTerminal(Option<i8>),
    /// End the focused pane's session and close the pane.
    ClosePane,
    OpenSettings,
    /// The pane was clicked.
    Activate,
    /// The pointer entered the pane with focus follows mouse on.
    Hovered,
    /// The program rang the bell.
    Bell,
    /// A press in a floating terminal that a drag turns into a move.
    Grab,
    ShowSource(bool),
}

impl gpui::EventEmitter<PaneCommand> for TerminalView {}

/// A file link was followed; the shell opens it at its line and column.
#[derive(Clone, Debug)]
pub(crate) struct OpenFile {
    pub path: PathBuf,
    pub line: Option<u32>,
    pub column: Option<u32>,
    /// Exclusive end column for a selection on the same line, in characters.
    pub end_column: Option<u32>,
}

impl gpui::EventEmitter<OpenFile> for TerminalView {}

#[derive(Clone, Debug)]
pub(crate) struct ProgramNotice {
    pub title: String,
    pub body: String,
}

impl gpui::EventEmitter<ProgramNotice> for TerminalView {}

/// What the chrome shows about the pane; compared to avoid needless re-renders.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Status {
    pub(crate) phase: Phase,
    /// A terminal error worth showing; session phases are not announced.
    pub(crate) notice: Option<String>,
    pub(crate) reported: Option<PathBuf>,
    /// Title set by the program (OSC 0/2).
    pub(crate) title: Option<String>,
}

impl TerminalView {
    pub(crate) fn status(&self) -> Status {
        let phase = self.client.phase();
        let view = self.client.view();
        Status {
            phase,
            notice: self
                .error
                .clone()
                .or_else(|| (phase == Phase::Failed).then(|| self.client.notice().to_owned())),
            reported: view.directory.clone(),
            title: view.title.clone(),
        }
    }

    /// What programs in the session report, as of the last heartbeat.
    pub(crate) fn agent_status(&self) -> &crate::terminal::status::Records {
        self.client.status()
    }

    /// The title the program set, without building a whole [`Status`].
    pub(crate) fn title(&self) -> Option<String> {
        self.client.view().title.clone()
    }

    pub(crate) fn focused(&self, window: &Window) -> bool {
        self.focus.is_focused(window)
    }

    pub(crate) fn focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.focus, cx);
    }
}

/// `text` without the leading spaces every non-blank line shares, so copied
/// agent output is not indented.
fn trim_gutter(text: &str) -> String {
    let indent = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| line.len() - line.trim_start_matches(' ').len())
        .min()
        .unwrap_or(0);
    if indent == 0 {
        return text.to_owned();
    }
    // Every non-blank line starts with at least `indent` spaces.
    text.split('\n')
        .map(|line| match line.trim().is_empty() {
            true => "",
            false => &line[indent..],
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// A scrollbar thumb's top and height in a `track` pixels tall, or `None`
/// with nothing to scroll.
fn thumb(offset: u64, len: u64, total: u64, track: f32) -> Option<(f32, f32)> {
    if total <= len || track <= 0. {
        return None;
    }
    let height = (track * len as f32 / total as f32).clamp(SCROLLBAR_MIN.min(track), track);
    let top = (track - height) * offset.min(total - len) as f32 / (total - len) as f32;
    Some((top, height))
}

fn mouse_button(button: MouseButton) -> Option<mouse::Button> {
    match button {
        MouseButton::Left => Some(mouse::Button::Left),
        MouseButton::Right => Some(mouse::Button::Right),
        MouseButton::Middle => Some(mouse::Button::Middle),
        _ => None,
    }
}

impl Render for TerminalView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _bench = bench::render(bench::View::Terminal);
        let bar = self.find_bar(cx);
        div()
            .size_full()
            .relative()
            .child(self.screen(cx))
            .children(bar)
    }
}

impl TerminalView {
    fn screen(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let prepaint = cx.entity();
        let painter = cx.entity();
        div()
            .id("terminal")
            .size_full()
            // Content padding 8 keeps the original 18 by 12.
            .px(px(self.text.padding + 10.))
            .py(px(self.text.padding + 4.))
            .overflow_hidden()
            .font_family(gpui::SharedString::from(self.text.family.clone()))
            .cursor(if self.hover.is_some() {
                CursorStyle::PointingHand
            } else {
                CursorStyle::Arrow
            })
            .on_hover(cx.listener(Self::hovered))
            .children(self.scrollbar(cx))
            .children(self.link_overlays(cx))
            .children(self.context_menu_overlay(cx))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
            .on_any_mouse_down(cx.listener(Self::mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_up(MouseButton::Middle, cx.listener(Self::mouse_up))
            .on_mouse_up(MouseButton::Right, cx.listener(Self::mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_up_out(MouseButton::Middle, cx.listener(Self::mouse_up))
            .on_mouse_up_out(MouseButton::Right, cx.listener(Self::mouse_up))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_scroll(cx.listener(Self::wheel))
            // Files dropped from the Files panel or the desktop type their paths.
            .on_drop(
                cx.listener(|this, file: &files::drag::DraggedFile, window, cx| {
                    this.drop_paths(file.typed(), window, cx)
                }),
            )
            .on_drop(
                cx.listener(|this, paths: &gpui::ExternalPaths, window, cx| {
                    let text = files::drag::typed(paths.paths().iter().map(|path| path.as_path()));
                    this.drop_paths(text, window, cx)
                }),
            )
            .child(
                canvas(
                    move |bounds, window, cx| {
                        prepaint.update(cx, |view, cx| {
                            view.fit(bounds, cx);
                            view.images.release(window);
                            let mut rows = std::mem::take(&mut view.rows);
                            let prepared = paint::prepare(view, &mut rows, window);
                            view.rows = rows;
                            prepared
                        })
                    },
                    move |bounds, prepared, window, cx| {
                        let view = painter.read(cx);
                        // A saved screen never connects, so nothing holds it back.
                        let revealed = view.revealed
                            || matches!(
                                view.client.phase(),
                                Phase::Ended | Phase::Offline | Phase::Failed
                            );
                        window.handle_input(
                            &view.focus,
                            ElementInputHandler::new(bounds, painter.clone()),
                            cx,
                        );
                        if revealed {
                            paint::draw(bounds, prepared, window, cx);
                        }
                    },
                )
                .size_full(),
            )
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn copying_drops_only_the_shared_indent() {
        assert_eq!(super::trim_gutter("  a\n    b\n\n  c"), "a\n  b\n\nc");
        assert_eq!(super::trim_gutter("a\n  b"), "a\n  b");
        assert_eq!(super::trim_gutter("   x"), "x");
    }

    #[test]
    fn the_thumb_tracks_the_view() {
        use super::thumb;
        assert_eq!(thumb(0, 24, 24, 480.), None);
        assert_eq!(thumb(0, 24, 48, 480.), Some((0., 240.)));
        assert_eq!(thumb(24, 24, 48, 480.), Some((240., 240.)));
        assert_eq!(thumb(12, 24, 48, 480.), Some((120., 240.)));
        // A long scrollback keeps the thumb big enough to see.
        assert_eq!(thumb(10_000, 24, 10_024, 480.), Some((456., 24.)));
    }
}
