//! The terminal card: tabs on top, then the pane.
//!
//! The tab bar sits flat on the card like the sidebar's and Files' headers.
//! A tab shows its layout as a small glyph with the focused pane filled, the
//! focused pane's name, and how many panes it holds.
use crate::desktop::{
    files::drag::DraggedFile,
    shell::{
        Rename, Shell,
        chrome::{drag_region, lights_room},
        layout::DraggedEdge,
    },
    tabs::{self, Rect, Tab, menu::TabMenu},
    ui::{
        components::{count_badge, dot, hover_button, keep_focus, line, panel, zpx},
        theme::{
            self, hue, icon, radius, size, space,
            token::{self, Tone},
        },
    },
};
use gpui::{
    Animation, AnimationExt, AnyElement, ClickEvent, Context, Div, InteractiveElement, IntoElement,
    MouseButton, MouseDownEvent, ParentElement, SharedString, StatefulInteractiveElement, Styled,
    Window, div, ease_in_out, prelude::FluentBuilder, relative, svg,
};
use std::time::Duration;

const TAB_HEIGHT: f32 = 32.;
pub(crate) const TAB_TOP: f32 = 8.;
/// Space between tabs.
pub(crate) const TAB_GAP: f32 = 10.;
/// How long a newly active tab and its pane take to fade in.
const SWITCH: Duration = Duration::from_millis(160);

impl Shell {
    pub(crate) fn terminal_card(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let focused = self.terminal_focused(window, cx);
        // Every tab's panes get headers, a lone pane's too.
        let tab = self.active_tab().map(|index| &self.tabs[index]);
        // A file pane draws at once; a terminal waits for its first frame.
        let revealed = match &self.terminal {
            Some(_) => Some(self.shown().is_some_and(|pane| pane.revealed)),
            None => self.editors.contains_key(&self.focus).then_some(true),
        };
        let pane = match (revealed, tab) {
            (Some(revealed), Some(tab)) => div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .child(self.pane_area(tab, cx))
                .with_animation(
                    // A pane held back for its first redraw fades in once shown.
                    // Keyed by tab, so moving focus between its panes never
                    // restarts the fade.
                    SharedString::from(format!("tab-{}-{revealed}", tab.id)),
                    Animation::new(SWITCH).with_easing(ease_in_out),
                    |pane, delta| pane.opacity(0.4 + 0.6 * delta),
                )
                .into_any_element(),
            // Not yet in a tab: the bare pane until the next refresh.
            (Some(revealed), None) if let Some(terminal) = &self.terminal => self
                .lone_pane(terminal.clone(), focused)
                .with_animation(
                    // A pane held back for its first redraw fades in once shown.
                    SharedString::from(format!("pane-{}-{revealed}", self.focus)),
                    Animation::new(SWITCH).with_easing(ease_in_out),
                    |pane, delta| pane.opacity(0.4 + 0.6 * delta),
                )
                .into_any_element(),
            _ => self.empty_pane(cx).into_any_element(),
        };
        // Docked like the sidebar and Files; focus shows on the pane itself.
        panel()
            .bg(self.center_fill())
            .child(self.tab_bar(window, cx))
            .child(pane)
            .flex_1()
            .min_w_0()
    }

    /// The fill behind the terminals, which draw no background of their own:
    /// a step lighter than the side panels.
    pub(crate) fn center_fill(&self) -> gpui::Hsla {
        let opacity = theme::look::opacity();
        // Translucent panes take their one fill here, so stacked fills
        // don't add up to opaque.
        if opacity < 1. {
            theme::terminal_background().opacity(opacity)
        } else {
            token::backdrop()
        }
    }

    /// Behind terminal text, per Colors → Background; none while translucent,
    /// where `center_fill` shows through.
    pub(crate) fn screen_fill(&self) -> Option<gpui::Hsla> {
        (theme::look::opacity() >= 1.).then(theme::terminal_background)
    }

