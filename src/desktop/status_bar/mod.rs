//! The window-wide status bar, fixed along the bottom edge under every card.
mod branch;
mod changes;
mod server;

pub(crate) use branch::BranchMenu;
pub(crate) use changes::{ChangeAction, ChangesMenu};

use super::agents::AgentSummary;
use crate::desktop::{
    shell::{Shell, format::age_text},
    ui::{
        components::{Tooltip, copy_chip, divider, dot, glyph, line, status_item, zpx},
        paths::{shorten, tilde},
        theme::{
            self, icon, radius, size, space,
            token::{self, Tone},
        },
    },
    workspace::SpaceGit,
};
use gpui::{
    AnyElement, App, Bounds, Context, Div, ElementId, Hsla, InteractiveElement, IntoElement,
    ParentElement, Pixels, Stateful, StatefulInteractiveElement, Styled, Window, canvas, div,
    prelude::FluentBuilder,
};
use std::{
    cell::Cell,
    rc::Rc,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// The directory shows at most this many characters.
const PATH_CHARS: usize = 32;

pub(super) type Spot = Rc<Cell<Bounds<Pixels>>>;

pub(super) fn measure(spot: &Spot) -> impl IntoElement {
    let spot = spot.clone();
    canvas(move |area, _, _| spot.set(area), |_, _, _, _| {})
        .absolute()
        .inset_0()
}

pub(super) fn above(spot: &Spot, popup: impl IntoElement, window: &Window) -> AnyElement {
    let right = (window.viewport_size().width - spot.get().right()).max(gpui::px(8.));
    div()
        .absolute()
        .right(right)
        .bottom(zpx(size::FOOTER + 4.))
        .child(popup)
        .into_any_element()
}

fn chip_above(spot: &Spot, popup: impl IntoElement, width: f32, window: &Window) -> AnyElement {
    let width = zpx(width).to_pixels(window.rem_size());
    let room = window.viewport_size().width - width - gpui::px(8.);
    let left = spot.get().center().x - width / 2.;
    div()
        .absolute()
        .left(left.min(room).max(gpui::px(8.)))
        .bottom(zpx(size::FOOTER + 4.))
        .child(popup)
        .into_any_element()
}

pub(super) fn status_button(id: impl Into<ElementId>, open: bool) -> Stateful<Div> {
    div()
        .id(id)
        .h(zpx(26.))
        .px(zpx(space::S6))
        .flex()
        .items_center()
        .rounded(zpx(radius::SM))
        .cursor_pointer()
        .when(open, |button| button.bg(token::raised()))
        .hover(|button| button.bg(token::raised()))
}

fn mark(symbol: &'static str, n: usize, tint: Hsla) -> Option<Div> {
    (n > 0).then(|| {
        status_item(tint)
            .gap(zpx(1.))
            .child(symbol)
            .child(n.to_string())
    })
}

static CLOCK_TICKING: AtomicBool = AtomicBool::new(false);
static CLOCK_SHOWN: AtomicBool = AtomicBool::new(false);

/// Repaints at each minute so the clock turns over; stops once a minute
/// passes with no clock drawn.
fn tick_clock(cx: &mut App) {
    CLOCK_SHOWN.store(true, Ordering::Relaxed);
    if CLOCK_TICKING.swap(true, Ordering::Relaxed) {
        return;
    }
    cx.spawn(async move |cx| {
        while CLOCK_SHOWN.swap(false, Ordering::Relaxed) {
            cx.background_executor()
                .timer(to_next_minute(SystemTime::now()))
                .await;
            cx.update(|cx| cx.refresh_windows());
        }
        CLOCK_TICKING.store(false, Ordering::Relaxed);
    })
    .detach();
}

fn to_next_minute(now: SystemTime) -> Duration {
    let into = now
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        % 60_000;
    Duration::from_millis((60_000 - into) as u64)
}

fn next_agent<'a>(targets: &[&'a str], focus: &str) -> Option<&'a str> {
    let after = targets
        .iter()
        .position(|target| *target == focus)
        .map_or(0, |at| at + 1);
    targets.get(after % targets.len().max(1)).copied()
}

impl Shell {
    pub(super) fn close_status_menus(&mut self) {
        self.usage_open = false;
        self.server_open = false;
        self.clones.open = false;
        self.branch_menu = None;
        self.changes_menu = None;
    }

    pub(super) fn menu_opened_at(&self, pressed: gpui::Point<gpui::Pixels>) -> bool {
        self.menu_point == Some(pressed)
            || self.tab_menu.is_some_and(|menu| menu.at == pressed)
            || self
                .session_menu
                .as_ref()
                .is_some_and(|menu| menu.at == pressed)
            || self
                .file_menu
                .as_ref()
                .is_some_and(|menu| menu.at == pressed)
            || self
                .git_panel
                .menu
                .as_ref()
                .is_some_and(|menu| menu.at == pressed)
            || self
                .pulls
                .menu
                .as_ref()
                .is_some_and(|menu| menu.at == pressed)
    }

    pub(super) fn close_menus(&mut self) {
        self.space_menu = None;
        self.files_menu = false;
        self.tab_menu = None;
        self.session_menu = None;
        self.worktree_menu = None;
        self.file_menu = None;
        self.git_panel.menu = None;
        self.pulls.menu = None;
        self.menu_point = None;
        self.new_tab_menu = false;
        self.close_status_menus();
        self.help_menu = false;
        self.sidebar_menu = false;
    }

