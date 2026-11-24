//! An image open in a tab: zoomed with the wheel or keys, panned by
//! dragging, with its size, format and the pixel under the pointer, and a
//! menu to open it elsewhere.
mod load;
mod viewport;

use crate::desktop::{
    terminal::{PaneCommand, input::pane_shortcut},
    ui::{
        components::{
            Spinner, Tooltip, dismiss_layer, empty, icon_button, line, menu, menu_item,
            menu_separator, meta, modal_button, toggle_pill, toolbar, zpx,
        },
        theme::{
            icon, size, space,
            token::{self, Tone},
        },
    },
};
use gpui::{prelude::*, *};
pub(crate) use load::{is_image, is_svg};
use std::{path::PathBuf, time::Duration};
use viewport::{Mode, Viewport};

/// How often the file is checked for changes made elsewhere.
const WATCH: Duration = Duration::from_secs(2);
/// How long a note such as "Copied" stays in the status bar.
const NOTICE: Duration = Duration::from_millis(1600);
/// Transparent areas are drawn over squares of this many logical pixels.
const CHECKER: f32 = 12.;
/// Wheel pixels per zoom step.
const WHEEL_STEP: f32 = 60.;
/// How far an arrow key pans.
const PAN: f32 = 60.;

enum Load {
    Loading,
    Ready(Box<load::Loaded>),
    Failed(String),
}

/// What shows behind the image where it is transparent.
#[derive(Clone, Copy, PartialEq)]
enum Backdrop {
    Checker,
    Dark,
    Light,
}

impl Backdrop {
    fn next(self) -> Self {
        match self {
            Self::Checker => Self::Dark,
            Self::Dark => Self::Light,
            Self::Light => Self::Checker,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Checker => "Checker",
            Self::Dark => "Dark",
            Self::Light => "Light",
        }
    }
}

/// A pan in progress: where the button went down and where the image was.
struct Drag {
    from: Point<Pixels>,
    offset: (f32, f32),
}

pub(crate) struct ImageView {
    path: PathBuf,
    load: Load,
    viewport: Viewport,
    /// Where the image area was last painted, and the display's scale.
    bounds: Bounds<Pixels>,
    scale: f32,
    cursor: Option<Point<Pixels>>,
    drag: Option<Drag>,
    backdrop: Backdrop,
    menu: bool,
    notice: Option<SharedString>,
    focus: FocusHandle,
    loading: Option<gpui::Entity<Spinner>>,
    _watch: Task<()>,
    _notice: Option<Task<()>>,
}

impl EventEmitter<PaneCommand> for ImageView {}

