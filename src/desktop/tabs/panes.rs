//! A tab's panes on screen, tiled or on a scrolling strip, each with a header
//! that names its program and drags it to another place in the tab.
use super::{Axis, Layout, Mode, Tab, drag::DraggedTab};
use crate::desktop::{
    files::tabs as file_tabs,
    git::diff::Source,
    shell::{
        Shell,
        format::{program_badge, state_tint},
    },
    tabs,
    terminal::PaneCommand,
    ui::{
        components::{SNAPPY, dot, glyph, key, keyed, line, pane_zpx, status_badge, zpx},
        paths,
        theme::{
            self, icon, radius, size, space,
            token::{self, Tone},
        },
    },
    views::{diff, pull},
    workspace::State,
};
use gpui::{
    AnimationExt, AnyElement, AppContext, Bounds, ClickEvent, Context, Div, DragMoveEvent, Hsla,
    InteractiveElement, IntoElement, ParentElement, Pixels, Point, Render, SharedString,
    SpringAnimation, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px,
    relative,
};

/// Space around and between panes.
const INSET: f32 = 3.;
const HEADER: f32 = 32.;
/// The dark frame between a pane's outline and its screen.
const BEZEL: f32 = 4.;
/// The side of a header button.
const HEAD_BUTTON: f32 = 26.;
const BREATH: u32 = 1200;
/// The scroll bar under scrolling panes: its row's height.
const BAR: f32 = 16.;

/// The scroll bar's thumb being dragged. Nothing follows the pointer.
#[derive(Clone, Copy)]
pub(crate) struct DraggedStrip {
    /// Where on the thumb it was grabbed, in pixels from its left edge.
    grab: Option<f32>,
}

impl Render for DraggedStrip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}
/// The least room a split may leave a pane, header included, in design px.
const MIN_PANE_WIDTH: f32 = 320.;
const MIN_PANE_HEIGHT: f32 = 150.;
/// The folder in a pane header, a step under its name.
const PATH: f32 = 12.;
const PATH_LINE: f32 = 16.;
/// A scrolling tab's column width, as a share of the strip.
const COLUMN: f32 = 0.5;
/// A split divider's grab area, across the gap between panes.
const GRIP: f32 = 8.;
/// The least a pane shrinks to while a divider is dragged.
const MIN_PANE: f32 = 160.;

/// A split divider being dragged. Nothing follows the pointer; the panes move.
#[derive(Clone)]
pub(crate) struct DraggedDivider {
    tab: u64,
    path: Vec<usize>,
    index: usize,
    axis: Axis,
}

impl Render for DraggedDivider {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// How near a pane's edge a drop splits that side, as a share of its size.
const EDGE: f32 = 0.25;

/// Where on a pane a dragged pane would land: the middle swaps places, an
/// edge splits that side of the pane.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum DropZone {
    Swap,
    Left,
    Right,
    Top,
    Bottom,
}

impl DropZone {
    pub(crate) fn at(bounds: Bounds<Pixels>, point: Point<Pixels>) -> Self {
        let x = f32::from(point.x - bounds.left()) / f32::from(bounds.size.width).max(1.);
        let y = f32::from(point.y - bounds.top()) / f32::from(bounds.size.height).max(1.);
        [
            (x, Self::Left),
            (1. - x, Self::Right),
            (y, Self::Top),
            (1. - y, Self::Bottom),
        ]
        .into_iter()
        .filter(|(near, _)| *near < EDGE)
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map_or(Self::Swap, |(_, zone)| zone)
    }

    /// The split a drop makes: its axis, and whether the pane goes first.
    pub(crate) fn split(self) -> Option<(Axis, bool)> {
        match self {
            Self::Swap => None,
            Self::Left => Some((Axis::Row, true)),
            Self::Right => Some((Axis::Row, false)),
            Self::Top => Some((Axis::Column, true)),
            Self::Bottom => Some((Axis::Column, false)),
        }
    }
}

/// Where a dragged pane would land: the pane it is over and the zone of it,
/// and for a split the pane's whole new place as shares of the tab's area.
#[derive(Clone, PartialEq)]
pub(crate) struct PaneDrop {
    pub(crate) target: String,
    pub(crate) zone: DropZone,
    pub(crate) rect: Option<tabs::Rect>,
    /// For a dragged tab, the split its pane joins with.
    pub(crate) adopt: Option<(Axis, bool)>,
}

/// What a dragged pane looked like when picked up: its terminal's text, so
/// the whole pane follows the pointer.
#[derive(Clone)]
struct Lifted {
    size: gpui::Size<Pixels>,
    rows: Vec<Vec<(String, Hsla)>>,
    font_size: f32,
    line_height: f32,
    background: Hsla,
}

fn rgb_color(color: ghostty_vt::style::RgbColor) -> Hsla {
    gpui::rgb((u32::from(color.r) << 16) | (u32::from(color.g) << 8) | u32::from(color.b)).into()
}

