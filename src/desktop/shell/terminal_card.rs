//! The terminal card: tabs on top, then the pane.
//!
//! The tab bar is a recessed track of outlined folder tabs. Every tab keeps
//! its outline; the active one brightens it and takes the pane's colour,
//! opening into the pane over the track's bottom line. Switching changes only
//! colours, never sizes, weights, or outlines, so nothing moves; the new tab's
//! fill and the pane fade in. Tabs shrink to
//! `TAB_MIN` before the strip scrolls; the wheel scrolls it sideways and `+`
//! stays in reach.
//!
//! A tab shows its layout as a small glyph with the focused pane filled, the
//! focused pane's name, and how many panes it holds.
use super::{
    Rename, Shell,
    tabs::{Rect, Tab},
};
use crate::desktop::{
    components::{card, frame, hover_button, keep_focus, line, zpx},
    theme::{self, color, icon, size},
};
use gpui::{
    Animation, AnimationExt, AnyElement, ClickEvent, Context, Div, InteractiveElement, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div, ease_in_out,
    prelude::FluentBuilder, relative,
};
use std::time::Duration;

/// Space above the tabs, so the active one reads as a raised folder tab.
const LIFT: f32 = 6.;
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
        let split = self
            .active_tab()
            .map(|index| &self.tabs[index])
            .filter(|tab| tab.panes().len() > 1);
        let pane = match (&self.terminal, split) {
            (Some(_), Some(tab)) => self.pane_area(tab, cx),
            (Some(terminal), None) => self
                .lone_pane(terminal.clone(), focused)
                .with_animation(
                    // A pane held back for its first redraw fades in once shown.
                    SharedString::from(format!(
                        "pane-{}-{}",
                        self.focus,
                        terminal.read(cx).revealed()
                    )),
                    Animation::new(SWITCH).with_easing(ease_in_out),
                    |pane, delta| pane.opacity(0.4 + 0.6 * delta),
                )
                .into_any_element(),
            (None, _) => self.empty_pane(cx).into_any_element(),
        };
        // Framed like the sidebar and Files; focus shows on the pane itself.
        let body = card(false).child(self.tab_bar(cx)).child(pane);
        frame(false, body).flex_1().min_w_0()
    }

    fn tab_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let tabs: Vec<_> = self
            .space_tabs()
            .into_iter()
            .map(|index| self.tab(index, cx))
            .collect();
        // The strip asks for every tab at full width; tabs shrink only when
        // the bar runs out of room.
        let count = tabs.len() as f32;
        let wanted = count * size::TAB + (count - 1.).max(0.) * TAB_GAP;
        keep_focus(div())
            .relative()
            .h(zpx(size::HEADER))
            .flex_none()
            .flex()
            .items_end()
            .pl(zpx(LIFT))
            .pr(zpx(10.))
            .gap(zpx(4.))
            .bg(color(theme::APP))
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .h(line())
                    .bg(color(theme::BORDER)),
            )
            .when(!self.sidebar, |bar| {
                bar.child(control(self.action_button(
                    "show-sidebar",
                    icon::SIDEBAR,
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
                    .h(zpx(size::HEADER - LIFT))
                    .flex_basis(zpx(wanted))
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
                cx,
                |this, window, cx| this.new_tab(window, cx),
            )))
            .child(div().flex_1())
            .when(!self.files, |bar| {
                bar.child(control(self.action_button(
                    "show-files",
                    icon::FILE,
                    cx,
                    |this, _, cx| {
                        this.files = true;
                        cx.notify();
                    },
                )))
            })
    }

    /// One tab. Its outline is always drawn; only colours follow the focus.
    fn tab(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let tab = &self.tabs[index];
        let active = tab.contains(&self.focus);
        let key = tab.id;
        let id = SharedString::from(format!("tab-{key}"));
        let selector = tab.focus.clone();
        let count = tab.panes().len();
        div()
            .id(id.clone())
            .group(id.clone())
            .relative()
            .h_full()
            .flex_basis(zpx(size::TAB))
            .flex_shrink_1()
            .min_w(zpx(size::TAB_MIN))
            .pl(zpx(12.))
            .pr(zpx(8.))
            .flex()
            .items_center()
            .gap(zpx(8.))
            .rounded_t(zpx(size::CONTROL_RADIUS))
            .cursor_pointer()
            .text_size(zpx(size::SMALL))
            .when(active, |tab| tab.child(fill(key)))
            .when(!active, |tab| {
                tab.hover(|tab| tab.bg(color(theme::TEXT).opacity(0.04)))
            })
            .child(outline(active))
            .child(layout_glyph(tab, active))
            .child(self.tab_name(&selector, active, cx))
            .when(count > 1, |tab| tab.child(count_chip(count)))
            .child(
                hover_button(
                    SharedString::from(format!("close-tab-{key}")),
                    id,
                    icon::CLOSE,
                    active,
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    if let Some(index) = this.tabs.iter().position(|tab| tab.id == key) {
                        this.close_tab(index, window, cx);
                    }
                })),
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
        let name = self.pane_title(selector);
        div()
            .flex_1()
            .min_w_0()
            .truncate()
            .text_color(color(if active { theme::TEXT } else { theme::MUTED }))
            .child(name)
            .into_any_element()
    }
}

