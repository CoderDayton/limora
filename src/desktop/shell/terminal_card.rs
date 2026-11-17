//! The terminal card: tabs on top, then the pane.
//!
//! The tab bar sits flat on the card like the sidebar's and Files' headers.
//! Tabs are bare labels; the active one is a soft pill. Switching changes
//! only colours, so nothing moves, and the pane fades in. Tabs shrink to
//! `TAB_MIN` before the strip scrolls; each is as wide as its name, up to
//! `TAB`; the wheel scrolls it sideways and `+`
//! stays in reach.
//!
//! A tab shows its layout as a small glyph with the focused pane filled, the
//! focused pane's name, and how many panes it holds.
use super::{
    Rename, Shell,
    tab_menu::TabMenu,
    tabs::{self, Rect, Tab},
    window_chrome::drag_region,
};
use crate::desktop::{
    components::{count_badge, dot, hover_button, keep_focus, line, panel, zpx},
    file_drag::DraggedFile,
    theme::{
        color, icon, radius, size, space,
        token::{self, Tone},
    },
};
use gpui::{
    Animation, AnimationExt, AnyElement, ClickEvent, Context, Div, InteractiveElement, IntoElement,
    MouseButton, MouseDownEvent, ParentElement, SharedString, StatefulInteractiveElement, Styled,
    Window, div, ease_in_out, prelude::FluentBuilder, relative,
};
use std::time::Duration;

/// A tab's height inside the bar.
const TAB_HEIGHT: f32 = 32.;
/// Space between tabs.
const TAB_GAP: f32 = 4.;
/// How long a newly active tab and its pane take to fade in.
const SWITCH: Duration = Duration::from_millis(160);

impl Shell {
    pub(super) fn terminal_card(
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
    pub(super) fn center_fill(&self) -> gpui::Hsla {
        token::backdrop()
    }

    fn tab_bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tabs: Vec<_> = self
            .space_tabs()
            .into_iter()
            .map(|index| self.tab(index, cx))
            .collect();
        keep_focus(div())
            .relative()
            .bg(token::pane())
            .h(zpx(size::HEADER))
            .flex_none()
            .flex()
            .items_center()
            .px(zpx(space::S8))
            .gap(zpx(space::S4))
            .border_b(line())
            .border_color(token::border())
            .on_drag_move(cx.listener(|this, event, _, cx| this.drag_file_off_strip(event, cx)))
            .on_drop(cx.listener(|this, dragged: &DraggedFile, window, cx| {
                this.drop_file_on_strip(dragged, window, cx)
            }))
            .when(!self.sidebar, |bar| {
                bar.child(control(self.action_button(
                    "show-sidebar",
                    icon::SIDEBAR,
                    "Show sidebar",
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
                    .items_center()
                    .min_w_0()
                    .flex_shrink_1()
                    .flex()
                    .gap(zpx(TAB_GAP))
                    .overflow_x_scroll()
                    .track_scroll(&self.tab_scroll)
                    .children(tabs),
            )
            .child(control(self.action_button(
                "new-tab",
                icon::PLUS,
                "New tab",
                cx,
                |this, window, cx| this.new_tab(window, cx),
            )))
            .child(self.new_tab_agents(cx))
            .child(drag_region(div().flex_1().h_full().on_drag_move(
                cx.listener(|this, event, _, cx| this.drag_file_past_tabs(event, cx)),
            )))
            .when(!self.files, |bar| {
                bar.child(control(self.action_button(
                    "show-files",
                    icon::FILE,
                    "Show files",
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

    /// One tab. Its outline is always drawn; only colours follow the focus.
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
            .when(!active, |tab| tab.hover(move |tab| tab.bg(hover)))
            .child(self.tab_name(&selector, active, cx))
            .children(
                self.tab_light(index, cx)
                    .map(|tint| dot(tint).size(zpx(7.))),
            )
            .when(count > 1, |tab| tab.child(count_badge(count, None)));
        let element = if pinned {
            // The pin stands in for the close button; clicking it unpins.
            element.child(
                hover_button(
                    SharedString::from(format!("unpin-tab-{key}")),
                    id.clone(),
                    icon::PIN,
                    true,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    tabs::set_pinned(&mut this.tabs, key, false);
                    cx.notify();
                })),
            )
        } else {
            element
                .child(
                    // Only the active tab has one; others close by middle
                    // click or their menu.
                    hover_button(
                        SharedString::from(format!("close-tab-{key}")),
                        id.clone(),
                        icon::CLOSE,
                        true,
                    )
                    // Hidden by state, not by a hover style: a style that
                    // shows it only at paint skips its layout and panics.
                    .when(!active, |button| button.hidden())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.end_tabs(vec![key], window, cx);
                    })),
                )
                // Middle click closes, as the close button does.
                .on_mouse_up(
                    MouseButton::Middle,
                    cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.end_tabs(vec![key], window, cx);
                    }),
                )
        };
        self.tab_drag_target(element, index, cx)
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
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
            }))
            .into_any_element()
    }

    /// The focused pane's name, or the rename field while it is renamed.
    fn tab_name(&self, selector: &str, active: bool, cx: &mut Context<Self>) -> AnyElement {
        if let Some(field) = self.rename_field(&Rename::Tab(selector.to_owned()), cx) {
            return field.flex_1().into_any_element();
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
pub(super) fn tab_face(tab: &Tab, active: bool) -> Div {
    let tint = tab.color.map(|tint| color(tint.rgb()));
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

/// A tab's backgrounds: a coloured tab takes its colour, others the text's.
struct TabFills {
    active: gpui::Hsla,
    /// Only a coloured tab is tinted at rest.
    resting: Option<gpui::Hsla>,
    hover: gpui::Hsla,
}

impl TabFills {
    fn of(tab: &Tab) -> Self {
        match tab.color.map(|tint| color(tint.rgb())) {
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
pub(super) fn tab_label(name: String, active: bool, unsaved: bool) -> Div {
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
        .rounded(zpx(3.))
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
        .child(div().size_full().rounded(zpx(1.)).bg(fill))
}

/// A header button, centred in the bar.
fn control(button: impl IntoElement) -> impl IntoElement {
    div().h_full().flex().items_center().child(button)
}
