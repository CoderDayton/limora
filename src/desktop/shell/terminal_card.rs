//! The terminal card: tabs on top, then the pane.
//!
//! The tab bar is a recessed track of outlined folder tabs. Every tab keeps
//! its outline; the active one brightens it and takes the pane's colour,
//! opening into the pane over the track's bottom line. Switching changes only
//! colours, never sizes, weights, or outlines, so nothing moves; the new tab's
//! fill and the pane fade in. Tabs shrink to
//! `TAB_MIN` before the strip scrolls; the wheel scrolls it sideways and `+`
//! stays in reach.
use super::{Shell, format::state_tint};
use crate::desktop::{
    components::{card, frame, glyph, hover_button, keep_focus, line, zpx},
    theme::{self, color, icon, size},
    workspace::Session,
};
use gpui::{
    Animation, AnimationExt, AnyElement, ClickEvent, Context, InteractiveElement, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div, ease_in_out,
    prelude::FluentBuilder,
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
        let pane = match &self.terminal {
            Some(terminal) => div()
                .flex_1()
                .min_h_0()
                .child(terminal.clone())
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
            None => self.empty_pane(cx).into_any_element(),
        };
        let body = card(focused).child(self.tab_bar(cx)).child(pane);
        frame(focused, body).flex_1().min_w_0()
    }

    fn tab_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let tabs: Vec<_> = self
            .tab_sessions()
            .into_iter()
            .map(|session| self.tab(session, cx))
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
                    .flex_shrink()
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
    fn tab(&self, session: Session, cx: &mut Context<Self>) -> AnyElement {
        let active = self.is_focus(&session);
        let id = SharedString::from(format!("tab-{}", session.selector));
        let selector = session.selector.clone();
        let tint = state_tint(session.state);
        div()
            .id(id.clone())
            .group(id.clone())
            .relative()
            .h_full()
            .flex_basis(zpx(size::TAB))
            .flex_shrink()
            .min_w(zpx(size::TAB_MIN))
            .pl(zpx(12.))
            .pr(zpx(8.))
            .flex()
            .items_center()
            .gap(zpx(8.))
            .rounded_t(zpx(size::CONTROL_RADIUS))
            .cursor_pointer()
            .text_size(zpx(size::SMALL))
            .when(active, |tab| tab.child(fill(&session.selector)))
            .when(!active, |tab| {
                tab.hover(|tab| tab.bg(color(theme::TEXT).opacity(0.04)))
            })
            .child(outline(active))
            .child(glyph(
                icon::TERMINAL,
                size::ICON_SMALL,
                if active { tint } else { tint.opacity(0.7) },
            ))
            .child(self.tab_name(&session, active, cx))
            .child(
                hover_button(
                    SharedString::from(format!("close-{selector}")),
                    id,
                    icon::CLOSE,
                    active,
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.close_tab(selector.clone(), window, cx);
                })),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                if event.click_count() >= 2 {
                    this.start_rename(&session, window, cx);
                } else {
                    this.open(session.selector.clone(), window, cx);
                }
            }))
            .into_any_element()
    }

    /// Whether `session` is the focused one; focus may still be the session id
    /// given on the command line until the first refresh.
    fn is_focus(&self, session: &Session) -> bool {
        session.selector == self.focus || session.id == self.focus
    }

    /// Tab label, or the rename field while this tab is being renamed.
    fn tab_name(&self, session: &Session, active: bool, cx: &mut Context<Self>) -> AnyElement {
        let name = div().flex_1().min_w_0().truncate();
        match &self.renaming {
            Some((selector, draft)) if *selector == session.selector => name
                .track_focus(&self.rename_focus)
                .px(zpx(6.))
                .rounded(zpx(5.))
                .bg(color(theme::APP))
                .border(line())
                .border_color(color(theme::ACCENT))
                .on_key_down(
                    cx.listener(|this, event, window, cx| this.rename_key(event, window, cx)),
                )
                .child(format!("{draft}▏"))
                .into_any_element(),
            _ => name
                .text_color(color(if active { theme::TEXT } else { theme::MUTED }))
                .child(self.tab_label(session))
                .into_any_element(),
        }
    }
}

/// The active tab's pane-coloured fill, behind its content. A layer rather
/// than the tab's own background, so it fades in without touching the outline.
fn fill(selector: &str) -> impl IntoElement {
    div()
        .absolute()
        .inset_0()
        .rounded_t(zpx(size::CONTROL_RADIUS))
        .bg(color(theme::PANE))
        .with_animation(
            SharedString::from(format!("fill-{selector}")),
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