impl ImageView {
    pub(crate) fn new(path: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let watch = cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(WATCH).await;
                if this.update(cx, |this, cx| this.check_disk(cx)).is_err() {
                    break;
                }
            }
        });
        let mut this = Self {
            path,
            load: Load::Loading,
            viewport: Viewport::default(),
            bounds: Bounds::default(),
            scale: 1.,
            cursor: None,
            drag: None,
            backdrop: Backdrop::Checker,
            menu: false,
            notice: None,
            focus: cx.focus_handle(),
            loading: None,
            _watch: watch,
            _notice: None,
        };
        this.reload(cx);
        this
    }

    pub(crate) fn focused(&self, window: &Window, _: &App) -> bool {
        self.focus.is_focused(window)
    }

    pub(crate) fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let path = self.path.clone();
        cx.spawn(async move |this, cx| {
            let read = cx
                .background_executor()
                .spawn(async move { load::load(&path) })
                .await;
            let _ = this.update(cx, |this, cx| this.loaded(read, cx));
        })
        .detach();
    }

    fn loaded(&mut self, read: Result<load::Loaded, String>, cx: &mut Context<Self>) {
        self.load = match read {
            Ok(loaded) => {
                // The same picture saved again keeps its place.
                let same = matches!(&self.load, Load::Ready(old)
                    if (old.width, old.height) == (loaded.width, loaded.height));
                if !same {
                    self.viewport = Viewport {
                        grow: loaded.sharp_zoom(),
                        ..Viewport::default()
                    };
                }
                Load::Ready(Box::new(loaded))
            }
            Err(reason) => Load::Failed(reason),
        };
        cx.notify();
    }

    fn check_disk(&mut self, cx: &mut Context<Self>) {
        let Load::Ready(loaded) = &self.load else {
            return;
        };
        let Ok(meta) = std::fs::metadata(&self.path) else {
            return;
        };
        if meta.modified().ok() != loaded.modified || meta.len() != loaded.bytes {
            self.reload(cx);
        }
    }

    fn flash(&mut self, text: &'static str, cx: &mut Context<Self>) {
        self.notice = Some(text.into());
        self._notice = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(NOTICE).await;
            let _ = this.update(cx, |this, cx| {
                this.notice = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn dimensions(&self) -> Option<(f32, f32)> {
        match &self.load {
            Load::Ready(loaded) => Some(loaded.shown()),
            _ => None,
        }
    }

    /// `position` in the window, given from the middle of the image area.
    fn anchor(&self, position: Point<Pixels>) -> (f32, f32) {
        let middle = self.bounds.center();
        (
            f32::from(position.x - middle.x),
            f32::from(position.y - middle.y),
        )
    }

    /// Fit the zoom and offset to the area just measured.
    fn settle(&mut self, bounds: Bounds<Pixels>, scale: f32, cx: &mut Context<Self>) {
        self.bounds = bounds;
        self.scale = scale;
        let Some(image) = self.dimensions() else {
            return;
        };
        let before = self.viewport.zoom;
        let view = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        self.viewport.apply(image, view, scale);
        if (self.viewport.zoom - before).abs() > 1e-4 {
            cx.notify();
        }
    }

    fn zoom(&mut self, steps: f32, anchor: (f32, f32), cx: &mut Context<Self>) {
        self.viewport.zoom_by(steps, anchor);
        cx.notify();
    }

    /// The image's colour under `at`, as `x, y  #RRGGBB`.
    fn pixel_text(&self, at: Point<Pixels>) -> Option<String> {
        let Load::Ready(loaded) = &self.load else {
            return None;
        };
        let (x, y) = self
            .viewport
            .pixel_at(self.anchor(at), loaded.shown(), self.scale)?;
        let (drawn_x, drawn_y) = loaded.drawn_pixel(x, y);
        let bytes = loaded.render.as_bytes(0)?;
        let at = (drawn_y as usize * loaded.width as usize + drawn_x as usize) * 4;
        let [b, g, r, a] = *bytes.get(at..at + 4)?.as_array()?;
        let alpha = if a < 255 {
            format!("  α {}%", (f32::from(a) / 2.55).round())
        } else {
            String::new()
        };
        Some(format!("{x}, {y}  #{r:02X}{g:02X}{b:02X}{alpha}"))
    }

    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        let ctrl = key.modifiers.control;
        if let Some(command) = pane_shortcut(key, cx) {
            cx.emit(command);
            cx.stop_propagation();
            return;
        }
        let centre = (0., 0.);
        let handled = match (ctrl, key.key.as_str()) {
            (true, "c") => {
                self.copy_image(cx);
                true
            }
            (false, "+" | "=") => {
                self.zoom(1., centre, cx);
                true
            }
            (false, "-" | "_") => {
                self.zoom(-1., centre, cx);
                true
            }
            (false, "0" | "f") => {
                self.viewport.fit();
                cx.notify();
                true
            }
            (false, "1") => {
                self.viewport.zoom_to(1., centre);
                cx.notify();
                true
            }
            (false, "r") => {
                self.reload(cx);
                true
            }
            (false, "b") => {
                self.backdrop = self.backdrop.next();
                cx.notify();
                true
            }
            (false, "escape") if self.menu => {
                self.menu = false;
                cx.notify();
                true
            }
            (false, "left") => self.nudge(PAN, 0., cx),
            (false, "right") => self.nudge(-PAN, 0., cx),
            (false, "up") => self.nudge(0., PAN, cx),
            (false, "down") => self.nudge(0., -PAN, cx),
            _ => false,
        };
        if handled {
            cx.stop_propagation();
        }
    }

    fn nudge(&mut self, dx: f32, dy: f32, cx: &mut Context<Self>) -> bool {
        self.viewport.pan(dx, dy);
        cx.notify();
        true
    }

    fn copy_image(&mut self, cx: &mut Context<Self>) {
        let Load::Ready(loaded) = &self.load else {
            return;
        };
        let Some(image) = loaded.encoded.clone() else {
            self.flash("This format cannot be copied", cx);
            return;
        };
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        cx.spawn(async move |this, cx| {
            let copied = cx
                .background_executor()
                .spawn(async move { crate::desktop::platform::clipboard::copy_image(&image) })
                .await;
            let _ = this.update(cx, |this, cx| match copied {
                Ok(()) => this.flash("Image copied", cx),
                Err(_) => this.flash("The image could not be copied", cx),
            });
        })
        .detach();
        #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
        {
            cx.write_to_clipboard(ClipboardItem::new_image(&image));
            self.flash("Image copied", cx);
        }
    }

    fn copy_path(&mut self, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(self.path.display().to_string()));
        self.flash("Path copied", cx);
    }

    fn toolbar(&self, cx: &mut Context<Self>) -> Div {
        let view = cx.entity().downgrade();
        let act = |act: fn(&mut Self, &mut Context<Self>)| {
            let view = view.clone();
            move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                let _ = view.update(cx, act);
            }
        };
        let zoom = self.viewport.zoom;
        toolbar()
            .child(
                toggle_pill("image-fit", "Fit", self.viewport.mode == Mode::Fit).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.viewport.fit();
                        cx.notify();
                    }),
                ),
            )
            .child(
                toggle_pill(
                    "image-actual",
                    "100%",
                    self.viewport.mode == Mode::Manual && (zoom - 1.).abs() < 1e-3,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.viewport.zoom_to(1., (0., 0.));
                    cx.notify();
                })),
            )
            .child(
                icon_button("image-zoom-out", icon::MINIMIZE)
                    .tooltip("Zoom out (-)")
                    .on_click(act(|this, cx| this.zoom(-1., (0., 0.), cx))),
            )
            .child(
                div()
                    .w(zpx(56.))
                    .flex_none()
                    .whitespace_nowrap()
                    .text_center()
                    .text_color(token::text_secondary())
                    .child(format!("{:.0}%", zoom * 100.)),
            )
            .child(
                icon_button("image-zoom-in", icon::ZOOM_IN)
                    .tooltip("Zoom in (+)")
                    .on_click(act(|this, cx| this.zoom(1., (0., 0.), cx))),
            )
            .child(div().flex_1())
            .child(
                toggle_pill("image-backdrop", self.backdrop.label(), false)
                    .tooltip(Tooltip::build(
                        "Background behind transparent areas (B)".into(),
                        None,
                    ))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.backdrop = this.backdrop.next();
                        cx.notify();
                    })),
            )
            .when(is_svg(&self.path), |bar| {
                bar.child(
                    icon_button("image-source", icon::CODE)
                        .tooltip("Source")
                        .on_click(
                            cx.listener(|_, _, _, cx| cx.emit(PaneCommand::ShowSource(true))),
                        ),
                )
            })
            .child(
                icon_button("image-more", icon::MORE)
                    .tooltip("More")
                    .toggled(self.menu)
                    .on_click(act(|this, cx| {
                        this.menu = !this.menu;
                        cx.notify();
                    })),
            )
    }

    /// Size, format and depth on the left; the pixel under the pointer, or
    /// a note, on the right.
    fn status(&self, loaded: &load::Loaded) -> Div {
        let (width, height) = loaded.vector.unwrap_or((loaded.width, loaded.height));
        let pixels = u64::from(width) * u64::from(height);
        let mut facts = vec![
            format!("{width} × {height} px"),
            loaded.format.clone(),
            loaded.colour.clone(),
            load::size_text(loaded.bytes),
        ];
        if pixels >= 1_000_000 {
            facts.insert(1, format!("{:.1} MP", pixels as f64 / 1e6));
        }
        if let Some(ratio) = load::ratio_text(width, height) {
            facts.insert(1, ratio);
        }
        let right = self
            .notice
            .as_ref()
            .map(|note| note.to_string())
            .or_else(|| self.cursor.and_then(|at| self.pixel_text(at)));
        div()
            .h(zpx(size::ROW))
            .flex_none()
            .px(zpx(space::S12))
            .flex()
            .items_center()
            .gap(zpx(space::S12))
            .border_t(line())
            .border_color(token::border())
            .child(
                meta(facts.join("  ·  "))
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(token::text_muted()),
            )
            .children(right.map(|text| {
                meta(text).flex_none().text_color(if self.notice.is_some() {
                    Tone::Accent.solid()
                } else {
                    token::text_secondary()
                })
            }))
    }

    /// The area the image is drawn in, which takes the wheel and drags.
    fn stage(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let view = cx.entity();
        let measure = view.clone();
        let dragging = self.drag.is_some();
        div()
            .id("image-stage")
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .bg(token::pane())
            .when(dragging, |stage| stage.cursor_grabbing())
            .when(!dragging, |stage| stage.cursor_grab())
            .child(
                canvas(
                    move |bounds, window, cx| {
                        let scale = window.scale_factor();
                        measure.update(cx, |this, cx| this.settle(bounds, scale, cx));
                        bounds
                    },
                    move |bounds, _, window, cx| view.read(cx).paint(bounds, window, cx),
                )
                .size_full(),
            )
            .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                let wheel = f32::from(event.delta.pixel_delta(px(20.)).y);
                let anchor = this.anchor(event.position);
                this.zoom(wheel / WHEEL_STEP, anchor, cx);
                cx.stop_propagation();
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    window.focus(&this.focus, cx);
                    this.menu = false;
                    this.drag = Some(Drag {
                        from: event.position,
                        offset: this.viewport.offset,
                    });
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                this.cursor = Some(event.position);
                if let Some(drag) = &this.drag {
                    this.viewport.mode = Mode::Manual;
                    this.viewport.offset = (
                        drag.offset.0 + f32::from(event.position.x - drag.from.x),
                        drag.offset.1 + f32::from(event.position.y - drag.from.y),
                    );
                }
                cx.notify();
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.drag = None;
                    cx.notify();
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.drag = None;
                    cx.notify();
                }),
            )
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if !hovered {
                    this.cursor = None;
                    cx.notify();
                }
            }))
            .on_click(cx.listener(|this, event: &ClickEvent, _, cx| {
                if event.click_count() >= 2 {
                    let anchor = event
                        .mouse_position()
                        .map_or((0., 0.), |at| this.anchor(at));
                    this.viewport.toggle(anchor);
                    cx.notify();
                }
            }))
    }

    /// Paint the backdrop and the image into `bounds`.
    fn paint(&self, bounds: Bounds<Pixels>, window: &mut Window, _: &App) {
        let Load::Ready(loaded) = &self.load else {
            return;
        };
        let image = loaded.shown();
        let view = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        let (x, y) = self.viewport.origin(image, view, self.scale);
        let (width, height) = self.viewport.shown(image, self.scale);
        let placed = Bounds::new(
            bounds.origin + point(px(x), px(y)),
            size(px(width), px(height)),
        );
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            if loaded.alpha {
                paint_backdrop(self.backdrop, placed, bounds, window);
            }
            let _ = window.paint_image(
                bounds,
                placed,
                Corners::default(),
                loaded.render.clone(),
                0,
                false,
            );
        });
    }

    fn menu_popup(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let item = |id: &'static str, glyph, label| menu_item(id, glyph, label, false);
        let copyable = matches!(&self.load, Load::Ready(loaded) if loaded.encoded.is_some());
        deferred(
            div()
                .absolute()
                .inset_0()
                .child({
                    let view = cx.entity().downgrade();
                    dismiss_layer("image-menu-backdrop", move |_, cx| {
                        let _ = view.update(cx, |this, cx| {
                            this.menu = false;
                            cx.notify();
                        });
                    })
                })
                .child(
                    div()
                        .absolute()
                        .top(zpx(size::HEADER))
                        .right(zpx(space::S8))
                        .child(
                            menu("image-menu", 240.)
                                .child(
                                    item("image-reveal", icon::REVEAL, "Open containing folder")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.menu = false;
                                            cx.reveal_path(&this.path);
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    item("image-open", icon::PENCIL, "Open in default app")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.menu = false;
                                            cx.open_with_system(&this.path);
                                            cx.notify();
                                        })),
                                )
                                .child(menu_separator())
                                .when(copyable, |menu| {
                                    menu.child(
                                        item("image-copy", icon::COPY, "Copy image").on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.menu = false;
                                                this.copy_image(cx);
                                            }),
                                        ),
                                    )
                                })
                                .child(item("image-copy-path", icon::FILE, "Copy path").on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.menu = false;
                                        this.copy_path(cx);
                                    }),
                                ))
                                .child(menu_separator())
                                .child(item("image-reload", icon::REFRESH, "Reload").on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.menu = false;
                                        this.reload(cx);
                                        cx.notify();
                                    }),
                                )),
                        ),
                ),
        )
        .with_priority(2)
    }
}

