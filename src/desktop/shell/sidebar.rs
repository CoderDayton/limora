//! The sidebar card: brand, agents, and spaces with their sessions.
use super::{
    Shell,
    format::{short_age, state_tint, summary},
};
use crate::desktop::{
    components::{card, card_header, dot, frame, glyph, keep_focus, label, meta, zpx},
    theme::{self, color, icon, size},
    workspace::{Session, Space, State},
};
use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder,
};

/// Stays at 0 until agents report status.
fn agents_row() -> impl IntoElement {
    div()
        .mx(zpx(8.))
        .mt(zpx(8.))
        .h(zpx(size::ROW))
        .px(zpx(10.))
        .flex()
        .items_center()
        .gap(zpx(8.))
        .text_color(color(theme::SUBTLE))
        .child(glyph(icon::AGENT, size::ICON, color(theme::MUTED)))
        .child(div().flex_1().child("Agents"))
        .child(dot(color(theme::FAINT)))
        .child(meta("0").flex_none())
}

impl Shell {
    pub(super) fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.current_space().map(|space| space.path.clone());
        let mut rows = Vec::new();
        for (index, space) in self.snapshot.spaces.iter().enumerate() {
            let selected = Some(&space.path) == focused.as_ref();
            rows.push(self.space_row(index, space, selected, cx));
            if selected {
                // The same sessions as the tab strip, in the same order.
                rows.extend(self.tab_sessions().iter().map(|s| self.session_row(s, cx)));
            }
        }
        let body = card(false)
            .child(self.brand(cx))
            .child(agents_row())
            .child(
                div()
                    .mt(zpx(10.))
                    .pl(zpx(18.))
                    .pr(zpx(8.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(label("SPACES"))
                    .child(
                        self.action_button("add-space", icon::PLUS, cx, |this, window, cx| {
                            this.show_add_space(window, cx)
                        }),
                    ),
            )
            .child(
                keep_focus(div())
                    .id("spaces")
                    .flex_1()
                    .min_h_0()
                    .px(zpx(8.))
                    .pt(zpx(2.))
                    .pb(zpx(8.))
                    .flex()
                    .flex_col()
                    .gap(zpx(2.))
                    .overflow_y_scroll()
                    .children(rows)
                    .when(self.snapshot.spaces.is_empty(), |list| {
                        list.child(div().px(zpx(10.)).child(meta("no spaces yet")))
                    }),
            );
        frame(false, body).w(zpx(size::SIDEBAR)).flex_none()
    }

    fn brand(&self, cx: &mut Context<Self>) -> impl IntoElement {
        card_header()
            .pl(zpx(18.))
            .pr(zpx(8.))
            .gap(zpx(11.))
            .child(
                div()
                    .size(zpx(26.))
                    .rounded(zpx(8.))
                    .bg(color(theme::ACCENT))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(zpx(size::SMALL))
                    .font_weight(FontWeight::BOLD)
                    .text_color(color(theme::APP))
                    .child("L"),
            )
            .child(
                div()
                    .flex_1()
                    .text_size(zpx(19.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Limora"),
            )
            .child(
                self.action_button("hide-sidebar", icon::SIDEBAR, cx, |this, _, cx| {
                    this.sidebar = false;
                    cx.notify();
                }),
            )
    }

    fn space_row(
        &self,
        index: usize,
        space: &Space,
        selected: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let initial = space
            .name
            .chars()
            .next()
            .unwrap_or('?')
            .to_uppercase()
            .to_string();
        div()
            .id(SharedString::from(format!("space-{index}")))
            .h(zpx(size::SPACE_ROW))
            .px(zpx(10.))
            .flex()
            .items_center()
            .gap(zpx(12.))
            .rounded(zpx(size::CONTROL_RADIUS))
            .cursor_pointer()
            .when(selected, |row| row.bg(color(theme::RAISED)))
            .hover(|row| row.bg(color(theme::RAISED)))
            .child(
                div()
                    .size(zpx(28.))
                    .flex_none()
                    .rounded(zpx(8.))
                    .bg(theme::badge(&space.name))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(zpx(size::SMALL))
                    .font_weight(FontWeight::BOLD)
                    .text_color(color(0xffffff))
                    .child(initial),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .truncate()
                            .text_color(color(if selected { theme::TEXT } else { theme::SUBTLE }))
                            .child(space.name.clone()),
                    )
                    .child(meta(summary(space))),
            )
            .on_click(cx.listener(move |this, _, window, cx| this.open_space(index, window, cx)))
            .into_any_element()
    }

    /// A session under the focused space; ended ones stay reachable here.
    fn session_row(&self, session: &Session, cx: &mut Context<Self>) -> AnyElement {
        let active = session.selector == self.focus;
        let selector = session.selector.clone();
        div()
            .id(SharedString::from(format!("session-{selector}")))
            .h(zpx(size::ROW))
            // Lines the dot up under the space name (badge + gap).
            .pl(zpx(50.))
            .pr(zpx(10.))
            .flex()
            .items_center()
            .gap(zpx(10.))
            .rounded(zpx(size::CONTROL_RADIUS))
            .cursor_pointer()
            .text_size(zpx(size::SMALL))
            .text_color(color(if active {
                theme::TEXT
            } else if session.state == State::Ended {
                theme::MUTED
            } else {
                theme::SUBTLE
            }))
            .when(active, |row| row.bg(color(theme::RAISED)))
            .hover(|row| row.bg(color(theme::RAISED)))
            .child(dot(state_tint(session.state)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(self.tab_label(session)),
            )
            .child(
                meta(short_age(session.age()))
                    .flex_none()
                    .text_color(color(theme::FAINT)),
            )
            .on_click(
                cx.listener(move |this, _, window, cx| this.open(selector.clone(), window, cx)),
            )
            .into_any_element()
    }
}
