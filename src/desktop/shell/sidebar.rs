//! The sidebar card: brand, agents, and spaces with their sessions. The open
//! space is a card with its branch, sessions, and a new-session row; the rest
//! are one-line rows.
use super::{
    Shell,
    agents::Agent,
    format::{age_text, program_badge, state_tint},
    running::busy_with,
    space_drag::DraggedSpace,
    window_chrome::drag_region,
};
use crate::desktop::{
    components::{
        SNAPPY, card_header, dot, glyph, hover_button, keep_focus, line, meta, mix, panel, spinner,
        zpx,
    },
    paths, programs,
    theme::{self, color, icon, size},
    workspace::{self, Session, Space, State},
};
use gpui::{
    AnimationExt, AnyElement, Context, Div, FontWeight, Hsla, InteractiveElement, IntoElement,
    MouseButton, ParentElement, SharedString, SpringAnimation, Stateful,
    StatefulInteractiveElement, Styled, deferred, div, img, prelude::FluentBuilder,
};
use std::path::Path;

/// A closed space's tile; the open card's is larger.
pub(super) const TILE: f32 = 24.;
const CARD_TILE: f32 = 28.;

/// A space's tile: its colour faintly behind its first letter in full.
pub(super) fn space_badge(name: &str, icon: Option<&str>, tile: f32) -> impl IntoElement {
    let initial = name
        .chars()
        .next()
        .unwrap_or('?')
        .to_uppercase()
        .to_string();
    let tint = theme::badge(name);
    let mark = icon.and_then(theme::space_icon);
    div()
        .size(zpx(tile))
        .flex_none()
        .rounded(zpx(tile / 3.5))
        .bg(tint.opacity(0.16))
        .flex()
        .items_center()
        .justify_center()
        .text_size(zpx(tile * 0.54))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(tint)
        .map(|badge| match mark {
            Some(path) => badge.child(glyph(path, tile * 0.62, tint)),
            None => badge.child(initial),
        })
}

/// What a row under the pointer turns: a step up from the panel, short of
/// the lit fill the selected row uses.
fn row_tint() -> Hsla {
    mix(color(theme::CHROME), color(theme::RAISED), 0.62)
}

/// Marks the row `key` as under the pointer, so its fill can ease in.
pub(super) fn row_hover_listener(
    key: SharedString,
    cx: &mut Context<Shell>,
) -> impl Fn(&bool, &mut gpui::Window, &mut gpui::App) + 'static {
    cx.listener(move |this, over: &bool, _, cx| {
        if *over {
            this.row_hover = Some(key.clone());
        } else if this.row_hover.as_ref() == Some(&key) {
            this.row_hover = None;
        }
        cx.notify();
    })
}

/// Fine mono text under a session's name.
fn fine(text: impl Into<SharedString>) -> Div {
    meta(text).text_size(zpx(size::LABEL)).line_height(zpx(17.))
}

/// How much of its strength a detached session's text keeps.
const DETACHED_TEXT: f32 = 0.5;

/// The most pips a closed space shows before a `+N`.
const MAX_PIPS: usize = 2;

/// A session's light: filled while it has a tab, a ring while it runs
/// hidden, so its colour is never faded.
fn pip(tint: Hsla, hidden: bool) -> Div {
    let pip = dot(tint).size(zpx(8.));
    if hidden {
        pip.bg(color(theme::RAISED))
            .border(zpx(1.5))
            .border_color(tint)
    } else {
        pip
    }
}

/// Where a session is: from its space's folder when inside it
/// (`limora/src`), else from home.
fn place(space: &Space, cwd: &Path) -> String {
    match cwd.strip_prefix(&space.path) {
        Ok(rest) if rest.as_os_str().is_empty() => workspace::folder_name(&space.path),
        Ok(rest) => format!("{}/{}", workspace::folder_name(&space.path), rest.display()),
        Err(_) => paths::tilde(cwd),
    }
}

/// A session's program tile with its state light on the corner: filled
/// while a tab holds it, a ring while it runs in none. Never faded.
fn session_badge(session: &Session, open: bool) -> Div {
    let hidden = !open && session.state != State::Ended;
    // An ended session's light is small: nothing is going on.
    let light = if session.state == State::Ended {
        5.
    } else {
        7.
    };
    program_badge(session, 21.).child(
        div()
            .absolute()
            .right(zpx(-4.))
            .bottom(zpx(-4.))
            .size(zpx(11.))
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .bg(color(theme::RAISED))
            .child(pip(state_tint(session.state), hidden).size(zpx(light))),
    )
}