impl Lifted {
    fn of(view: &crate::desktop::terminal::TerminalView) -> Option<Self> {
        let frame = view.frame.as_ref()?;
        let rows = frame
            .cells
            .iter()
            .map(|cells| {
                let mut runs: Vec<(String, Hsla)> = Vec::new();
                for cell in cells.iter().filter(|cell| cell.width > 0) {
                    let text = if cell.text.is_empty() {
                        " "
                    } else {
                        &cell.text
                    };
                    let tint = rgb_color(cell.foreground);
                    match runs.last_mut() {
                        Some((run, last)) if *last == tint => run.push_str(text),
                        _ => runs.push((text.to_owned(), tint)),
                    }
                }
                while runs.last().is_some_and(|(run, _)| run.trim().is_empty()) {
                    runs.pop();
                }
                runs
            })
            .collect();
        Some(Self {
            size: view.bounds.size,
            rows,
            font_size: view.font_size,
            line_height: view.line_height,
            background: rgb_color(frame.background),
        })
    }

    fn of_picture(picture: crate::desktop::editor::Picture) -> Self {
        Self {
            size: picture.size,
            rows: picture.rows,
            font_size: picture.font_size,
            line_height: picture.line_height,
            background: picture.background,
        }
    }
}

/// The pane being dragged by its header; GPUI draws it under the pointer.
#[derive(Clone)]
pub(crate) struct DraggedPane {
    selector: String,
    title: String,
    lifted: Option<Lifted>,
    drag: usize,
    grab_x: Pixels,
}

const LIFTED_SCALE: f32 = 0.7;

static DRAGS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn lifted_body(lifted: &Lifted, scale: f32) -> Div {
    let line_height = lifted.line_height * scale;
    div()
        .w(lifted.size.width * scale)
        .h(lifted.size.height * scale)
        .flex_none()
        .overflow_hidden()
        .bg(lifted.background)
        .font_family(theme::TERMINAL)
        .text_size(px(lifted.font_size * scale))
        .line_height(px(line_height))
        .children(lifted.rows.iter().map(|row| {
            div()
                .h(px(line_height))
                .flex_none()
                .flex()
                .children(row.iter().map(|(text, tint)| {
                    div()
                        .flex_none()
                        .whitespace_nowrap()
                        .text_color(*tint)
                        .child(text.clone())
                }))
        }))
}

impl Render for DraggedPane {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let card = div()
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded(zpx(radius::MD))
            .bg(token::pane())
            .border(line())
            .border_color(token::focus())
            .shadow_lg()
            .opacity(0.92)
            .font_family(theme::look::font())
            .font_weight(theme::look::weight())
            .text_color(token::text());
        let head = div()
            .h(zpx(HEADER))
            .flex_none()
            .px(zpx(space::S10))
            .flex()
            .items_center()
            .text_size(zpx(size::LABEL))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .child(self.title.clone());
        let Some(lifted) = self.lifted.clone() else {
            return card.px(zpx(space::S2)).child(head).into_any_element();
        };
        let grab_x = self.grab_x;
        card.child(head)
            .with_spring(
                ("pane-lift", self.drag),
                SpringAnimation::new(SNAPPY).to(true).from(false),
                move |card, phase| {
                    let scale = 1. - (1. - LIFTED_SCALE) * phase.0;
                    card.ml(grab_x * (1. - scale))
                        .w(lifted.size.width * scale)
                        .child(lifted_body(&lifted, scale))
                },
            )
            .into_any_element()
    }
}

impl Shell {
    /// The active tab's panes, each under its header.
    /// Half the gap between panes: each pane pads itself by this much.
    fn inset(&self) -> f32 {
        self.settings.number("panes.gap", 2. * INSET) / 2.
    }

    pub(crate) fn pane_area(&self, tab: &Tab, cx: &mut Context<Self>) -> AnyElement {
        let area = div().flex_1().min_h_0().p(zpx(self.inset()));
        // A maximized pane fills the tab until restored.
        if let Some(pane) = self.maximized.as_deref().filter(|pane| tab.contains(pane)) {
            return area
                .flex()
                .child(self.pane_cell(pane, cx).flex_1())
                .into_any_element();
        }
        match tab.mode {
            Mode::Tiled => {
                let split = self
                    .pane_drop
                    .as_ref()
                    .and_then(|drop| drop.rect)
                    .filter(|_| cx.has_active_drag());
                area.flex()
                    .child(
                        div()
                            .relative()
                            .size_full()
                            .flex()
                            .child(self.tiled(tab.id, &tab.layout, Vec::new(), cx))
                            .when_some(split, |inner, rect| inner.child(split_preview(rect))),
                    )
                    .into_any_element()
            }
            Mode::Scrolling => area
                .flex()
                .flex_col()
                .child(
                    div()
                        .on_children_prepainted(self.reveal_column(tab))
                        .id("pane-strip")
                        .w_full()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .overflow_x_scroll()
                        .track_scroll(&self.pane_scroll)
                        .children(tab.panes().into_iter().map(|pane| {
                            self.pane_cell(pane, cx)
                                .flex_none()
                                .w(relative(COLUMN))
                                .h_full()
                        })),
                )
                .child(self.strip_bar(cx))
                .into_any_element(),
        }
    }

