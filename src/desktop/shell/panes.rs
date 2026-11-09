//! A tab's panes on screen, tiled or on a scrolling strip, each with a header
//! that names its program and drags it to another place in the tab.
use super::{
    Shell,
    format::{program_badge, state_tint},
    tabs::{self, Axis, Layout, Mode, Tab},
};
use crate::desktop::{
    PaneCommand,
    components::{dot, glyph, line, zpx},
    paths,
    theme::{self, color, icon, size},
    workspace::State,
};
use gpui::{
    AnyElement, AppContext, ClickEvent, Context, Div, DragMoveEvent, InteractiveElement,
    IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Window,
    div, prelude::FluentBuilder, relative,
};

/// Space around and between panes.
const INSET: f32 = 3.;
const HEADER: f32 = 34.;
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
pub(super) struct DraggedDivider {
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

/// The pane being dragged by its header; GPUI draws it under the pointer.
#[derive(Clone)]
pub(super) struct DraggedPane {
    selector: String,
    title: String,
}

impl Render for DraggedPane {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .h(zpx(HEADER))
            .px(zpx(12.))
            .flex()
            .items_center()
            .rounded(zpx(size::CONTROL_RADIUS))
            .bg(color(theme::RAISED))
            .border(line())
            .border_color(color(theme::ACCENT))
            .shadow_lg()
            .opacity(0.95)
            .font_family(theme::SANS)
            .font_weight(theme::UI_WEIGHT)
            .text_size(zpx(size::SMALL))
            .text_color(color(theme::TEXT))
            .child(self.title.clone())
    }
}