/// Glyph size in design pixels, and the most panes it draws one by one.
const GLYPH: (f32, f32) = (22., 16.);
const GLYPH_CELLS: usize = 4;

/// The tab's layout in miniature, its focused pane filled in the accent.
/// Past four panes only the frame shows; the count says how many.
fn layout_glyph(tab: &Tab, active: bool) -> Div {
    let (width, height) = GLYPH;
    let frame_tint = color(if active { theme::MUTED } else { theme::FAINT });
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
            div()
                .relative()
                .size_full()
                .children(cells.map(|(pane, rect)| glyph_cell(rect, pane == tab.focus, active))),
        )
}

/// One pane of a layout glyph, as shares of the glyph's inner box so it
/// scales with the frame.
fn glyph_cell(rect: Rect, focus: bool, active: bool) -> Div {
    let fill = match (focus, active) {
        (true, true) => color(theme::ACCENT),
        (true, false) => color(theme::ACCENT).opacity(0.6),
        (false, _) => color(theme::FAINT).opacity(0.7),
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

/// How many panes a tab holds.
fn count_chip(count: usize) -> Div {
    div()
        .flex_none()
        .px(zpx(6.))
        .rounded(zpx(9.))
        .bg(color(theme::TEXT).opacity(0.08))
        .font_family(theme::MONO)
        .text_size(zpx(size::LABEL))
        .line_height(zpx(18.))
        .text_color(color(theme::SUBTLE))
        .child(count.to_string())
}

/// The active tab's pane-coloured fill, behind its content. A layer rather
/// than the tab's own background, so it fades in without touching the outline.
fn fill(id: u64) -> impl IntoElement {
    div()
        .absolute()
        .inset_0()
        .rounded_t(zpx(size::CONTROL_RADIUS))
        .bg(color(theme::PANE))
        .with_animation(
            SharedString::from(format!("fill-{id}")),
            Animation::new(SWITCH).with_easing(ease_in_out),
            |fill, delta| fill.opacity(delta),
        )
}

/// Every tab's left, top, and right edges; brighter on the active tab.
fn outline(active: bool) -> impl IntoElement {
    let edge = color(theme::BORDER);
    div()
        .absolute()
        .inset_0()
        .rounded_t(zpx(size::CONTROL_RADIUS))
        .border_l(line())
        .border_t(line())
        .border_r(line())
        .border_color(if active { edge } else { edge.opacity(0.5) })
}

/// Centres a header button on the tab labels; the bar aligns tabs to its
/// bottom edge.
fn control(button: impl IntoElement) -> impl IntoElement {
    div()
        .h(zpx(size::HEADER - LIFT))
        .flex()
        .items_center()
        .child(button)
}