    fn tab_bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tabs: Vec<_> = self
            .space_tabs()
            .into_iter()
            .map(|index| self.tab(index, cx))
            .collect();
        keep_focus(div())
            .relative()
            .bg(token::chrome())
            .h(zpx(size::HEADER))
            .flex_none()
            .flex()
            .items_center()
            .px(zpx(space::S8))
            .gap(zpx(space::S4))
            .child(bar_line())
            .on_drag_move(cx.listener(|this, event, _, cx| this.drag_file_off_strip(event, cx)))
            .on_drop(cx.listener(|this, dragged: &DraggedFile, window, cx| {
                this.drop_file_on_strip(dragged, window, cx)
            }))
            .children(lights_room(window).filter(|_| {
                // The panel on the left, when shown, holds them instead.
                if self.on_left(DraggedEdge::Sidebar) {
                    !self.sidebar
                } else {
                    !self.files
                }
            }))
            .when(!self.sidebar, |bar| {
                bar.child(control(self.action_button(
                    "show-sidebar",
                    icon::SIDEBAR,
                    self.key_tip("Show sidebar", "keys.sidebar"),
                    cx,
                    |this, _, cx| {
                        this.sidebar = true;
                        cx.notify();
                    },
                )))
            })
            .child(
                div()
                    .id("tabs")
                    .h_full()
                    .items_end()
                    .min_w_0()
                    .flex_shrink_1()
                    .flex()
                    .px(zpx(TAB_GAP))
                    .gap(zpx(TAB_GAP))
                    .overflow_x_scroll()
                    .track_scroll(&self.tab_scroll)
                    .children(tabs),
            )
            .child(level_with_tabs(self.new_tab_button(cx)))
            .child(drag_region(div().flex_1().h_full().on_drag_move(
                cx.listener(|this, event, _, cx| this.drag_file_past_tabs(event, cx)),
            )))
            .when(!self.files, |bar| {
                bar.child(control(self.action_button(
                    "show-files",
                    icon::PANEL,
                    self.key_tip("Show files", "keys.files"),
                    cx,
                    |this, _, cx| {
                        this.files = true;
                        cx.notify();
                    },
                )))
            })
            // With Files shown, the controls sit at the end of its header.
            .children(self.window_controls(window, cx).filter(|_| !self.files))
    }

    fn tab(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let tab = &self.tabs[index];
        let active = tab.contains(&self.focus);
        let key = tab.id;
        let id = SharedString::from(format!("tab-{key}"));
        let selector = tab.focus.clone();
        let count = tab.panes().len();
        let pinned = tab.pinned;
        let hover = TabFills::of(tab).hover;
        let element = tab_face(tab, active)
            .id(id.clone())
            .group(id.clone())
            .flex_shrink_1()
            .h(zpx(size::HEADER - TAB_TOP))
            .rounded_b(gpui::px(0.))
            .when(active, |tab| connected(tab, token::backdrop()))
            .when(!active, |tab| tab.hover(move |tab| tab.bg(hover)))
            .child(self.tab_name(&selector, active, cx))
            .children(self.approve_mark(&selector))
            .when(count > 1, |tab| tab.child(count_badge(count, None)))
            .child(self.tab_slot(index, active, &id, cx));
        let element = if pinned {
            element
        } else {
            // Middle click closes, as the close button does.
            element.on_mouse_up(
                MouseButton::Middle,
                cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.end_tabs(vec![key], window, cx);
                }),
            )
        };
        let element = self
            .tab_drag_target(element, index, cx)
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.close_menus();
                    this.tab_menu = Some(TabMenu {
                        tab: key,
                        at: event.position,
                    });
                    cx.notify();
                }),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                let session = this.snapshot.session(&selector).map(|(_, s)| s.clone());
                match (event.click_count() >= 2, session) {
                    (true, Some(session)) => this.start_rename(&session, window, cx),
                    (true, None) => {}
                    (false, _) => this.open(selector.clone(), window, cx),
                }
            }));
        if !active {
            return element.into_any_element();
        }
        div()
            .relative()
            .flex()
            .flex_shrink_1()
            .child(element)
            .child(flare(true, token::backdrop()))
            .child(flare(false, token::backdrop()))
            .into_any_element()
    }

    fn tab_slot(
        &self,
        index: usize,
        active: bool,
        group: &SharedString,
        cx: &mut Context<Self>,
    ) -> Div {
        let tab = &self.tabs[index];
        let key = tab.id;
        let light = (!active).then(|| self.tab_light(index, cx)).flatten();
        let shown = active || (tab.pinned && light.is_none());
        let button = if tab.pinned {
            hover_button(
                SharedString::from(format!("unpin-tab-{key}")),
                group.clone(),
                icon::PIN,
                shown,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                tabs::set_pinned(&mut this.tabs, key, false);
                cx.notify();
            }))
        } else {
            hover_button(
                SharedString::from(format!("close-tab-{key}")),
                group.clone(),
                icon::CLOSE,
                shown,
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.end_tabs(vec![key], window, cx);
            }))
        };
        lit_button(light, group.clone(), button)
    }

    /// The focused pane's name, or the rename field while it is renamed.
    fn tab_name(&self, selector: &str, active: bool, cx: &mut Context<Self>) -> AnyElement {
        if let Some(field) = self.rename_field(&Rename::Tab(selector.to_owned()), cx) {
            // Asking for a whole tab widens the tab to its limit; the field
            // then shrinks to what the glyph and buttons leave.
            return field.w(zpx(size::TAB)).into_any_element();
        }
        tab_label(
            self.pane_title(selector),
            active,
            self.unsaved(selector, cx),
        )
        .into_any_element()
    }
}

