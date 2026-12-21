use super::{
    SidebarAction, fine, fine_line, pip,
    rows::{TabRow, place},
};
use crate::desktop::{
    sessions::menu::SessionMenu,
    shell::{
        Shell,
        format::{age_text, program_badge, state_tint},
    },
    tabs::running::busy_with,
    ui::{
        components::{Glow, WORKING, clipped, dot, glyph, hover_button, key, keyed, zpx},
        theme::{
            icon, radius, size, space,
            token::{self, Tone},
        },
    },
    workspace::{Session, Space, State},
};
use gpui::{
    AnyElement, Context, Div, Hsla, InteractiveElement, IntoElement, MouseButton, ParentElement,
    SharedString, Stateful, StatefulInteractiveElement, Styled, div, prelude::FluentBuilder,
};

const SESSION_ROW: f32 = 47.;
const SOLO_ROW: f32 = 30.;
pub(super) const COMPACT_ROW: f32 = 30.;
/// A compact row with a detail line under the name.
const COMPACT_TWO: f32 = 40.;
const DETACHED_TEXT: f32 = 0.5;

fn row_height(compact: bool, under: &str) -> f32 {
    match (compact, under.is_empty()) {
        (true, true) => COMPACT_ROW,
        (true, false) => COMPACT_TWO,
        (false, true) => SOLO_ROW,
        (false, false) => SESSION_ROW,
    }
}

fn with_place(word: &str, place: &str) -> String {
    if place.is_empty() {
        word.to_owned()
    } else {
        format!("{word} · {place}")
    }
}

fn session_badge(session: &Session, open: bool) -> Div {
    badge_sized(session, open, 21.)
}

fn badge_sized(session: &Session, open: bool, tile: f32) -> Div {
    let hidden = !open && session.state != State::Ended;
    let scale = tile / 21.;
    let light = if session.state == State::Ended {
        5.
    } else {
        7.
    };
    program_badge(session, tile).child(
        div()
            .absolute()
            .right(zpx(-4. * scale))
            .bottom(zpx(-4. * scale))
            .size(zpx(11. * scale))
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .bg(token::raised())
            .child(pip(state_tint(session.state), hidden).size(zpx(light * scale))),
    )
}

struct Look {
    under: String,
    light: Option<Hsla>,
    under_tint: Option<Hsla>,
    detached: bool,
    working: bool,
}

impl Shell {
    pub(super) fn tab_height(
        &self,
        space: &Space,
        row: &TabRow,
        compact: bool,
        cx: &gpui::App,
    ) -> f32 {
        let (under, ..) = self.session_line(space, row.session, row.tab, cx);
        row_height(compact, &under)
    }

    fn session_line(
        &self,
        space: &Space,
        session: &Session,
        tab: Option<usize>,
        cx: &gpui::App,
    ) -> (String, Option<Hsla>, Option<Hsla>) {
        let (under, light, tint) = self.session_under(space, session, cx);
        let detached = tab.is_none() && session.state == State::Live;
        let under = match detached && self.settings.flag("sidebar.status_words") {
            true if under.is_empty() => "detached".to_owned(),
            true => format!("detached · {under}"),
            false => under,
        };
        (under, light, tint)
    }

    fn session_under(
        &self,
        space: &Space,
        session: &Session,
        cx: &gpui::App,
    ) -> (String, Option<Hsla>, Option<Hsla>) {
        let Some(agent) = self.agent(session, cx) else {
            let place = place(space, &session.cwd);
            let under = match (
                self.settings.text("sidebar.session_detail").as_str(),
                session.state,
            ) {
                ("none", _) => String::new(),
                ("state", State::Live) => {
                    let front = session.foreground.as_deref();
                    match busy_with(session.is_shell(), &session.program, front) {
                        Some(_) => "running".into(),
                        None => "idle".into(),
                    }
                }
                ("state", State::Recovered) => "recovered".into(),
                ("state", State::Ended) => "ended".into(),
                (_, State::Live) => place.clone(),
                (_, State::Recovered) => with_place("recovered", &place),
                (_, State::Ended) => with_place("ended", &place),
            };
            if self.rang.contains(&session.selector) {
                let light = Some(Tone::Warm.solid());
                return (with_place("bell", &place), light, light);
            }
            let word = (self.settings.flag("sidebar.status_words") && session.state != State::Live)
                .then(|| state_tint(session.state));
            return (under, None, word);
        };
        let light = agent.tint();
        (agent.line(), light, light.filter(|_| agent.wants_you()))
    }

    fn look(&self, space: &Space, row: &TabRow, cx: &gpui::App) -> Look {
        let (under, light, under_tint) = self.session_line(space, row.session, row.tab, cx);
        Look {
            under,
            light,
            under_tint,
            detached: row.tab.is_none() && row.session.state == State::Live,
            working: self
                .agent(row.session, cx)
                .is_some_and(|agent| agent.working()),
        }
    }