    /// Scroll the strip so the focused column shows, when asked to. GPUI's own
    /// scroll-to-item misses a strip's first frame, so this works from the
    /// laid-out columns: the strip is as wide as `1 / COLUMN` of them.
    fn reveal_column(
        &self,
        tab: &Tab,
    ) -> impl Fn(Vec<gpui::Bounds<gpui::Pixels>>, &mut Window, &mut gpui::App) + 'static {
        let index = tab.panes().iter().position(|pane| *pane == self.focus);
        let (pending, handle) = (self.pane_reveal.clone(), self.pane_scroll.clone());
        // A scrolling div keeps its children's bounds on its handle rather
        // than passing them here.
        move |_, window, _| {
            let Some(index) = index else {
                return;
            };
            let (Some(first), Some(column)) =
                (handle.bounds_for_item(0), handle.bounds_for_item(index))
            else {
                return;
            };
            if !pending.replace(false) {
                return;
            }
            let view = first.size.width / COLUMN;
            let left = column.left() - first.left();
            let mut offset = handle.offset();
            if left < -offset.x {
                offset.x = -left;
            } else if left + column.size.width > view - offset.x {
                offset.x = view - left - column.size.width;
            } else {
                return;
            }
            handle.set_offset(offset);
            window.refresh();
        }
    }

    /// A tiled layout: each split's parts sized by weight, with a divider on
    /// every boundary. `path` locates the split within the tab's layout.
    fn tiled(
        &self,
        tab: u64,
        layout: &Layout,
        path: Vec<usize>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (axis, parts) = match layout {
            Layout::Pane(selector) => {
                return self.pane_cell(selector, cx).flex_1().into_any_element();
            }
            Layout::Split(axis, parts) => (*axis, parts),
        };
        let row = axis == Axis::Row;
        let shares = tabs::shares(parts);
        let mut cells = Vec::new();
        let mut dividers = Vec::new();
        let mut at = 0.;
        for (index, (part, share)) in parts.iter().zip(&shares).enumerate() {
            let mut inner = path.clone();
            inner.push(index);
            let cell = div().flex_none().min_w_0().min_h_0().flex();
            let cell = match row {
                true => cell.w(relative(*share)).h_full(),
                false => cell.h(relative(*share)).w_full(),
            };
            cells.push(cell.child(self.tiled(tab, &part.layout, inner, cx)));
            at += share;
            if index + 1 < parts.len() {
                dividers.push(self.divider(tab, path.clone(), index, axis, at, cx));
            }
        }
        div()
            .relative()
            .size_full()
            .min_w_0()
            .min_h_0()
            .flex()
            .when(!row, |split| split.flex_col())
            .children(cells)
            .children(dividers)
            .on_drag_move(cx.listener(move |this, event, window, cx| {
                this.drag_divider(tab, &path, event, window, cx)
            }))
            .into_any_element()
    }

    /// The grab strip on a split boundary at `at` of the split. Dragging it
    /// moves the boundary; a double click shares the split equally again.
    fn divider(
        &self,
        tab: u64,
        path: Vec<usize>,
        index: usize,
        axis: Axis,
        at: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = keyed("divider", (tab, &path, index));
        let dragged = DraggedDivider {
            tab,
            path: path.clone(),
            index,
            axis,
        };
        div()
            .id(id)
            .absolute()
            .map(|grip| match axis {
                Axis::Row => grip
                    .top_0()
                    .bottom_0()
                    .left(relative(at))
                    .ml(zpx(-GRIP / 2.))
                    .w(zpx(GRIP))
                    .cursor_col_resize(),
                Axis::Column => grip
                    .left_0()
                    .right_0()
                    .top(relative(at))
                    .mt(zpx(-GRIP / 2.))
                    .h(zpx(GRIP))
                    .cursor_row_resize(),
            })
            .on_drag(dragged, |dragged, _, _, cx| {
                let dragged = dragged.clone();
                cx.new(|_| dragged)
            })
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                if event.click_count() >= 2
                    && let Some(tab) = this.tabs.iter_mut().find(|t| t.id == tab)
                    && tab.layout.even(&path)
                {
                    cx.notify();
                }
            }))
            .into_any_element()
    }

    /// Follow a dragged divider of the split at `path` in tab `tab`; every
    /// split hears every divider drag, and only the owner answers.
    fn drag_divider(
        &mut self,
        tab: u64,
        path: &[usize],
        event: &DragMoveEvent<DraggedDivider>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dragged = event.drag(cx);
        if dragged.tab != tab || dragged.path != path {
            return;
        }
        let (index, axis) = (dragged.index, dragged.axis);
        let (bounds, pointer) = (event.bounds, event.event.position);
        let (offset, extent) = match axis {
            Axis::Row => (pointer.x - bounds.left(), bounds.size.width),
            Axis::Column => (pointer.y - bounds.top(), bounds.size.height),
        };
        let extent = f32::from(extent);
        if extent <= 0. {
            return;
        }
        let scale = f32::from(window.rem_size()) / theme::zoom::BASE;
        let min = (MIN_PANE * scale / extent).min(0.45);
        let at = f32::from(offset) / extent;
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab)
            && tab.layout.resize(path, index, at, min)
        {
            cx.notify();
        }
    }

    /// A tab's only pane: framed like a split's, without a header.
    pub(crate) fn lone_pane(&self, pane: impl IntoElement, focused: bool) -> Div {
        div()
            .flex_1()
            .min_h_0()
            .p(zpx(2. * self.inset()))
            .flex()
            .child(
                pane_frame(false)
                    .child(self.screen().child(pane))
                    .when(focused, |frame| frame.child(focus_ring())),
            )
    }

    /// The inner surface of a pane, inside its bezel.
    fn screen(&self) -> Div {
        div()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .rounded(pane_zpx(radius::MD))
            .when_some(self.screen_fill(), |screen, fill| screen.bg(fill))
    }

    pub(crate) fn pulse(&self, selector: &str, cx: &mut Context<Self>) -> Option<(Hsla, u32)> {
        let (_, session) = self.snapshot.session(selector)?;
        self.agent(session, cx)?
            .blocked()
            .then(|| (Tone::Danger.solid(), BREATH))
    }

    fn header_title(
        &self,
        selector: &str,
        title: String,
        focused: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let working = self.settings.flag("panes.spinner")
            && self
                .snapshot
                .session(selector)
                .and_then(|(_, session)| self.agent(session, cx))
                .is_some_and(|agent| agent.working());
        let name = div()
            .flex_none()
            .max_w(relative(0.5))
            .truncate()
            .font_weight(gpui::FontWeight::SEMIBOLD);
        if working {
            let base = match focused {
                true => token::text_muted(),
                false => token::text_muted().opacity(0.7),
            };
            let props = (title.into(), base, token::text());
            return name.child(self.shimmers.get(key("pane-shimmer", selector), props, cx));
        }
        name.text_color(match focused {
            true => token::text(),
            false => token::text_secondary(),
        })
        .child(title)
    }

    /// One pane: its header over its screen, outlined in the accent while
    /// focused, or breathing while its agent waits. A pane being
    /// dragged over shows where a drop lands.
    fn pane_cell(&self, selector: &str, cx: &mut Context<Self>) -> Div {
        let focused = self.front() == selector;
        let view: Option<gpui::AnyView> = match self.panes.get(selector) {
            Some(pane) => Some(pane.view.clone().into()),
            None => self.editors.get(selector).map(|tab| tab.view.any()),
        };
        // A swap marks the pane it takes; a split is marked over the tab.
        let swap = self
            .pane_drop
            .as_ref()
            .is_some_and(|drop| drop.target == selector && drop.zone == DropZone::Swap)
            && cx.has_active_drag();
        let (target, dropped_on) = (selector.to_owned(), selector.to_owned());
        let pulse = self.pulse(selector, cx);
        let ring = focused && pulse.is_none();
        let pulse = pulse.map(|props| self.pulses.get(key("pane-pulse", selector), props, cx));
        let dim = Some(theme::look::dim()).filter(|dim| !focused && *dim > 0.);
        let ground = match self.panes.contains_key(selector) {
            true => theme::terminal_background(),
            false => self.center_fill(),
        };
        div().min_w_0().min_h_0().p(zpx(self.inset())).flex().child(
            pane_frame(pulse.is_some())
                .id(keyed("pane", selector))
                .when(self.settings.text("panes.header") != "hidden", |cell| {
                    cell.child(self.pane_header(selector, focused, cx))
                })
                .child(
                    self.screen()
                        .relative()
                        .children(view)
                        .when_some(dim, |screen, dim| {
                            screen.child(
                                div()
                                    .absolute()
                                    .inset_0()
                                    .rounded(pane_zpx(radius::MD))
                                    .bg(ground.opacity(dim)),
                            )
                        }),
                )
                .when(swap, |cell| cell.child(drop_mark()))
                .when(ring, |cell| cell.child(focus_ring()))
                .children(pulse)
                .on_drag_move(cx.listener(move |this, event, window, cx| {
                    this.drag_over_pane(&target, event, window, cx)
                }))
                .on_drop(cx.listener(move |this, dragged: &DraggedPane, window, cx| {
                    this.drop_pane(dragged, &dropped_on, window, cx)
                }))
                .on_drag_move(cx.listener({
                    let target = selector.to_owned();
                    move |this, event, window, cx| {
                        this.drag_tab_over_pane(&target, event, window, cx)
                    }
                }))
                .on_drop(cx.listener({
                    let target = selector.to_owned();
                    move |this, dragged: &DraggedTab, window, cx| {
                        this.drop_tab_on_pane(dragged.id, &target, window, cx)
                    }
                })),
        )
    }

    fn pane_header(
        &self,
        selector: &str,
        focused: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let session = self.snapshot.session(selector).map(|(_, session)| session);
        let title = self.pane_title(selector);
        let open = selector.to_owned();
        let dragged = DraggedPane {
            selector: selector.to_owned(),
            title: title.clone(),
            lifted: None,
            drag: 0,
            grab_x: px(0.),
        };
        let view = self.panes.get(selector).map(|pane| pane.view.clone());
        let doc = self.editors.get(selector).map(|tab| tab.view.clone());
        // Only an agent that wants the user gets a pill.
        let notice = session
            .and_then(|session| self.agent(session, cx))
            .filter(|agent| agent.wants_you())
            .and_then(|agent| {
                let tint = match agent.blocked() {
                    true => Some(Tone::Danger.solid()),
                    false => agent.tint(),
                };
                tint.map(|tint| (capital(&agent.label()), tint))
            });
        let group = SharedString::from(format!("pane-head-{selector}"));
        let shows = self.settings.text("panes.header");
        let (show_title, show_folder) = (shows != "folder", shows != "program");
        let lift = self.settings.flag("panes.lift");
        div()
            .id(group.clone())
            .group(group.clone())
            .relative()
            .h(zpx(HEADER))
            .flex_none()
            .pl(zpx(space::S8))
            .pr(zpx(space::S4))
            .flex()
            .items_center()
            .gap(zpx(space::S8))
            .cursor_grab()
            .text_size(zpx(size::LABEL))
            .children(session.map(|session| program_badge(session, 14.)))
            .children(show_title.then(|| self.header_title(selector, title, focused, cx)))
            .when(self.unsaved(selector, cx), |head| {
                head.child(dot(Tone::Warm.solid()).size(zpx(7.)))
            })
            .when(show_folder, |head| {
                let folder = match (session, file_tabs::file_path(selector)) {
                    (Some(session), _) => places(&session.cwd),
                    (None, Some(file)) => file.parent().map(places).unwrap_or_default(),
                    (None, None) => diff::parse_key(selector)
                        .map(|(cwd, _)| cwd)
                        .or_else(|| pull::parse_key(selector).map(|(cwd, _)| cwd))
                        .map(places)
                        .unwrap_or_default(),
                };
                head.child(sized_path(folder, token::text_muted().opacity(0.75)))
            })
            .children(notice.map(|(label, tint)| status_badge(label, tint)))
            .child(div().flex_1())
            .when_some(
                session.filter(|s| s.state != State::Live),
                |head, session| head.child(dot(state_tint(session.state))),
            )
            .child(
                self.head_buttons(selector, cx)
                    .opacity(0.)
                    .group_hover(group.clone(), |buttons| buttons.opacity(1.)),
            )
            .on_click(cx.listener(move |this, _, window, cx| this.open(open.clone(), window, cx)))
            .when(self.renaming.is_none(), |head| {
                head.on_drag(dragged, move |dragged, grab, _, cx| {
                    let mut dragged = dragged.clone();
                    dragged.grab_x = grab.x;
                    dragged.drag = DRAGS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if lift {
                        dragged.lifted = match (&view, &doc) {
                            (Some(view), _) => Lifted::of(view.read(cx)),
                            (None, Some(doc)) => doc.picture(cx).map(Lifted::of_picture),
                            (None, None) => None,
                        };
                    }
                    cx.new(|_| dragged)
                })
            })
    }

    /// Split right, split down, maximize or restore, and close.
    fn head_buttons(&self, selector: &str, cx: &mut Context<Self>) -> Div {
        let maximize = if self.maximized.as_deref() == Some(selector) {
            icon::RESTORE
        } else {
            icon::MAXIMIZE
        };
        let split = |stacked| {
            move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                this.command(PaneCommand::Split { stacked }, window, cx)
            }
        };
        // Over the header's end, so the path keeps the whole width while the
        // buttons are hidden, and fades out under their edge.
        let fade = div()
            .absolute()
            .top_0()
            .bottom_0()
            .right_full()
            .w(zpx(28.))
            .bg(gpui::linear_gradient(
                90.,
                gpui::linear_color_stop(token::chrome().opacity(0.), 0.),
                gpui::linear_color_stop(token::chrome(), 1.),
            ));
        div()
            .absolute()
            .top_0()
            .bottom_0()
            .right(zpx(4.))
            .pl(zpx(space::S6))
            .bg(token::chrome())
            .flex()
            .items_center()
            .gap(zpx(space::S4))
            .child(fade)
            .child(self.head_button(selector, "split-right", icon::SPLIT_RIGHT, cx, split(false)))
            .child(self.head_button(selector, "split-down", icon::SPLIT_DOWN, cx, split(true)))
            .child(
                self.head_button(selector, "maximize", maximize, cx, |this, _, cx| {
                    this.maximized = match this.maximized.take() {
                        Some(pane) if pane == this.focus => None,
                        _ => Some(this.focus.clone()),
                    };
                    cx.notify();
                }),
            )
            .child(
                self.head_button(selector, "close", icon::CLOSE, cx, |this, window, cx| {
                    let focus = this.focus.clone();
                    this.end_session(focus, window, cx)
                }),
            )
    }

    /// A small header button that focuses its pane, then runs `action`.
    fn head_button(
        &self,
        selector: &str,
        name: &str,
        mark: &'static str,
        cx: &mut Context<Self>,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> impl IntoElement {
        let pane = selector.to_owned();
        div()
            .id(keyed("pane-button", (name, selector)))
            .size(zpx(HEAD_BUTTON))
            .flex_none()
            .rounded(zpx(radius::Radius(7.)))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(|button| button.bg(token::hover_raised()))
            .child(glyph(mark, 17., token::text_muted()))
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.open(pane.clone(), window, cx);
                action(this, window, cx);
            }))
    }

    /// A pane's name: its session's label, or its program's title before the
    /// snapshot knows it.
    pub(crate) fn pane_title(&self, selector: &str) -> String {
        if let Some(name) = file_tabs::file_path(selector).and_then(std::path::Path::file_name) {
            return name.to_string_lossy().into_owned();
        }
        if let Some((_, source)) = diff::parse_key(selector) {
            return match source {
                Source::Uncommitted => "Uncommitted diff".to_owned(),
                Source::Commit(id) => format!("Diff {}", &id[..id.len().min(7)]),
                Source::Range { head, .. } => format!("Diff {}", &head[..head.len().min(7)]),
            };
        }
        if let Some((_, number)) = pull::parse_key(selector) {
            let known = self.titles.get(selector).cloned();
            return known.unwrap_or_else(|| format!("Pull request #{number}"));
        }
        match self.snapshot.session(selector) {
            Some((_, session)) => self.tab_label(session),
            None => self.titles.get(selector).cloned().unwrap_or_default(),
        }
    }

    /// Track the pane a dragged pane is over; a drop takes its place.
    fn drag_over_pane(
        &mut self,
        target: &str,
        event: &DragMoveEvent<DraggedPane>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if !event.bounds.contains(&event.event.position) {
            return;
        }
        let moved = event.drag(cx).selector.clone();
        let tab = self.active_tab().map(|index| &self.tabs[index]);
        // Splits are for tiles; a scrolling strip only swaps.
        let zone = match tab {
            Some(tab) if tab.mode == Mode::Tiled && self.settings.flag("panes.edge_split") => {
                DropZone::at(event.bounds, event.event.position)
            }
            _ => DropZone::Swap,
        };
        // Only drops that change the layout show a mark or do anything.
        let spot = match (tab, zone.split()) {
            (Some(tab), Some((axis, before))) => {
                tab.place_rect(&moved, target, axis, before)
                    // A split that leaves no room is no drop at all.
                    .filter(|rect| self.pane_fits(tab, *rect, window, cx))
                    .map(|rect| PaneDrop {
                        target: target.to_owned(),
                        zone,
                        rect: Some(rect),
                        adopt: None,
                    })
            }
            (Some(_), None) => (moved != target).then(|| PaneDrop {
                target: target.to_owned(),
                zone,
                rect: None,
                adopt: None,
            }),
            (None, _) => None,
        };
        if self.pane_drop != spot {
            self.pane_drop = spot;
            cx.notify();
        }
    }

    /// The scroll bar under the strip of panes; nothing while they all fit.
    fn strip_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let max = f32::from(self.pane_scroll.max_offset().x);
        let view = f32::from(self.pane_scroll.bounds().size.width);
        let bar = div().id("strip-bar").flex_none().h(zpx(BAR));
        if max < 1. || view < 1. {
            return bar;
        }
        let shown = view / (view + max);
        let at = (-f32::from(self.pane_scroll.offset().x) / max).clamp(0., 1.);
        let dragging = cx.has_active_drag();
        bar.px(zpx(INSET + 2.))
            .flex()
            .items_center()
            .cursor_pointer()
            // The wheel works over the bar too.
            .on_scroll(cx.listener(|this, event: &gpui::ScrollEvent, window, cx| {
                let delta = event.delta.pixel_delta(window.line_height());
                let by = if delta.x == gpui::px(0.) {
                    delta.y
                } else {
                    delta.x
                };
                let mut offset = this.pane_scroll.offset();
                let max = this.pane_scroll.max_offset().x;
                offset.x = (offset.x + by).clamp(-max, gpui::px(0.));
                this.pane_scroll.set_offset(offset);
                cx.stop_propagation();
                cx.notify();
            }))
            .child(
                div()
                    .id("strip-track")
                    .w_full()
                    .h(zpx(BAR - 6.))
                    .flex()
                    .on_drag(DraggedStrip { grab: None }, |strip, _, _, cx| {
                        cx.new(|_| *strip)
                    })
                    .on_drag_move(cx.listener(Self::drag_strip))
                    // Share the space left by the effective thumb width so its
                    // minimum width and the track padding also apply at either end.
                    .child(div().w(px(0.)).flex_grow(at))
                    .child(
                        div()
                            .id("strip-thumb")
                            // Grabbed on the thumb, it keeps the spot it was held by.
                            .on_drag(DraggedStrip { grab: None }, |_, grab, _, cx| {
                                cx.new(|_| DraggedStrip {
                                    grab: Some(f32::from(grab.x)),
                                })
                            })
                            .h_full()
                            .flex_none()
                            .w(relative(shown))
                            .min_w(px(32.))
                            .max_w(relative(1.))
                            .rounded_full()
                            .bg(if dragging {
                                token::thumb_drag()
                            } else {
                                token::thumb()
                            })
                            .hover(|thumb| thumb.bg(token::thumb_hover())),
                    )
                    .child(div().w(px(0.)).flex_grow(1. - at)),
            )
    }

    /// Dragging the bar moves the strip: the thumb follows the pointer.
    fn drag_strip(
        &mut self,
        event: &DragMoveEvent<DraggedStrip>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let max = f32::from(self.pane_scroll.max_offset().x);
        let view = f32::from(self.pane_scroll.bounds().size.width);
        if max < 1. || view < 1. {
            return;
        }
        let track = f32::from(event.bounds.size.width).max(1.);
        let thumb = (track * view / (view + max)).max(32.).min(track);
        let pointer = f32::from(event.event.position.x - event.bounds.left());
        // Held by the thumb: where it was grabbed. Else the pointer centres it.
        let grab = event.drag(cx).grab.unwrap_or(thumb / 2.);
        let ratio = ((pointer - grab) / (track - thumb).max(1.)).clamp(0., 1.);
        let mut offset = self.pane_scroll.offset();
        offset.x = gpui::px(-ratio * max);
        self.pane_scroll.set_offset(offset);
        cx.notify();
    }

    /// Whether a pane given `rect` of the tab's area would still be usable:
    /// the area is measured from a pane on screen.
    pub(crate) fn pane_fits(
        &self,
        tab: &Tab,
        rect: tabs::Rect,
        window: &Window,
        cx: &gpui::App,
    ) -> bool {
        let scale = f32::from(window.rem_size()) / theme::zoom::BASE;
        let area = tab.layout.rects().into_iter().find_map(|(pane, share)| {
            let size = match self.panes.get(pane) {
                Some(terminal) => terminal.view.read(cx).bounds.size,
                None => self
                    .editors
                    .get(pane)?
                    .view
                    .file()?
                    .read(cx)
                    .editor()?
                    .read(cx)
                    .size()?,
            };
            let (width, height) = (f32::from(size.width), f32::from(size.height));
            let (around, above) = (2. * BEZEL * scale, (HEADER + 2. * BEZEL) * scale);
            (width > 0. && share.w > 0. && share.h > 0.)
                .then(|| ((width + around) / share.w, (height + above) / share.h))
        });
        // Nothing measured yet: nothing to judge by.
        let Some((width, height)) = area else {
            return true;
        };
        let (min_width, min_height) = (
            self.settings.number("panes.min_width", MIN_PANE_WIDTH),
            self.settings.number("panes.min_height", MIN_PANE_HEIGHT),
        );
        rect.w * width >= min_width * scale && rect.h * height >= min_height * scale
    }

    /// The axis a pane split off the focused one takes, per Panes & layout's
    /// New pane opens.
    pub(crate) fn new_pane_axis(&self, cx: &gpui::App) -> Axis {
        let size = match self.panes.get(&self.focus) {
            Some(terminal) => Some(terminal.view.read(cx).bounds.size),
            None => self
                .editors
                .get(&self.focus)
                .and_then(|tab| tab.view.file()?.read(cx).editor()?.read(cx).size()),
        };
        let size = size.map(|size| (f32::from(size.width), f32::from(size.height)));
        new_pane_axis(&self.settings.text("panes.new_pane"), size)
    }

    /// The lone pane of tab `id`, when it is another tab than the one shown.
    fn joining_pane(&self, id: u64) -> Option<String> {
        let active = self.active_tab()?;
        let tab = self.tabs.iter().find(|tab| tab.id == id)?;
        match tab.panes().as_slice() {
            [pane] if tab.id != self.tabs[active].id => Some((*pane).to_owned()),
            _ => None,
        }
    }

    /// Where a tab dragged over `target` would join the shown tab: an edge
    /// splits that side; the middle splits along the pane's longer side, or
    /// in a scrolling strip adds a column after it.
    fn tab_spot(
        &self,
        id: u64,
        target: &str,
        bounds: Bounds<Pixels>,
        at: Point<Pixels>,
        window: &Window,
        cx: &gpui::App,
    ) -> Option<PaneDrop> {
        let pane = self.joining_pane(id)?;
        let tab = &self.tabs[self.active_tab()?];
        if tab.mode == Mode::Scrolling {
            return Some(PaneDrop {
                target: target.to_owned(),
                zone: DropZone::Swap,
                rect: None,
                adopt: Some((Axis::Row, false)),
            });
        }
        let zone = match self.settings.flag("panes.edge_split") {
            true => DropZone::at(bounds, at),
            false => DropZone::Swap,
        };
        let (axis, before) = zone
            .split()
            .unwrap_or(match bounds.size.height > bounds.size.width {
                true => (Axis::Column, false),
                false => (Axis::Row, false),
            });
        let rect = tab
            .adopt_rect(&pane, target, axis, before)
            .filter(|rect| self.pane_fits(tab, *rect, window, cx))?;
        Some(PaneDrop {
            target: target.to_owned(),
            zone,
            rect: Some(rect),
            adopt: Some((axis, before)),
        })
    }

    fn drag_tab_over_pane(
        &mut self,
        target: &str,
        event: &DragMoveEvent<DraggedTab>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let at = event.event.position;
        if !event.bounds.contains(&at) {
            return;
        }
        let id = event.drag(cx).id;
        let spot = self.tab_spot(id, target, event.bounds, at, window, cx);
        // Off the strip: its insertion bar goes.
        if let Some(drop) = &mut self.tab_drop
            && drop.target != id
        {
            drop.target = id;
            cx.notify();
        }
        if self.pane_drop != spot {
            self.pane_drop = spot;
            cx.notify();
        }
    }

    /// Move tab `id`'s lone pane into the shown tab beside `target`, and
    /// focus it there.
    fn drop_tab_on_pane(
        &mut self,
        id: u64,
        target: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.tab_drop = None;
        let split = self
            .pane_drop
            .take()
            .filter(|drop| drop.target == target)
            .and_then(|drop| drop.adopt);
        let (Some((axis, before)), Some(pane), Some(active)) =
            (split, self.joining_pane(id), self.active_tab())
        else {
            cx.notify();
            return;
        };
        if self.tabs[active].adopt(&pane, target, axis, before) {
            self.tabs.retain(|tab| tab.id != id);
            self.open(pane, window, cx);
        }
        cx.notify();
    }

    fn drop_pane(
        &mut self,
        dragged: &DraggedPane,
        target: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(zone) = self
            .pane_drop
            .take()
            .filter(|drop| drop.target == target)
            .map(|drop| drop.zone)
        else {
            cx.notify();
            return;
        };
        let moved = &dragged.selector;
        if let Some(index) = self.active_tab()
            && match zone.split() {
                Some((axis, before)) => self.tabs[index].place_beside(moved, target, axis, before),
                None => self.tabs[index].move_pane(moved, target),
            }
        {
            // The tab focuses the moved pane; follow it.
            if dragged.selector == self.focus {
                self.reveal_pane();
            } else {
                self.open(dragged.selector.clone(), window, cx);
            }
        }
        cx.notify();
    }
}