/// A tab's box, fill and layout glyph, shared by the strip and the drag
/// preview; the label and buttons follow.
pub(crate) fn tab_face(tab: &Tab, active: bool) -> Div {
    let tint = tab.color.map(|tint| hue(tint.rgb()));
    let fills = TabFills::of(tab);
    div()
        .relative()
        .h(zpx(TAB_HEIGHT))
        .max_w(zpx(size::TAB))
        .min_w(zpx(size::TAB_MIN))
        .pl(zpx(space::S12))
        .pr(zpx(space::S8))
        .flex()
        .items_center()
        .gap(zpx(space::S8))
        .rounded(zpx(radius::MD))
        .text_size(zpx(size::SMALL))
        .when(active, |tab| tab.bg(fills.active))
        .when(!active, |tab| {
            tab.when_some(fills.resting, |tab, fill| tab.bg(fill))
        })
        .child(layout_glyph(tab, active, tint))
}

/// The active tab, joined to what is under it, which `fill` matches.
pub(crate) fn connected(tab: gpui::Stateful<Div>, fill: gpui::Hsla) -> gpui::Stateful<Div> {
    tab.bg(fill)
        .rounded_t(zpx(radius::LG))
        .border_t(line())
        .border_l(line())
        .border_r(line())
        .border_color(token::border())
}

pub(crate) fn flare(left: bool, under: gpui::Hsla) -> Div {
    let size = zpx(radius::LG);
    let (fill, stroke) = if left {
        (icon::FLARE_LEFT_FILL, icon::FLARE_LEFT_LINE)
    } else {
        (icon::FLARE_RIGHT_FILL, icon::FLARE_RIGHT_LINE)
    };
    let shape = |path, tint| svg().path(path).absolute().size(size).text_color(tint);
    div()
        .absolute()
        .bottom_0()
        .size(size)
        .when(left, |flare| flare.left(-size).ml(line()))
        .when(!left, |flare| flare.right(-size).mr(line()))
        .child(shape(fill, under))
        .child(shape(stroke, token::border()))
}

/// A tab's backgrounds: a coloured tab takes its colour, others the text's.
struct TabFills {
    active: gpui::Hsla,
    /// Only a coloured tab is tinted at rest.
    resting: Option<gpui::Hsla>,
    hover: gpui::Hsla,
}

