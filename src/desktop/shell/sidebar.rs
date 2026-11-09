//! The sidebar card: brand, agents, and spaces with their sessions. The open
//! space is a card with its branch, sessions, and a new-session row; the rest
//! are one-line rows.
use super::{
    Rename, Shell,
    agents::Agent,
    format::{program_badge, short_age, state_tint},
    space_drag::DraggedSpace,
};
use crate::desktop::{
    components::{
        card_header, dot, glyph, hover_button, keep_focus, label, line, meta, panel, zpx,
    },
    paths,
    theme::{self, color, icon, size},
    workspace::{self, Session, Space, State},
};
use gpui::{
    AnyElement, Context, Div, FontWeight, Hsla, InteractiveElement, IntoElement, MouseButton,
    ParentElement, SharedString, Stateful, StatefulInteractiveElement, Styled, deferred, div,
    prelude::FluentBuilder,
};
use std::path::Path;

/// A closed space's tile; the open card's is larger.
pub(super) const TILE: f32 = 24.;
const CARD_TILE: f32 = 28.;

/// A space's tile: its colour faintly behind its first letter in full.
pub(super) fn space_badge(name: &str, tile: f32) -> impl IntoElement {
    let initial = name
        .chars()
        .next()
        .unwrap_or('?')
        .to_uppercase()
        .to_string();
    let tint = theme::badge(name);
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
        .child(initial)
}

/// Fine mono text under a session's name.
fn fine(text: impl Into<SharedString>) -> Div {
    meta(text).text_size(zpx(size::LABEL)).line_height(zpx(17.))
}