/// Right, below, or along the longer side of a focused pane `size` wide and
/// high; right when its size is not known yet.
fn new_pane_axis(choice: &str, size: Option<(f32, f32)>) -> Axis {
    match (choice, size) {
        ("below", _) => Axis::Column,
        ("auto", Some((width, height))) if height > width => Axis::Column,
        _ => Axis::Row,
    }
}

fn capital(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

fn places(path: &std::path::Path) -> Vec<SharedString> {
    let full = paths::tilde(path);
    let parts: Vec<&str> = full.split('/').filter(|part| !part.is_empty()).collect();
    let mut out = vec![SharedString::from(full.clone())];
    if parts.len() > 2 {
        out.push(format!("…/{}", parts[parts.len() - 2..].join("/")).into());
    }
    if let Some(last) = parts.last().filter(|last| **last != full) {
        out.push(SharedString::from(last.to_string()));
    }
    out
}

/// The longest of `variants` that fits the room it is given, measured as it
/// is laid out; nothing when even the shortest does not fit.
fn fitted(variants: Vec<SharedString>, tint: gpui::Hsla) -> impl IntoElement {
    let scale = |design: f32, window: &Window| window.rem_size() * (design / theme::zoom::BASE);
    gpui::canvas(
        move |bounds, window, _| {
            let font_size = scale(PATH, window);
            variants.iter().find_map(|text| {
                let mut font = gpui::font(theme::look::font());
                font.weight = theme::look::weight();
                let run = gpui::TextRun {
                    len: text.len(),
                    font,
                    color: tint,
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let line = window
                    .text_system()
                    .shape_line(text.clone(), font_size, &[run], None);
                (line.width <= bounds.size.width).then_some(line)
            })
        },
        move |bounds, line, window, cx| {
            let Some(line) = line else {
                return;
            };
            let height = scale(PATH_LINE, window);
            let origin = gpui::point(
                bounds.origin.x,
                bounds.origin.y + (bounds.size.height - height) / 2.,
            );
            let _ = line.paint(origin, height, gpui::TextAlign::Left, None, window, cx);
        },
    )
    .flex_1()
    .min_w_0()
    .h_full()
}

/// The path at the width of its longest form, shortening as room runs out,
/// so what follows it sits beside it.
fn sized_path(variants: Vec<SharedString>, tint: Hsla) -> Div {
    let full = variants.first().cloned().unwrap_or_default();
    div()
        .relative()
        .min_w_0()
        .flex_shrink_1()
        .h_full()
        .flex()
        .items_center()
        .child(
            div()
                .invisible()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_size(zpx(PATH))
                .child(full),
        )
        .child(
            div()
                .absolute()
                .inset_0()
                .flex()
                .child(fitted(variants, tint)),
        )
}

/// A pane's bezel and outline. The outline is left clear while it breathes.
fn pane_frame(breathing: bool) -> Div {
    div()
        .relative()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .flex()
        .flex_col()
        .overflow_hidden()
        .p(zpx(BEZEL))
        .when(theme::look::opacity() >= 1., |frame| {
            frame.bg(token::chrome())
        })
        .rounded(pane_zpx(radius::XL))
        .border(line())
        .border_color(if breathing {
            gpui::transparent_black()
        } else {
            token::border()
        })
}

/// The focused pane's thicker outline, drawn over the frame so focus
/// never moves the terminal.
pub(crate) fn focus_ring() -> impl IntoElement {
    div()
        .absolute()
        .inset_0()
        .rounded(pane_zpx(radius::XL))
        .border(zpx(1.5))
        .border_color(token::focus_ring())
}

/// Over the pane a drop would swap with, tinted in the accent.
fn drop_mark() -> impl IntoElement {
    div()
        .absolute()
        .inset_0()
        .rounded(pane_zpx(radius::XL))
        .bg(Tone::Accent.tint_strong())
        .border(zpx(2.))
        .border_color(token::focus_ring())
}

/// Where a split would put the dragged pane: its whole new place in the tab.
fn split_preview(rect: tabs::Rect) -> impl IntoElement {
    div()
        .absolute()
        .left(relative(rect.x))
        .top(relative(rect.y))
        .w(relative(rect.w))
        .h(relative(rect.h))
        .p(zpx(INSET))
        .child(drop_mark())
}

#[cfg(test)]
mod tests {
    use super::{Axis, new_pane_axis, places};
    use std::path::Path;

    #[test]
    fn a_new_pane_opens_where_the_setting_says() {
        let (wide, tall) = (Some((800., 400.)), Some((400., 800.)));
        assert_eq!(new_pane_axis("right", tall), Axis::Row);
        assert_eq!(new_pane_axis("below", wide), Axis::Column);
        assert_eq!(new_pane_axis("auto", wide), Axis::Row);
        assert_eq!(new_pane_axis("auto", tall), Axis::Column);
        assert_eq!(new_pane_axis("auto", None), Axis::Row);
    }

    #[test]
    fn places_shorten_from_the_full_path_to_the_folder() {
        let all = |path: &str| -> Vec<String> {
            places(Path::new(path))
                .into_iter()
                .map(|place| place.to_string())
                .collect()
        };
        assert_eq!(
            all("/srv/a/b/limora"),
            ["/srv/a/b/limora", "…/b/limora", "limora"]
        );
        assert_eq!(all("/tmp"), ["/tmp", "tmp"]);
        assert_eq!(all("/"), ["/"]);
    }
}