    pub(super) fn session_row(
        &self,
        space: &Space,
        row: &TabRow,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let session = row.session;
        let active = session.selector == self.focus || session.id == self.focus;
        let selector = session.selector.clone();
        let group = SharedString::from(format!("session-{selector}"));
        let look = self.look(space, row, cx);
        let fade = if look.detached { DETACHED_TEXT } else { 1. };
        let tint = if active {
            token::text()
        } else if session.state == State::Ended {
            token::text_muted()
        } else {
            token::text_secondary()
        };
        let name = clipped(
            keyed("session-name", &selector),
            div()
                .truncate()
                .text_size(zpx(size::SMALL))
                .line_height(zpx(22.))
                .text_color(tint)
                .opacity(fade),
            self.tab_label(session),
        );
        let height = row_height(compact, &look.under);
        let base = div()
            .id(group.clone())
            .group(group.clone())
            .pl(zpx(space::S10))
            .pr(zpx(space::S8))
            .flex()
            .items_center()
            .h(zpx(height))
            .flex_none()
            .rounded(zpx(radius::MD))
            .cursor_pointer()
            .when(active, |row| row.bg(Tone::Accent.tint_strong()))
            .when(row.shown && !active, |row| row.bg(token::hover_raised()))
            .map(|row| {
                let glow = self.hover_glow(&group, token::row_glow(), cx);
                row.on_hover(Glow::hover(&glow)).child(glow)
            })
            .on_mouse_down(MouseButton::Right, {
                let menu_for = selector.clone();
                cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    let action = SidebarAction::SessionMenu(SessionMenu {
                        session: menu_for.clone(),
                        at: event.position,
                    });
                    this.act(action, window, cx);
                })
            })
            .on_click(self.click(SidebarAction::Open(selector.clone()), cx));
        let base = if compact {
            self.compact_body(base, name, row, &look, &selector, cx)
        } else {
            self.full_body(base, name, row, &look, cx)
        };
        base.child(self.end_slot(session, look.detached, group, cx))
            .into_any_element()
    }

    fn full_body(
        &self,
        base: Stateful<Div>,
        name: Stateful<Div>,
        row: &TabRow,
        look: &Look,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let (session, tab, selector) = (row.session, row.tab, &row.session.selector);
        let fade = if look.detached { DETACHED_TEXT } else { 1. };
        base.py(zpx(space::S4))
            .gap(zpx(space::S10))
            .child(session_badge(session, tab.is_some()).opacity(fade))
            .child(div().flex_1().min_w_0().flex().flex_col().child(name).when(
                !look.under.is_empty(),
                |text| {
                    text.child(clipped(
                        keyed("session-under", selector),
                        fine_line()
                            .opacity(fade)
                            .when_some(look.under_tint, |line, tint| line.text_color(tint)),
                        look.under.clone(),
                    ))
                },
            ))
            .children(
                look.light
                    .map(|tint| self.row_light(selector, tint, look.working, cx)),
            )
    }

    fn compact_body(
        &self,
        base: Stateful<Div>,
        name: Stateful<Div>,
        row: &TabRow,
        look: &Look,
        selector: &str,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let fade = if look.detached { DETACHED_TEXT } else { 1. };
        base.gap(zpx(space::S8))
            .child(
                div()
                    .size(zpx(size::ICON_SMALL + 2.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        badge_sized(row.session, row.tab.is_some(), size::ICON_SMALL).opacity(fade),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(name.line_height(zpx(19.)))
                    .when(!look.under.is_empty(), |text| {
                        text.child(clipped(
                            keyed("session-under", selector),
                            fine_line()
                                .opacity(fade)
                                .when_some(look.under_tint, |line, tint| line.text_color(tint)),
                            look.under.clone(),
                        ))
                    }),
            )
            .children(
                look.light
                    .filter(|_| look.working)
                    .map(|tint| self.row_light(selector, tint, true, cx)),
            )
    }

    fn row_light(
        &self,
        selector: &str,
        tint: Hsla,
        working: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if working {
            self.spinners
                .get(key("row-working", selector), (WORKING, tint), cx)
                .into_any_element()
        } else {
            dot(tint).size(zpx(8.)).into_any_element()
        }
    }

    fn end_slot(
        &self,
        session: &Session,
        detached: bool,
        group: SharedString,
        cx: &mut Context<Self>,
    ) -> Div {
        let selector = session.selector.clone();
        let side = size::ICON_SMALL + 4.;
        let age = (session.state == State::Live && !detached)
            .then(|| age_text(session.age(), &self.settings.text("general.time")));
        div()
            .relative()
            .flex_none()
            .min_w(zpx(side))
            .h(zpx(side))
            .ml(zpx(space::S6))
            .flex()
            .items_center()
            .justify_end()
            .children(age.map(|age| {
                fine(age)
                    .flex_none()
                    .group_hover(group.clone(), |age| age.opacity(0.))
            }))
            .children(detached.then(|| {
                div()
                    .absolute()
                    .right_0()
                    .size(zpx(side))
                    .flex()
                    .items_center()
                    .justify_center()
                    .group_hover(group.clone(), |icon| icon.opacity(0.))
                    .child(glyph(icon::DETACH, size::ICON_SMALL, token::text_muted()))
            }))
            .when(session.state != State::Ended, |slot| {
                slot.child(
                    hover_button(keyed("end", &selector), group.clone(), icon::CLOSE, false)
                        .absolute()
                        .top_0()
                        .right_0()
                        .on_click(self.click(SidebarAction::End(selector.clone()), cx)),
                )
            })
    }
}