impl Shell {
    /// The active tab's panes, each under its header.
    pub(super) fn pane_area(&self, tab: &Tab, cx: &mut Context<Self>) -> AnyElement {
        let area = div().flex_1().min_h_0().p(zpx(INSET));
        // A maximized pane fills the tab until restored.
        if let Some(pane) = self.maximized.as_deref().filter(|pane| tab.contains(pane)) {
            return area
                .flex()
                .child(self.pane_cell(pane, cx).flex_1())
                .into_any_element();
        }
        match tab.mode {
            Mode::Tiled => area
                .flex()
                .child(self.tiled(tab.id, &tab.layout, Vec::new(), cx))
                .into_any_element(),
            Mode::Scrolling => area
                .child(
                    div()
                        .on_children_prepainted(self.reveal_column(tab))
                        .id("pane-strip")
                        .size_full()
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
        let id = SharedString::from(format!("divider-{tab}-{path:?}-{index}"));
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
    pub(super) fn lone_pane(&self, pane: impl IntoElement, focused: bool) -> Div {
        div().flex_1().min_h_0().p(zpx(2. * INSET)).flex().child(
            pane_frame(focused)
                .relative()
                .child(pane)
                .when(focused, |frame| frame.child(focus_ring())),
        )
    }

    /// One pane: its header over its terminal, outlined in the accent while
    /// focused. A pane being dragged over shows where a drop lands.
    fn pane_cell(&self, selector: &str, cx: &mut Context<Self>) -> Div {
        let focused = selector == self.focus;
        let view = self.panes.get(selector).map(|pane| pane.view.clone());
        let drop = cx.has_active_drag() && self.pane_drop.as_deref() == Some(selector);
        let (target, dropped_on) = (selector.to_owned(), selector.to_owned());
        div().min_w_0().min_h_0().p(zpx(INSET)).flex().child(
            pane_frame(focused)
                .id(SharedString::from(format!("pane-{selector}")))
                .relative()
                .child(self.pane_header(selector, focused, cx))
                .child(div().flex_1().min_h_0().children(view))
                .when(drop, |cell| cell.child(drop_mark()))
                .when(focused, |cell| cell.child(focus_ring()))
                .on_drag_move(
                    cx.listener(move |this, event, _, cx| this.drag_over_pane(&target, event, cx)),
                )
                .on_drop(cx.listener(move |this, dragged: &DraggedPane, window, cx| {
                    this.drop_pane(dragged, &dropped_on, window, cx)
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
        };
        let group = SharedString::from(format!("pane-head-{selector}"));
        div()
            .id(group.clone())
            .group(group.clone())
            .relative()
            .h(zpx(HEADER))
            .flex_none()
            .pl(zpx(10.))
            .pr(zpx(4.))
            .flex()
            .items_center()
            .gap(zpx(8.))
            .border_b(line())
            .border_color(color(theme::BORDER).opacity(0.7))
            .cursor_grab()
            .text_size(zpx(size::LABEL))
            .children(session.map(|session| program_badge(session, 14.)))
            .child(
                div()
                    .flex_none()
                    .max_w(relative(0.5))
                    .truncate()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(color(if focused { theme::TEXT } else { theme::SUBTLE }))
                    .child(title),
            )
            .child(fitted(
                session.map(|s| places(&s.cwd)).unwrap_or_default(),
                color(theme::MUTED).opacity(0.75),
            ))
            .when_some(
                session.filter(|s| s.state != State::Live),
                |head, session| head.child(dot(state_tint(session.state))),
            )
            .child(
                self.head_buttons(selector, cx)
                    .opacity(0.)
                    .group_hover(group, |buttons| buttons.opacity(1.)),
            )
            .on_click(cx.listener(move |this, _, window, cx| this.open(open.clone(), window, cx)))
            .when(self.renaming.is_none(), |head| {
                head.on_drag(dragged, |dragged, _, _, cx| {
                    let dragged = dragged.clone();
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
                gpui::linear_color_stop(self.center_fill().opacity(0.), 0.),
                gpui::linear_color_stop(self.center_fill(), 1.),
            ));
        div()
            .absolute()
            .top_0()
            .bottom_0()
            .right(zpx(4.))
            .pl(zpx(6.))
            .bg(self.center_fill())
            .flex()
            .items_center()
            .gap(zpx(4.))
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
            .id(SharedString::from(format!("pane-{name}-{selector}")))
            .size(zpx(26.))
            .flex_none()
            .rounded(zpx(7.))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(|button| button.bg(color(theme::TEXT).opacity(0.08)))
            .child(glyph(mark, 17., color(theme::MUTED)))
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.open(pane.clone(), window, cx);
                action(this, window, cx);
            }))
    }

    /// A pane's name: its session's label, or its program's title before the
    /// snapshot knows it.
    pub(super) fn pane_title(&self, selector: &str) -> String {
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
        cx: &mut Context<Self>,
    ) {
        if !event.bounds.contains(&event.event.position) {
            return;
        }
        let spot = (event.drag(cx).selector != target).then(|| target.to_owned());
        if self.pane_drop != spot {
            self.pane_drop = spot;
            cx.notify();
        }
    }

    fn drop_pane(
        &mut self,
        dragged: &DraggedPane,
        target: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pane_drop = None;
        if let Some(index) = self.active_tab()
            && self.tabs[index].move_pane(&dragged.selector, target)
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

/// A folder from most to least detailed: `~/a/b/limora`, `…/b/limora`,
/// `limora`.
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
                let mut font = gpui::font(theme::SANS);
                font.weight = theme::UI_WEIGHT;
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

/// A pane's rounded outline, in the accent while focused.
fn pane_frame(focused: bool) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .flex()
        .flex_col()
        .overflow_hidden()
        .rounded(zpx(size::CONTROL_RADIUS))
        .border(line())
        .border_color(if focused {
            color(theme::ACCENT).opacity(0.7)
        } else {
            color(theme::BORDER)
        })
}

/// The focused pane's thicker outline, drawn over the frame so focus
/// never moves the terminal.
fn focus_ring() -> impl IntoElement {
    div()
        .absolute()
        .inset_0()
        .rounded(zpx(size::CONTROL_RADIUS))
        .border(zpx(1.5))
        .border_color(color(theme::ACCENT).opacity(0.7))
}

/// Over the pane whose place a drop would take, tinted in the accent.
fn drop_mark() -> impl IntoElement {
    div()
        .absolute()
        .inset_0()
        .rounded(zpx(size::CONTROL_RADIUS))
        .bg(color(theme::ACCENT).opacity(0.18))
        .border(zpx(2.))
        .border_color(color(theme::ACCENT).opacity(0.8))
}

#[cfg(test)]
mod tests {
    use super::places;
    use std::path::Path;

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
