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
        Glow, SNAPPY, card_header, chevron, dot, glyph, hover_button, keep_focus, line, meta,
        panel, zpx,
    },
    paths, programs,
    theme::{
        self, icon, radius, size, space,
        token::{self, Tone},
    },
    workspace::{self, Session, Space, State},
};
use gpui::{
    AnimationExt, AnyElement, Context, Div, Entity, FontWeight, Hsla, InteractiveElement,
    IntoElement, MouseButton, ParentElement, SharedString, SpringAnimation, Stateful,
    StatefulInteractiveElement, Styled, deferred, div, img, prelude::FluentBuilder,
};
use std::path::Path;

/// A closed space's tile; the open card's is larger.
pub(super) const TILE: f32 = 24.;
const CARD_TILE: f32 = 28.;
/// A closed space's header; with the card's padding it is `SPACE_ROW` tall.
const CLOSED_HEAD: f32 = size::SPACE_ROW - 8.;
/// The line under an open space's name.
const WHERE: f32 = 17.;
/// A session's row: its name's line, the line under it, and padding.
const SESSION_ROW: f32 = 47.;
/// A session's row with no line under its name.
const SOLO_ROW: f32 = 30.;
const EMPTY_ROW: f32 = 28.;
const WORKTREE_HEAD: f32 = 20.;
/// Between a card's rows.
const ROW_GAP: f32 = 2.;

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

fn groups<T>(items: Vec<T>, at: impl Fn(&T) -> usize) -> Vec<(usize, Vec<T>)> {
    let mut groups: Vec<(usize, Vec<T>)> = Vec::new();
    for item in items {
        let index = at(&item);
        match groups.iter_mut().find(|(group, _)| *group == index) {
            Some((_, group)) => group.push(item),
            None => groups.push((index, vec![item])),
        }
    }
    groups.sort_by_key(|(index, _)| *index);
    groups
}

fn shown_under(space: &Space, session: &Session) -> usize {
    group_of(space.worktree_of(session))
}

fn group_of(found: Option<(usize, &workspace::Worktree)>) -> usize {
    match found {
        Some((at, worktree)) if !worktree.hidden => at,
        _ => 0,
    }
}

fn worktree_head(label: String) -> Div {
    div()
        .h(zpx(WORKTREE_HEAD))
        .pl(zpx(space::S10))
        .flex()
        .flex_none()
        .items_center()
        .gap(zpx(space::S6))
        .child(glyph(icon::BRANCH, 11., token::text_muted()))
        .child(fine(label))
}

/// How tall a session's row is with `under` beneath its name.
fn row_height(under: &str) -> f32 {
    if under.is_empty() {
        SOLO_ROW
    } else {
        SESSION_ROW
    }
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
        pip.bg(token::raised()).border(zpx(1.5)).border_color(tint)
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
            .bg(token::raised())
            .child(pip(state_tint(session.state), hidden).size(zpx(light))),
    )
}

impl Shell {
    /// The fill under a row, easing in while the pointer is over it.
    fn hover_glow(&self, key: &str, tint: Hsla, cx: &mut gpui::App) -> Entity<Glow> {
        self.glows.get(
            crate::desktop::components::key("row-glow", key),
            (tint, radius::MD),
            cx,
        )
    }