/// A closed space's running count: green for live sessions, amber when only
/// recovered ones remain, nothing when none run. An agent wanting the user
/// lends its light instead.
fn space_status(space: &Space, attention: Option<Hsla>) -> Option<Div> {
    let (count, tint) = match (space.count(State::Live), space.count(State::Recovered)) {
        (0, 0) => return None,
        (0, recovered) => (recovered, color(theme::WARN)),
        (live, _) => (live, color(theme::OK)),
    };
    let tint = attention.unwrap_or(tint);
    Some(
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(zpx(5.))
            .child(dot(tint).size(zpx(6.)))
            .child(fine(count.to_string())),
    )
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

/// A session's program tile with its state light on the corner; faded for
/// a session in no tab.
fn session_badge(session: &Session, detached: bool) -> Div {
    program_badge(session, 24.)
        .when(detached, |badge| badge.opacity(0.6))
        .child(
            dot(state_tint(session.state))
                .absolute()
                .right(zpx(-3.))
                .bottom(zpx(-3.))
                .size(zpx(9.))
                .border(zpx(2.))
                .border_color(color(theme::RAISED)),
        )
}

impl Shell {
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
            .mx(zpx(8.))
            .mt(zpx(8.))
            .h(zpx(size::ROW))
            .px(zpx(10.))
            .flex()
            .items_center()
            .gap(zpx(8.))
            .rounded(zpx(size::CONTROL_RADIUS))
            .text_color(color(theme::SUBTLE))
            .child(glyph(icon::AGENT, size::ICON, color(theme::MUTED)))
            .child(div().flex_1().child("Agents"))
            .when_some(waiting, |row, waiting| {
                row.child(fine(waiting).text_color(tint))
            })
            .child(dot(tint))
            .child(meta(agents.len().to_string()).flex_none())
            .when_some(target, |row, target| {
                row.cursor_pointer()
                    .hover(|row| row.bg(color(theme::RAISED)))
                    .on_click(
                        cx.listener(move |this, _, window, cx| {
                            this.open(target.clone(), window, cx)
                        }),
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
            .child(self.agents_row(cx))
            .child(
                div()
                    .id("spaces-head")
                    .mt(zpx(10.))
                    .pl(zpx(18.))
                    .pr(zpx(8.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .on_drag_move(
                        cx.listener(|this, event, _, cx| this.drag_above_spaces(event, cx)),
                    )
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
            // A drop anywhere on the panel counts, even above the first row.
            .on_drop(
                cx.listener(|this, dragged: &DraggedSpace, _, cx| this.drop_space(dragged, cx)),
            );
        body.w(zpx(self.sidebar_width)).flex_none()
    }

    fn brand(&self, cx: &mut Context<Self>) -> impl IntoElement {
        card_header()
            .bg(color(theme::CHROME))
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

    /// A closed space: tile, name, running count, and the ⋯ button.
    fn space_row(
        &self,
        index: usize,
        space: &Space,
        selected: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let group = SharedString::from(format!("space-{index}"));
        let name = match self.rename_field(&Rename::Space(space.path.clone()), cx) {
            Some(field) => field,
            None => div()
                .truncate()
                .text_color(color(if selected { theme::TEXT } else { theme::SUBTLE }))
                .child(space.name.clone()),
        };
        let row = div()
            .id(group.clone())
            .group(group.clone())
            .relative()
            .h(zpx(size::SPACE_ROW))
            .pl(zpx(10.))
            .pr(zpx(6.))
            .flex()
            .items_center()
            .gap(zpx(12.))
            .rounded(zpx(size::CONTROL_RADIUS))
            .cursor_pointer()
            .when(selected, |row| row.bg(color(theme::RAISED)))
            .hover(|row| row.bg(color(theme::RAISED)))
            .child(space_badge(&space.name, TILE))
            .child(div().flex_1().min_w_0().child(name))
            .children(space_status(space, self.space_attention(space, cx)))
            .child(self.space_more(index, space, group, cx));
        let row = self.space_actions(row, space, true, cx);
        let row = self.drag_source(row, space, cx);
        self.drop_target(row, index, space, cx).into_any_element()
    }

    /// The open space: a card holding its header, its sessions in tab
    /// order, and a row that starts a new one.
    fn space_card(&self, index: usize, space: &Space, cx: &mut Context<Self>) -> AnyElement {
        let group = SharedString::from(format!("space-{index}"));
        let field = self.rename_field(&Rename::Space(space.path.clone()), cx);
        let (name, under) = match field {
            Some(field) => (field, fine("Enter save · Esc cancel").into_any_element()),
            None => (
                div()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(color(theme::TEXT))
                    .child(space.name.clone()),
                self.space_where(space).into_any_element(),
            ),
        };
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
            .child(space_badge(&space.name, CARD_TILE))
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

    /// Under the open space's name: its branch and the lines changed since
    /// the last commit, or its folder outside git. Blank until first read,
    /// rather than briefly showing the folder for a repository.
    fn space_where(&self, space: &Space) -> Div {
        let row = div()
            .min_w_0()
            .min_h(zpx(17.))
            .flex()
            .items_center()
            .gap(zpx(6.));
        let git = match self.space_git.get(&space.path) {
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

    /// The light of the space's most urgent agent that wants the user.
    fn space_attention(&self, space: &Space, cx: &gpui::App) -> Option<Hsla> {
        space
            .sessions
            .iter()
            .filter_map(|session| self.agent(session, cx))
            .filter(|agent| agent.wants_you())
            .max_by_key(|agent| (agent.rank(), agent.at))
            .and_then(|agent| agent.tint())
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
        for (number, &index) in self.space_tabs().iter().enumerate() {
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
            let under = match session.state {
                State::Live => format!("{place} · {}", short_age(session.age())),
                State::Recovered => format!("recovered · {place}"),
                State::Ended => format!("ended · {place}"),
            };
            return (under, None, None);
        };
        let light = agent.tint();
        (agent.line(), light, light.filter(|_| agent.wants_you()))
    }

    /// A session in the open space: its program, name over where it is, and
    /// its tab's number. One in no tab is dimmed; clicking opens it in a tab.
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
        let group = SharedString::from(format!("session-{selector}"));
        let (under, light, under_tint) = self.session_under(space, session, cx);
        let tint = if active {
            theme::TEXT
        } else if session.state == State::Ended || tab.is_none() {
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
            .when(tab.is_none(), |row| row.opacity(0.6))
            .hover(|row| row.bg(color(theme::TEXT).opacity(0.06)))
            .child(session_badge(session, tab.is_none()))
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
                            .child(self.tab_label(session)),
                    )
                    .child(
                        fine(under)
                            .truncate()
                            .when_some(under_tint, |line, tint| line.text_color(tint)),
                    ),
            )
            .children(light.map(|tint| dot(tint).size(zpx(8.))))
            .children(tab.map(|number| fine(number.to_string()).flex_none()))
            .when(session.state != State::Ended, |row| {
                row.child(
                    hover_button(
                        SharedString::from(format!("end-{selector}")),
                        group,
                        icon::CLOSE,
                        false,
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.end_session(end.clone(), window, cx);
                    })),
                )
            })
            .on_click(
                cx.listener(move |this, _, window, cx| this.open(selector.clone(), window, cx)),
            )
            .into_any_element()
    }
}