impl Shell {
    /// The fill under a row, easing in while the pointer is over it.
    fn hover_layer(&self, key: &SharedString, tint: Hsla) -> impl IntoElement {
        let on = self.row_hover.as_ref() == Some(key);
        div()
            .absolute()
            .inset_0()
            .rounded(zpx(size::CONTROL_RADIUS))
            .with_spring(
                SharedString::from(format!("{key}-fill")),
                SpringAnimation::new(SNAPPY).to(on),
                move |fill, phase| fill.bg(tint.opacity(phase.0.clamp(0., 1.))),
            )
    }

    /// How many sessions run a reporting agent, lit by the most urgent.
    /// Clicking opens the one that most wants the user.
    fn agents_row(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let agents = self.agents(cx);
        let first = agents.first();
        let tint = first
            .and_then(|(_, agent)| agent.tint())
            .unwrap_or(color(theme::FAINT));
        // Agents blocked on you, else results you have not looked at.
        let count =
            |wanted: fn(&Agent) -> bool| agents.iter().filter(|(_, agent)| wanted(agent)).count();
        let blocked = count(|agent| agent.state == crate::terminal::status::State::Blocked);
        let unread = count(|agent| agent.unread);
        let waiting = match (blocked, unread) {
            (0, 0) => None,
            (0, unread) => Some(format!("{unread} new")),
            (blocked, _) => Some(format!("{blocked} waiting")),
        };
        let target = first.map(|(session, _)| session.selector.clone());
        div()
            .id("agents")
            .mx(zpx(12.))
            .mb(zpx(10.))
            .h(zpx(size::ROW + 10.))
            .px(zpx(16.))
            .flex()
            .items_center()
            .gap(zpx(8.))
            .rounded(zpx(size::CONTROL_RADIUS))
            .text_color(color(theme::SUBTLE))
            // The fill goes in first, so the contents paint over it.
            .when(target.is_some(), |row| {
                row.relative()
                    .child(self.hover_layer(&SharedString::from("agents"), row_tint()))
                    .on_hover(row_hover_listener("agents".into(), cx))
            })
            .child(glyph(icon::AGENT, size::ICON, color(theme::MUTED)))
            .child(div().flex_1().child("Agents"))
            .when_some(waiting, |row, waiting| {
                row.child(fine(waiting).text_color(tint))
            })
            .child(dot(tint))
            .child(meta(agents.len().to_string()).flex_none())
            .when_some(target, |row, target| {
                row.cursor_pointer().on_click(
                    cx.listener(move |this, _, window, cx| this.open(target.clone(), window, cx)),
                )
            })
    }