    pub(super) fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let _bench = crate::desktop::bench::render(crate::desktop::bench::View::Sidebar);
        let focused = self.current_space().map(|space| space.path.clone());
        let dragging = self.space_drag(cx).map(|drag| drag.source.clone());
        let rows: Vec<AnyElement> = self
            .snapshot
            .spaces
            .iter()
            .enumerate()
            // Filtered after numbering: a drop is placed by a space's index.
            .filter(|(_, space)| {
                Some(&space.path) == focused.as_ref()
                    || !self.settings.flag("sidebar.hide_empty")
                    || space
                        .sessions
                        .iter()
                        .any(|session| session.state != State::Ended)
            })
            .map(|(index, space)| {
                let selected = Some(&space.path) == focused.as_ref();
                let open = if selected {
                    !self.folded.contains(&space.path)
                } else {
                    self.unfolded.contains(&space.path)
                };
                // A dragged space collapses, so it moves as one row.
                let open = open && dragging.as_ref() != Some(&space.path);
                self.space_card(index, space, open, selected, cx)
            })
            .collect();
        let body = panel()
            .bg(token::chrome())
            .id("sidebar-panel")
            .child(self.brand(cx))
            .child(
                div()
                    .id("spaces-head")
                    .mt(zpx(space::S14))
                    .mb(zpx(space::S6))
                    .h(zpx(36.))
                    .pl(zpx(22.))
                    .pr(zpx(space::S12))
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
                            .gap(zpx(space::S8))
                            .child(
                                div()
                                    .text_size(zpx(size::SMALL - 1.5))
                                    .text_color(token::text_secondary())
                                    .child("Spaces"),
                            )
                            .child(
                                div()
                                    .px(zpx(7.))
                                    .h(zpx(18.))
                                    .flex()
                                    .items_center()
                                    .rounded_full()
                                    .bg(token::raised())
                                    .text_size(zpx(size::LABEL - 1.))
                                    .text_color(token::text_muted())
                                    .child(self.snapshot.spaces.len().to_string()),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(zpx(space::S2))
                            .child(self.sidebar_options(cx))
                            .child(self.action_button(
                                "add-space",
                                icon::PLUS,
                                "Add a space",
                                cx,
                                |this, window, cx| this.show_add_space(window, cx),
                            )),
                    ),
            )
            .child(
                keep_focus(div())
                    .id("spaces")
                    .flex_1()
                    .min_h_0()
                    .px(zpx(space::S12))
                    .pt(zpx(space::S2))
                    .pb(zpx(space::S10))
                    .flex()
                    .flex_col()
                    .gap(zpx(space::S4))
                    .overflow_y_scroll()
                    .children(rows)
                    .when(self.snapshot.spaces.is_empty(), |list| {
                        list.child(div().px(zpx(space::S10)).child(meta("no spaces yet")))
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
            .child(self.sidebar_footer(cx))
            // A drop anywhere on the panel counts, even above the first row.
            .on_drop(
                cx.listener(|this, dragged: &DraggedSpace, _, cx| this.drop_space(dragged, cx)),
            );
        body.w(zpx(self.sidebar_width)).flex_none()
    }

    fn brand(&self, cx: &mut Context<Self>) -> impl IntoElement {
        card_header()
            .bg(token::chrome())
            .pl(zpx(20.))
            .pr(zpx(space::S12))
            .gap(zpx(space::S12))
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

    /// A space: a card whose header names it and folds it, over its
    /// sessions in tab order. Folding eases the card between its two
    /// heights; the header and the card stay the same elements throughout.
    fn space_card(
        &self,
        index: usize,
        space: &Space,
        open: bool,
        selected: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let group = SharedString::from(format!("space-{index}"));
        // Springs follow the space, not its place in the list.
        let spring = |part: &'static str| crate::desktop::components::keyed(part, &space.path);
        let ease = || SpringAnimation::new(SNAPPY).to(open);
        let name = div()
            .truncate()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(if open || selected {
                token::text()
            } else {
                token::text_secondary()
            })
            .child(space.name.clone());
        let under = div()
            .overflow_hidden()
            .child(self.space_where(space))
            .with_spring(spring("where"), ease(), |under, phase| {
                let shown = phase.0.clamp(0., 1.);
                under.h(zpx(WHERE * shown)).opacity(shown)
            });
        let header = div()
            .id(group.clone())
            .group(group.clone())
            .relative()
            .pl(zpx(space::S8))
            .pr(zpx(space::S6))
            .flex()
            .items_center()
            .gap(zpx(space::S12))
            .rounded(zpx(radius::MD))
            .on_hover(row_hover_listener(group.clone(), cx))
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
            // The chevron holds the last slot and never moves; under the
            // pointer the ⋯ button opens a slot before it, sliding the count
            // left.
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .children(
                        self.space_pips(space, cx)
                            .filter(|_| !open)
                            .map(|pips| pips.mr(zpx(space::S4))),
                    )
                    .child(
                        // The slot holds the button and the gap after it, so
                        // at zero width it takes no room at all.
                        div()
                            .flex_none()
                            .flex()
                            .overflow_hidden()
                            .child(div().flex_none().pr(zpx(space::S4)).child(self.space_more(
                                index,
                                space,
                                group.clone(),
                                cx,
                            )))
                            .with_spring(
                                spring("more"),
                                SpringAnimation::new(SNAPPY)
                                    .to(self.row_hover.as_ref() == Some(&group)
                                        || self.space_menu.as_ref() == Some(&space.path)),
                                |slot, phase| {
                                    let shown = phase.0.clamp(0., 1.);
                                    slot.w(zpx((size::ICON_SMALL + 8.) * shown))
                                },
                            ),
                    )
                    .child(self.space_fold(index, space, open, group.clone(), cx)),
            );
        // The whole card lights under the pointer on its header, as one
        // surface rather than a box inside a box.
        let lit = self.row_hover.as_ref() == Some(&group);
        let glow = div()
            .absolute()
            .inset_0()
            .rounded(zpx(radius::XL))
            .with_spring(
                spring("glow"),
                SpringAnimation::new(SNAPPY).to(lit),
                |glow, phase| glow.bg(token::wash(token::text()).opacity(phase.0.clamp(0., 1.))),
            );
        let header = self.space_actions(header, space, open, cx);
        let header = self.drag_source(header, space, cx).with_spring(
            spring("head"),
            ease(),
            |header, phase| {
                let shown = phase.0.clamp(0., 1.);
                header.h(zpx(CLOSED_HEAD + (size::SPACE_HEADER - CLOSED_HEAD) * shown))
            },
        );
        let sessions = self.space_sessions(space, cx);
        let empty = sessions.is_empty();
        let shown = self.shown_panes();
        let full = match sessions.len() {
            0 => EMPTY_ROW + ROW_GAP,
            _ => sessions
                .iter()
                .map(|(session, tab)| {
                    let (under, ..) = self.session_line(space, session, *tab, cx);
                    row_height(&under) + ROW_GAP
                })
                .sum(),
        };
        let at = |(session, _): &(&Session, Option<usize>)| shown_under(space, session);
        let groups = groups(sessions, at);
        let heads = groups.iter().filter(|(at, _)| *at > 0).count() as f32;
        let full = full + heads * (WORKTREE_HEAD + ROW_GAP);
        let body = div()
            .overflow_hidden()
            .child(
                div()
                    .pt(zpx(ROW_GAP))
                    .flex()
                    .flex_col()
                    .gap(zpx(ROW_GAP))
                    .children(groups.iter().flat_map(|(at, sessions)| {
                        let head = space
                            .worktrees
                            .get(*at)
                            .filter(|_| *at > 0)
                            .map(|worktree| worktree_head(worktree.label()).into_any_element());
                        let rows = sessions.iter().map(|(session, tab)| {
                            let on_screen = tab.is_some() && shown.contains(&session.selector);
                            self.session_row(space, session, *tab, on_screen, cx)
                                .into_any_element()
                        });
                        head.into_iter().chain(rows).collect::<Vec<_>>()
                    }))
                    .when(empty, |rows| rows.child(self.empty_row(space, cx))),
            )
            .with_spring(spring("body"), ease(), move |body, phase| {
                let shown = phase.0.clamp(0., 1.);
                body.h(zpx(full * shown)).opacity(shown)
            });
        let card = div()
            .id(("space-card", index))
            .relative()
            .my(zpx(space::S4))
            .p(zpx(space::S4))
            .flex()
            .flex_col()
            .rounded(zpx(radius::XL))
            .bg(token::raised())
            .border(line())
            .border_color(token::border_subtle())
            .child(glow)
            .child(header)
            .child(body);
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
            .gap(zpx(space::S6));
        let git = match self.space_git.get(&space.path) {
            None => return row,
            Some(Some(git)) if self.settings.flag("sidebar.git_stats") => git,
            Some(_) => {
                return row
                    .child(glyph(icon::FOLDER, 13., token::text_muted()))
                    .child(fine(paths::tilde(&space.path)).min_w_0());
            }
        };
        row.child(glyph(icon::BRANCH, 13., token::text_muted()))
            .child(
                fine(git.branch.clone().unwrap_or_else(|| "HEAD".into()))
                    .min_w_0()
                    .flex_shrink_1(),
            )
            .when(git.added > 0, |row| {
                row.child(
                    fine(format!("+{}", git.added))
                        .flex_none()
                        .text_color(Tone::Ok.solid()),
                )
            })
            .when(git.removed > 0, |row| {
                row.child(
                    fine(format!("−{}", git.removed))
                        .flex_none()
                        .text_color(Tone::Danger.solid()),
                )
            })
    }

    /// The chevron that folds and unfolds a space, turning as it does.
    fn space_fold(
        &self,
        index: usize,
        space: &Space,
        open: bool,
        group: SharedString,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let path = space.path.clone();
        div()
            .id(("space-fold", index))
            .size(zpx(size::ICON_SMALL + 4.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            // Faint at rest, so a card says it folds before it is pointed at.
            .opacity(0.55)
            .group_hover(group, |button| button.opacity(1.))
            .child(chevron(
                crate::desktop::components::keyed("space-turn", &space.path),
                open,
                token::text_muted(),
            ))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.toggle_space(&path);
                cx.notify();
            }))
    }

    fn empty_row(&self, space: &Space, cx: &mut Context<Self>) -> impl IntoElement {
        let group: SharedString = format!("space-empty-{}", space.path.display()).into();
        let active = self.focus.is_empty() && self.space_path.as_ref() == Some(&space.path);
        let path = space.path.clone();
        div()
            .id(group.clone())
            .group(group.clone())
            .h(zpx(EMPTY_ROW))
            .pl(zpx(space::S10))
            .flex()
            .items_center()
            .gap(zpx(space::S8))
            .flex_none()
            .rounded(zpx(radius::MD))
            .cursor_pointer()
            .text_size(zpx(size::SMALL))
            .text_color(token::text_muted())
            .when(active, |row| row.bg(Tone::Accent.tint_strong()))
            .map(|row| {
                let glow = self.hover_glow(&group, token::row_glow(), cx);
                row.on_hover(Glow::hover(&glow)).child(glow)
            })
            .child(glyph(icon::PLUS, 13., token::text_muted()))
            .child("New tab")
            .on_click(cx.listener(move |this, _, window, cx| {
                this.enter_space(path.clone(), window, cx);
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
        hover_button(("space-more", index), group, icon::MORE, menu_open).on_click(cx.listener(
            move |this, _, _, cx| {
                cx.stop_propagation();
                this.toggle_space_menu(path.clone(), cx);
            },
        ))
    }

    /// A space header's clicks: fold or unfold, menu on right click, and
    /// the menu itself under the header.
    fn space_actions(
        &self,
        row: Stateful<Div>,
        space: &Space,
        open: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let height = if open {
            size::SPACE_HEADER
        } else {
            CLOSED_HEAD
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
        // The header folds its card; the sessions are what open. No hand:
        // that is for sessions and buttons.
        .on_click(cx.listener(move |this, _, _, cx| {
            this.toggle_space(&toggled);
            cx.notify();
        }))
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
                .gap(zpx(space::S4))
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
    fn space_sessions<'a>(
        &self,
        space: &'a Space,
        cx: &gpui::App,
    ) -> Vec<(&'a Session, Option<usize>)> {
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
        let hides = |key| self.settings.flag(key);
        let focused =
            |session: &Session| session.selector == self.focus || session.id == self.focus;
        // The focused session always shows: hiding what is on screen would
        // leave the sidebar pointing nowhere.
        list.retain(|(session, _)| {
            let busy = self
                .agent(session, cx)
                .is_some_and(|agent| agent.working() || agent.wants_you())
                || busy_with(
                    session.is_shell(),
                    &session.program,
                    session.foreground.as_deref(),
                )
                .is_some();
            focused(session) || !(hides("sidebar.hide_idle") && !busy)
        });
        if self.settings.text("sidebar.sort") == "activity" {
            // Stable, so sessions of one rank keep their tab order.
            list.sort_by_key(|(session, _)| {
                std::cmp::Reverse(self.agent(session, cx).map_or(0, |agent| agent.rank()))
            });
        }
        list
    }

    /// The line under a session's name with its light and tint, "detached"
    /// spelled out when the setting asks.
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
                let light = Some(Tone::Warm.solid());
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
        let (under, light, under_tint) = self.session_line(space, session, tab, cx);
        let detached = tab.is_none() && session.state == State::Live;
        let lines = !under.is_empty();
        // The text and badge fade; the detach icon at the right does not.
        let text_opacity = if detached { DETACHED_TEXT } else { 1. };
        let tint = if active {
            token::text()
        } else if session.state == State::Ended {
            token::text_muted()
        } else {
            token::text_secondary()
        };
        let end = selector.clone();
        div()
            .id(group.clone())
            .group(group.clone())
            .py(zpx(space::S4))
            .pl(zpx(space::S10))
            .pr(zpx(space::S8))
            .flex()
            .items_center()
            .gap(zpx(space::S10))
            .h(zpx(row_height(&under)))
            .flex_none()
            .rounded(zpx(radius::MD))
            .cursor_pointer()
            // Three states: focused, on screen in a split, and not open.
            .when(active, |row| row.bg(Tone::Accent.tint_strong()))
            .when(shown && !active, |row| row.bg(token::hover_raised()))
            .map(|row| {
                let glow = self.hover_glow(&group, token::row_glow(), cx);
                row.on_hover(Glow::hover(&glow)).child(glow)
            })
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
                            .text_color(tint)
                            .opacity(text_opacity)
                            .child(self.tab_label(session)),
                    )
                    .when(lines, |text| {
                        text.child(
                            fine(under)
                                .truncate()
                                .opacity(text_opacity)
                                .when_some(under_tint, |line, tint| line.text_color(tint)),
                        )
                    }),
            )
            .children(light.map(|tint| {
                if working {
                    self.spinners
                        .get(
                            crate::desktop::components::key("row-working", &selector),
                            (crate::desktop::components::WORKING, tint),
                            cx,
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
                            .child(glyph(icon::DETACH, size::ICON_SMALL, token::text_muted()))
                    }))
                    .when(session.state != State::Ended, |slot| {
                        slot.child(
                            hover_button(
                                crate::desktop::components::keyed("end", &selector),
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

#[cfg(test)]
mod tests {
    use super::{group_of, groups};
    use crate::desktop::workspace::Worktree;

    #[test]
    fn a_hidden_worktrees_sessions_show_in_the_main_group() {
        let worktree = |hidden: bool| Worktree {
            id: "w".into(),
            path: "/w".into(),
            main: false,
            branch: Some("fix".into()),
            head: None,
            locked: false,
            prunable: false,
            hidden,
            name: None,
            sessions: vec!["a".into()],
        };
        let (shown, hidden) = (worktree(false), worktree(true));
        assert_eq!(group_of(Some((2, &shown))), 2);
        assert_eq!(group_of(Some((2, &hidden))), 0);
        assert_eq!(group_of(None), 0);
        let rows = vec![("a", group_of(Some((1, &hidden)))), ("b", 0)];
        let grouped = groups(rows, |row| row.1);
        assert_eq!(grouped.len(), 1, "no header group for a hidden worktree");
    }

    #[test]
    fn sessions_group_by_worktree_with_the_main_one_first() {
        let rows = vec![("a", 0), ("b", 2), ("c", 0), ("d", 1), ("e", 2)];
        let grouped: Vec<(usize, Vec<&str>)> = groups(rows, |row| row.1)
            .into_iter()
            .map(|(at, rows)| (at, rows.into_iter().map(|row| row.0).collect()))
            .collect();
        assert_eq!(
            grouped,
            [(0, vec!["a", "c"]), (1, vec!["d"]), (2, vec!["b", "e"])]
        );
        let alone = groups(vec![("a", 0), ("b", 0)], |row| row.1);
        assert_eq!(alone.len(), 1);
        assert!(groups(Vec::<(&str, usize)>::new(), |row| row.1).is_empty());
    }
}