impl TabFills {
    fn of(tab: &Tab) -> Self {
        match tab.color.map(|tint| hue(tint.rgb())) {
            Some(tint) => Self {
                active: tint.opacity(0.16),
                resting: Some(tint.opacity(0.07)),
                hover: tint.opacity(0.12),
            },
            None => {
                let text = token::text();
                Self {
                    active: text.opacity(0.08),
                    resting: None,
                    hover: text.opacity(0.04),
                }
            }
        }
    }
}

/// A tab's name, with a dot while its file has unsaved edits.
pub(crate) fn tab_label(name: String, active: bool, unsaved: bool) -> Div {
    div()
        .flex_shrink_1()
        .min_w_0()
        .flex()
        .items_center()
        .gap(zpx(space::S6))
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_color(if active {
                    token::text()
                } else {
                    token::text_muted()
                })
                .child(name),
        )
        .when(unsaved, |name| {
            name.child(dot(Tone::Warm.solid()).size(zpx(7.)))
        })
}

/// Glyph size in design pixels, and the most panes it draws one by one.
const GLYPH: (f32, f32) = (22., 16.);
const GLYPH_CELLS: usize = 4;

/// The tab's layout in miniature, its focused pane filled in the accent or
/// the tab's colour. Past four panes only the frame shows; the count says
/// how many.
fn layout_glyph(tab: &Tab, active: bool, tint: Option<gpui::Hsla>) -> Div {
    let (width, height) = GLYPH;
    let frame_tint = match tint {
        Some(tint) => tint.opacity(if active { 0.9 } else { 0.6 }),
        None => {
            if active {
                token::text_muted()
            } else {
                token::text_faint()
            }
        }
    };
    let outline = tab.outline();
    let cells = (outline.len() <= GLYPH_CELLS)
        .then_some(outline)
        .into_iter()
        .flatten();
    div()
        .relative()
        .w(zpx(width))
        .h(zpx(height))
        .flex_none()
        .rounded(zpx(radius::Radius(3.)))
        .border(zpx(1.5))
        .border_color(frame_tint)
        .p(zpx(0.5))
        .child(
            div().relative().size_full().children(
                cells.map(|(pane, rect)| glyph_cell(rect, pane == tab.focus, active, tint)),
            ),
        )
}

/// One pane of a layout glyph, as shares of the glyph's inner box so it
/// scales with the frame.
fn glyph_cell(rect: Rect, focus: bool, active: bool, tint: Option<gpui::Hsla>) -> Div {
    let accent = tint.unwrap_or(Tone::Accent.solid());
    let fill = match (focus, active) {
        (true, true) => accent,
        (true, false) => accent.opacity(0.6),
        (false, _) => token::text_faint().opacity(0.7),
    };
    div()
        .absolute()
        .left(relative(rect.x))
        .top(relative(rect.y))
        .w(relative(rect.w))
        .h(relative(rect.h))
        .p(zpx(0.5))
        .child(div().size_full().rounded(zpx(radius::Radius(1.))).bg(fill))
}

/// A tab's last button; `light` shows in its place until `group` is hovered.
pub(crate) fn lit_button(
    light: Option<gpui::Hsla>,
    group: SharedString,
    button: impl IntoElement,
) -> Div {
    div()
        .relative()
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .when_some(light, |slot, tint| {
            slot.child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .group_hover(group, |light| light.opacity(0.))
                    .child(dot(tint).size(zpx(7.))),
            )
        })
        .child(button)
}

pub(crate) fn bar_line() -> Div {
    div()
        .absolute()
        .left_0()
        .right_0()
        .bottom_0()
        .h(line())
        .bg(token::border())
}

pub(crate) fn level_with_tabs(button: impl IntoElement) -> Div {
    div()
        .h_full()
        .pt(zpx(TAB_TOP))
        .flex()
        .items_center()
        .child(button)
}

/// A header button, centred in the bar.
fn control(button: impl IntoElement) -> impl IntoElement {
    div().h_full().flex().items_center().child(button)
}