    pub(super) fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.current_space().map(|space| space.path.clone());
        let dragging = self.space_drag(cx).map(|drag| drag.source.clone());
        let rows: Vec<AnyElement> = self
            .snapshot
            .spaces
            .iter()
            .enumerate()
            .map(|(index, space)| {
                let selected = Some(&space.path) == focused.as_ref();
                let open = if selected {
                    !self.folded.contains(&space.path)
                } else {
                    self.unfolded.contains(&space.path)
                };
                // A dragged space collapses, so it moves as one row.
                if open && dragging.as_ref() != Some(&space.path) {
                    self.space_card(index, space, cx)
                } else {
                    self.space_row(index, space, selected, cx)
                }
            })
            .collect();
        let body = panel()
            .bg(color(theme::CHROME))
            .id("sidebar-panel")
            .child(self.brand(cx))
            .child(
                div()
                    .id("spaces-head")
                    .mt(zpx(14.))
                    .mb(zpx(6.))
                    .h(zpx(36.))
                    .pl(zpx(22.))
                    .pr(zpx(12.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .on_drag_move(
                        cx.listener(|this, event, _, cx| this.drag_above_spaces(event, cx)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(zpx(8.))
                            .child(
                                div()
                                    .text_size(zpx(size::SMALL - 1.5))
                                    .text_color(color(theme::SUBTLE))
                                    .child("Spaces"),
                            )
                            .child(
                                div()
                                    .px(zpx(7.))
                                    .h(zpx(18.))
                                    .flex()
                                    .items_center()
                                    .rounded_full()
                                    .bg(color(theme::RAISED))
                                    .text_size(zpx(size::LABEL - 1.))
                                    .text_color(color(theme::MUTED))
                                    .child(self.snapshot.spaces.len().to_string()),
                            ),
                    )
                    .child(self.action_button(
                        "add-space",
                        icon::PLUS,
                        "Add a space",
                        cx,
                        |this, window, cx| this.show_add_space(window, cx),
                    )),
            )
            .child(
                keep_focus(div())
                    .id("spaces")
                    .flex_1()
                    .min_h_0()
                    .px(zpx(12.))
                    .pt(zpx(2.))
                    .pb(zpx(10.))
                    .flex()
                    .flex_col()
                    .gap(zpx(4.))
                    .overflow_y_scroll()
                    .children(rows)
                    .when(self.snapshot.spaces.is_empty(), |list| {
                        list.child(div().px(zpx(10.)).child(meta("no spaces yet")))
                    })
                    // The rest of the list, where a drop goes last.
                    .child(
                        div()
                            .id("spaces-end")
                            .flex_1()
                            .min_h(zpx(size::ROW))
                            .on_drag_move(
                                cx.listener(|this, event, _, cx| this.drag_below_spaces(event, cx)),
                            ),
                    ),
            )
            .when(self.settings.flag("sidebar.agents_row"), |body| {
                body.child(self.agents_row(cx))
            })
            .child(self.sidebar_footer(cx))
            // A drop anywhere on the panel counts, even above the first row.
            .on_drop(
                cx.listener(|this, dragged: &DraggedSpace, _, cx| this.drop_space(dragged, cx)),
            );
        body.w(zpx(self.sidebar_width)).flex_none()
    }

    fn brand(&self, cx: &mut Context<Self>) -> impl IntoElement {
        card_header()
            .bg(color(theme::CHROME))
            .pl(zpx(20.))
            .pr(zpx(12.))
            .gap(zpx(12.))
            .child(img(programs::logo()).w(zpx(46.)).h(zpx(34.)).flex_none())
            .child(drag_region(
                div()
                    .flex_1()
                    .h_full()
                    .flex()
                    .items_center()
                    .text_size(zpx(19.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Limora"),
            ))
            .child(self.action_button(
                "hide-sidebar",
                icon::SIDEBAR,
                "Hide sidebar",
                cx,
                |this, _, cx| {
                    this.sidebar = false;
                    cx.notify();
                },
            ))
    }

    /// A closed space: tile, name, running count, and the ⋯ button.
    fn space_row(
        &self,
        index: usize,
        space: &Space,
        selected: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let group = SharedString::from(format!("space-{index}"));
        let name = div()
            .truncate()
            .text_color(color(if selected { theme::TEXT } else { theme::SUBTLE }))
            .child(space.name.clone());
        let row = div()
            .id(group.clone())
            .group(group.clone())
            .relative()
            .h(zpx(size::SPACE_ROW))
            .my(zpx(4.))
            .pl(zpx(12.))
            .pr(zpx(10.))
            .flex()
            .items_center()
            .gap(zpx(12.))
            // The open card's surface, so a closed space reads as one too.
            .rounded(zpx(size::RADIUS))
            .bg(color(theme::RAISED))
            .border(line())
            .border_color(color(theme::BORDER).opacity(0.6))
            .cursor_pointer()
            .child(self.hover_layer(
                &group,
                // The open row is already lit, so it only steps up a little.
                if selected {
                    color(0x2c2d32)
                } else {
                    row_tint()
                },
            ))
            .on_hover(row_hover_listener(group.clone(), cx))
            .child(space_badge(&space.name, space.icon.as_deref(), TILE))
            .child(div().flex_1().min_w_0().child(name))
            // The running count and the ⋯ button share one slot: the count
            // rests in it and gives way to the button under the pointer.
            .child({
                let hide = self.space_menu.as_ref() == Some(&space.path);
                div()
                    .relative()
                    .flex_none()
                    .w(zpx(48.))
                    .h(zpx(size::ICON_SMALL + 4.))
                    .flex()
                    .items_center()
                    .justify_end()
                    .children(self.space_pips(space, cx).map(|status| {
                        status
                            .absolute()
                            .right(zpx(2.))
                            .when(hide, |status| status.opacity(0.))
                            .group_hover(group.clone(), |status| status.opacity(0.))
                    }))
                    .child(self.space_more(index, space, group, cx))
            });
        let row = self.space_actions(row, space, true, cx);
        let row = self.drag_source(row, space, cx);
        self.drop_target(row, index, space, cx).into_any_element()
    }

    /// The open space: a card holding its header, its sessions in tab
    /// order, and a row that starts a new one.
    fn space_card(&self, index: usize, space: &Space, cx: &mut Context<Self>) -> AnyElement {
        let group = SharedString::from(format!("space-{index}"));
        let name = div()
            .truncate()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(color(theme::TEXT))
            .child(space.name.clone());
        let under = self.space_where(space).into_any_element();
        let header = div()
            .id(group.clone())
            .group(group.clone())
            .relative()
            .h(zpx(size::SPACE_HEADER))
            .pl(zpx(8.))
            .pr(zpx(6.))
            .flex()
            .items_center()
            .gap(zpx(12.))
            .rounded(zpx(size::CONTROL_RADIUS))
            .child(space_badge(&space.name, space.icon.as_deref(), CARD_TILE))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(zpx(1.))
                    .child(name)
                    .child(under),
            )
            .child(self.space_fold(index, space, group.clone(), cx))
            .child(self.space_more(index, space, group, cx));
        // The open card's header only drags and opens menus; its sessions
        // are what opens a terminal.
        let header = self.space_actions(header, space, false, cx);
        let header = self.drag_source(header, space, cx);
        let sessions = self.space_sessions(space);
        let shown = self.shown_panes();
        let card = div()
            .id(SharedString::from(format!("space-card-{index}")))
            .relative()
            .my(zpx(4.))
            .p(zpx(4.))
            .flex()
            .flex_col()
            .gap(zpx(2.))
            .rounded(zpx(size::RADIUS))
            .bg(color(theme::RAISED))
            .border(line())
            .border_color(color(theme::BORDER).opacity(0.6))
            .child(header)
            .children(sessions.iter().map(|(session, tab)| {
                let on_screen = tab.is_some() && shown.contains(&session.selector);
                self.session_row(space, session, *tab, on_screen, cx)
            }))
            .when(sessions.is_empty(), |card| {
                card.child(
                    div()
                        .pl(zpx(14.))
                        .py(zpx(2.))
                        .text_size(zpx(size::SMALL))
                        .text_color(color(theme::MUTED))
                        .child("Nothing running here."),
                )
            });
        self.drop_target(card, index, space, cx).into_any_element()
    }

    /// Under the open space's name: its branch and the lines edited in
    /// tracked files since the last commit, or its folder outside git. Blank until first read,
    /// rather than briefly showing the folder for a repository.
    fn space_where(&self, space: &Space) -> Div {
        let row = div()
            .min_w_0()
            .min_h(zpx(17.))
            .flex()
            .items_center()
            .gap(zpx(6.));
        let git = match self.space_git.get(&space.path) {
            // Branch and changes hidden: the folder instead.
            Some(Some(_)) if !self.settings.flag("sidebar.git_stats") => {
                return row
                    .child(glyph(icon::FOLDER, 13., color(theme::MUTED)))
                    .child(fine(paths::tilde(&space.path)).min_w_0());
            }
            None => return row,
            Some(None) => {
                return row
                    .child(glyph(icon::FOLDER, 13., color(theme::MUTED)))
                    .child(fine(paths::tilde(&space.path)).min_w_0());
            }
            Some(Some(git)) => git,
        };
        row.child(glyph(icon::BRANCH, 13., color(theme::MUTED)))
            .child(
                fine(git.branch.clone().unwrap_or_else(|| "HEAD".into()))
                    .min_w_0()
                    .flex_shrink_1(),
            )
            .when(git.added > 0, |row| {
                row.child(
                    fine(format!("+{}", git.added))
                        .flex_none()
                        .text_color(color(theme::OK)),
                )
            })
            .when(git.removed > 0, |row| {
                row.child(
                    fine(format!("−{}", git.removed))
                        .flex_none()
                        .text_color(color(theme::DANGER)),
                )
            })
    }

    /// The chevron that folds an open space's card; it shows on hover.
    fn space_fold(
        &self,
        index: usize,
        space: &Space,
        group: SharedString,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let path = space.path.clone();
        hover_button(
            SharedString::from(format!("space-fold-{index}")),
            group,
            icon::CHEVRON_DOWN,
            false,
        )
        .on_click(cx.listener(move |this, _, _, cx| {
            cx.stop_propagation();
            this.toggle_space(&path);
            cx.notify();
        }))
    }

    /// The ⋯ button that opens a space's menu; it shows on hover.
    fn space_more(
        &self,
        index: usize,
        space: &Space,
        group: SharedString,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let menu_open = self.space_menu.as_ref() == Some(&space.path);
        let path = space.path.clone();
        hover_button(
            SharedString::from(format!("space-more-{index}")),
            group,
            icon::MORE,
            menu_open,
        )
        .on_click(cx.listener(move |this, _, _, cx| {
            cx.stop_propagation();
            this.toggle_space_menu(path.clone(), cx);
        }))
    }

    /// A space row's clicks: unfold while `clickable`, menu on right click,
    /// and the menu itself under the row.
    fn space_actions(
        &self,
        row: Stateful<Div>,
        space: &Space,
        clickable: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let height = if clickable {
            size::SPACE_ROW
        } else {
            size::SPACE_HEADER
        };
        let menu_open = self.space_menu.as_ref() == Some(&space.path);
        let (right, toggled) = (space.path.clone(), space.path.clone());
        row.when(menu_open, |row| {
            row.child(
                deferred(
                    div()
                        .absolute()
                        .top(zpx(height - 2.))
                        .right_0()
                        .child(self.space_menu_popup(&space.path, cx)),
                )
                .with_priority(2),
            )
        })
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, _, _, cx| {
                this.space_menu = Some(right.clone());
                cx.notify();
            }),
        )
        .when(clickable, |row| {
            // A folded space only unfolds; its sessions are what open.
            row.cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.toggle_space(&toggled);
                    cx.notify();
                }))
        })
    }

    /// A closed space's running sessions as pips: an agent that wants the
    /// user lends its light, else the session's state colour.
    fn space_pips(&self, space: &Space, cx: &gpui::App) -> Option<Div> {
        let lights: Vec<Hsla> = space
            .sessions
            .iter()
            .filter(|session| session.state != State::Ended)
            .map(|session| {
                self.agent(session, cx)
                    .filter(Agent::wants_you)
                    .and_then(|agent| agent.tint())
                    .unwrap_or_else(|| state_tint(session.state))
            })
            .collect();
        if lights.is_empty() {
            return None;
        }
        let more = lights.len().saturating_sub(MAX_PIPS);
        Some(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(zpx(4.))
                .children(
                    lights
                        .into_iter()
                        .take(MAX_PIPS)
                        .map(|tint| pip(tint, true)),
                )
                .when(more > 0, |pips| pips.child(fine(format!("+{more}")))),
        )
    }

    /// The open space's sessions with their tab's number: those in tabs in
    /// strip and pane order, then running ones in no tab. Ended sessions show
    /// only while a tab holds them.
    fn space_sessions<'a>(&self, space: &'a Space) -> Vec<(&'a Session, Option<usize>)> {
        let find = |selector: &str| {
            space
                .sessions
                .iter()
                .find(|s| s.selector == selector || s.id == selector)
        };
        let mut list: Vec<(&Session, Option<usize>)> = Vec::new();
        // The space's own tabs: one that is open but not focused still has
        // its sessions in tabs, attached.
        for (number, &index) in self.tabs_of(&space.path).iter().enumerate() {
            for pane in self.tabs[index].panes() {
                list.extend(find(pane).map(|session| (session, Some(number + 1))));
            }
        }
        for session in &space.sessions {
            let listed = list.iter().any(|(s, _)| s.selector == session.selector);
            if !listed && session.state != State::Ended {
                list.push((session, None));
            }
        }
        list
    }

    /// The line under a session's name, the light beside it, and the line's
    /// tint: its agent's state while one reports, else where it runs.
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
                (_, State::Live) => format!(
                    "{place} · {}",
                    age_text(session.age(), &self.settings.text("general.time"))
                ),
                (_, State::Recovered) => format!("recovered · {place}"),
                (_, State::Ended) => format!("ended · {place}"),
            };
            // A bell rang here while the user looked elsewhere.
            if self.rang.contains(&session.selector) {
                let light = Some(color(theme::WARM));
                return (format!("bell · {place}"), light, light);
            }
            let word = (self.settings.flag("sidebar.status_words") && session.state != State::Live)
                .then(|| state_tint(session.state));
            return (under, None, word);
        };
        let light = agent.tint();
        (agent.line(), light, light.filter(|_| agent.wants_you()))
    }

    /// A session in the open space: its program, name over where it is, and
    /// its tab's number. One in no tab has a ringed light; clicking opens it
    /// in a tab.
    fn session_row(
        &self,
        space: &Space,
        session: &Session,
        tab: Option<usize>,
        shown: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let active = session.selector == self.focus || session.id == self.focus;
        let selector = session.selector.clone();
        let working = self.agent(session, cx).is_some_and(|agent| agent.working());
        let group = SharedString::from(format!("session-{selector}"));
        let (under, light, under_tint) = self.session_under(space, session, cx);
        let detached = tab.is_none() && session.state == State::Live;
        let under = match detached && self.settings.flag("sidebar.status_words") {
            true if under.is_empty() => "detached".to_owned(),
            true => format!("detached · {under}"),
            false => under,
        };
        // The text and badge fade; the detach icon at the right does not.
        let text_opacity = if detached { DETACHED_TEXT } else { 1. };
        let tint = if active {
            theme::TEXT
        } else if session.state == State::Ended {
            theme::MUTED
        } else {
            theme::SUBTLE
        };
        let end = selector.clone();
        div()
            .id(group.clone())
            .group(group.clone())
            .py(zpx(4.))
            .pl(zpx(10.))
            .pr(zpx(8.))
            .flex()
            .items_center()
            .gap(zpx(10.))
            .rounded(zpx(size::CONTROL_RADIUS))
            .cursor_pointer()
            // Three states: focused, on screen in a split, and not open.
            .when(active, |row| row.bg(color(theme::ACCENT).opacity(0.2)))
            .when(shown && !active, |row| {
                row.bg(color(theme::TEXT).opacity(0.09))
            })
            // A plain grey a step above the open space's card, not a white wash.
            .child(self.hover_layer(&group, color(0x2c2d32)))
            .on_hover(row_hover_listener(group.clone(), cx))
            .on_mouse_down(MouseButton::Right, {
                let menu_for = selector.clone();
                cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.session_menu = Some(super::session_menu::SessionMenu {
                        session: menu_for.clone(),
                        at: event.position,
                    });
                    cx.notify();
                })
            })
            .child(session_badge(session, tab.is_some()).opacity(text_opacity))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .truncate()
                            .text_size(zpx(size::SMALL))
                            .line_height(zpx(22.))
                            .text_color(color(tint))
                            .opacity(text_opacity)
                            .child(self.tab_label(session)),
                    )
                    .child(
                        fine(under)
                            .truncate()
                            .opacity(text_opacity)
                            .when_some(under_tint, |line, tint| line.text_color(tint)),
                    ),
            )
            .children(light.map(|tint| {
                if working {
                    spinner(
                        SharedString::from(format!("working-{selector}")),
                        crate::desktop::components::WORKING,
                        tint,
                    )
                    .into_any_element()
                } else {
                    dot(tint).size(zpx(8.)).into_any_element()
                }
            }))
            // The tab number and the end button share one slot: the number
            // rests in it and gives way to the button under the pointer.
            .child(
                div()
                    .relative()
                    .flex_none()
                    .w(zpx(size::ICON_SMALL + 4.))
                    .h(zpx(size::ICON_SMALL + 4.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .children(tab.map(|number| {
                        let hidden = session.state != State::Ended;
                        fine(number.to_string())
                            .absolute()
                            .when(hidden, |number_box| {
                                number_box.group_hover(group.clone(), |n| n.opacity(0.))
                            })
                    }))
                    // Where a tab number would be: running with no pane.
                    .children(detached.then(|| {
                        div()
                            .absolute()
                            .group_hover(group.clone(), |icon| icon.opacity(0.))
                            .child(glyph(icon::DETACH, size::ICON_SMALL, color(theme::MUTED)))
                    }))
                    .when(session.state != State::Ended, |slot| {
                        slot.child(
                            hover_button(
                                SharedString::from(format!("end-{selector}")),
                                group.clone(),
                                icon::CLOSE,
                                false,
                            )
                            .on_click(cx.listener(
                                move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.end_session(end.clone(), window, cx);
                                },
                            )),
                        )
                    }),
            )
            .on_click(
                cx.listener(move |this, _, window, cx| this.open(selector.clone(), window, cx)),
            )
            .into_any_element()
    }
}