    fn git_status(&self, cx: &mut Context<Self>) -> Option<Div> {
        let show = |key| self.settings.flag(key);
        let git = self.snapshot.cwd_git.as_ref()?;
        let name = git.branch.clone().unwrap_or_else(|| "HEAD".into());
        let group = status_item(token::text_muted())
            .gap_0()
            .when(show("status.branch"), |group| {
                group.child(self.branch_item(name, cx))
            });
        if !show("status.changed") {
            return Some(group);
        }
        let quiet =
            git.ahead + git.behind + git.files + git.stashes + self.snapshot.git.conflicted == 0;
        if quiet {
            return Some(group);
        }
        let marks = self.git_marks(git);
        Some(group.child(self.changes_item(marks, cx)))
    }

    fn git_marks(&self, git: &SpaceGit) -> Div {
        let files = &self.snapshot.git;
        let upstream = [
            mark("⇡", git.ahead, token::text_muted()),
            mark("⇣", git.behind, token::text_muted()),
            mark("~", git.files, Tone::Warm.solid()),
        ];
        status_item(token::text_muted())
            .children(upstream.into_iter().flatten())
            .when(git.files > 0, |marks| {
                marks
                    .child(
                        div()
                            .text_color(Tone::Ok.solid())
                            .child(format!("+{}", git.added)),
                    )
                    .child(
                        div()
                            .text_color(Tone::Danger.solid())
                            .child(format!("−{}", git.removed)),
                    )
            })
            .when(files.conflicted > 0, |marks| {
                marks.child(
                    status_item(Tone::Danger.solid())
                        .gap(zpx(1.))
                        .child(div().font_weight(gpui::FontWeight::BOLD).child("!"))
                        .child(files.conflicted.to_string()),
                )
            })
            .when(git.stashes > 0, |marks| {
                marks.child(
                    status_item(token::text_muted())
                        .gap(zpx(space::S4))
                        .child(glyph(icon::STASH, size::ICON_SMALL, token::text_muted()))
                        .child(git.stashes.to_string()),
                )
            })
    }

    fn agents_item(&self, cx: &mut Context<Self>) -> AnyElement {
        let agents = self.agents(cx);
        let summary = AgentSummary::of(agents.iter().map(|(_, agent)| agent));
        let mark = self.agent_marks.get(0, summary.mood(), cx);
        let targets: Vec<&str> = agents
            .iter()
            .filter(|(_, agent)| agent.wants_you())
            .map(|(session, _)| session.selector.as_str())
            .collect();
        let target = next_agent(&targets, &self.focus).map(str::to_owned);
        let hint = target
            .as_ref()
            .map(|_| "Click to go to the next one".into());
        div()
            .id("agents")
            .flex_none()
            .rounded(zpx(radius::SM))
            .hover(|item| item.bg(token::raised()))
            .tooltip(Tooltip::build(summary.describe().into(), hint))
            .child(mark)
            .when_some(target, |item, target| {
                item.cursor_pointer().on_click(
                    cx.listener(move |this, _, window, cx| this.open(target.clone(), window, cx)),
                )
            })
            .into_any_element()
    }

    pub(super) fn status_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let _bench = crate::desktop::bench::render(crate::desktop::bench::View::StatusBar);
        let notice = self.error.clone().or_else(|| self.status.notice.clone());
        let show = |key| self.settings.flag(key);
        let compact = self.settings.text("status.size") == "compact";
        let agents = show("status.agents").then(|| self.agents_item(cx));
        let directory = self.cwd().filter(|_| show("status.folder")).map(|cwd| {
            let full = tilde(&cwd);
            copy_chip(
                "status-directory",
                icon::FOLDER,
                shorten(&full, PATH_CHARS),
                full,
            )
        });
        div()
            .h(zpx(if compact {
                size::FOOTER - 8.
            } else {
                size::FOOTER
            }))
            .flex_none()
            // The directory chip's own padding lines its icon up with the edge.
            .px(zpx(space::S6))
            .flex()
            .items_center()
            .border_t(line())
            .border_color(token::border())
            .bg(token::pane())
            .font_family(theme::MONO)
            .text_size(zpx(if compact { size::LABEL } else { size::META }))
            .text_color(token::text_muted())
            .when_some(agents, |bar, agents| {
                bar.child(agents).child(divider(18.).mx(zpx(space::S6)))
            })
            .children(directory)
            .when(self.snapshot.core_error.is_some(), |bar| {
                bar.child(
                    status_item(Tone::Danger.solid())
                        .px(zpx(space::S6))
                        .child(dot(Tone::Danger.solid()))
                        .child("core unreachable"),
                )
            })
            .children(self.git_status(cx))
            .child(
                div()
                    .px(zpx(space::S6))
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(token::text_secondary())
                    .children(notice),
            )
            .children(self.clone_item(cx))
            .children(self.update_item(cx))
            .children(self.server_item(cx))
            .when(show("status.usage"), |bar| {
                bar.children(self.usage_meter(cx))
            })
            .when(show("status.clock"), |bar| {
                tick_clock(cx);
                bar.child(
                    status_item(token::text_secondary())
                        .flex_none()
                        .px(zpx(space::S6))
                        .child(age_text(Duration::ZERO, "clock")),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clicking_the_agents_walks_through_them() {
        let targets = ["a", "b", "c"];
        assert_eq!(next_agent(&targets, "x"), Some("a"));
        assert_eq!(next_agent(&targets, "a"), Some("b"));
        assert_eq!(next_agent(&targets, "c"), Some("a"));
        assert_eq!(next_agent(&[], "a"), None);
    }

    #[test]
    fn the_clock_wakes_on_the_minute() {
        let at = |ms| UNIX_EPOCH + Duration::from_millis(ms);
        assert_eq!(to_next_minute(at(120_000)), Duration::from_secs(60));
        assert_eq!(to_next_minute(at(179_250)), Duration::from_millis(750));
    }
}