/// Fill the image's area with the chosen backdrop, a checkerboard by default.
fn paint_backdrop(
    backdrop: Backdrop,
    placed: Bounds<Pixels>,
    clip: Bounds<Pixels>,
    window: &mut Window,
) {
    let visible = placed.intersect(&clip);
    if visible.size.width <= px(0.) || visible.size.height <= px(0.) {
        return;
    }
    let (base, other) = match backdrop {
        Backdrop::Checker => (token::raised(), token::border()),
        Backdrop::Dark => (rgb(0x0e0e10).into(), rgb(0x0e0e10).into()),
        Backdrop::Light => (rgb(0xf2f2f4).into(), rgb(0xf2f2f4).into()),
    };
    window.paint_quad(fill(visible, base));
    if backdrop != Backdrop::Checker {
        return;
    }
    // Larger squares when zoomed far out, so the cells stay few.
    let cell = if f32::from(visible.size.width) * f32::from(visible.size.height)
        > CHECKER * CHECKER * 12_000.
    {
        CHECKER * 2.
    } else {
        CHECKER
    };
    let (left, top) = (f32::from(placed.left()), f32::from(placed.top()));
    let first_column = ((f32::from(visible.left()) - left) / cell).floor() as i32;
    let first_row = ((f32::from(visible.top()) - top) / cell).floor() as i32;
    let mut row = first_row;
    while top + row as f32 * cell < f32::from(visible.bottom()) {
        let mut column = first_column;
        while left + column as f32 * cell < f32::from(visible.right()) {
            if (row + column).rem_euclid(2) == 1 {
                let square = Bounds::new(
                    point(px(left + column as f32 * cell), px(top + row as f32 * cell)),
                    size(px(cell), px(cell)),
                )
                .intersect(&visible);
                window.paint_quad(fill(square, other));
            }
            column += 1;
        }
        row += 1;
    }
}

impl Render for ImageView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let path = self.path.clone();
        match self.load {
            Load::Loading => {
                self.loading
                    .get_or_insert_with(|| cx.new(|cx| Spinner::new(20., token::text_muted(), cx)));
            }
            _ => self.loading = None,
        }
        let body = match &self.load {
            Load::Ready(loaded) => div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .child(self.toolbar(cx))
                .child(self.stage(cx))
                .child(self.status(loaded)),
            Load::Loading => div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .children(self.loading.clone()),
            Load::Failed(reason) => div().flex_1().child(
                empty(icon::FILE, "Cannot open this image", reason.clone()).child(
                    div().mt(zpx(space::S16)).child(
                        modal_button("image-open-system", "Open in default app", None)
                            .on_click(move |_, _, cx| cx.open_with_system(&path)),
                    ),
                ),
            ),
        };
        div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .key_context("ImageView")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
            .on_any_mouse_down(cx.listener(|_, _, _, cx| cx.emit(PaneCommand::Activate)))
            .child(body)
            .when(self.menu, |root| root.child(self.menu_popup(cx)))
    }
}
