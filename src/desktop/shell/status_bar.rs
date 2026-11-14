//! The window-wide status bar, fixed along the bottom edge under every card.
use super::{Shell, agents::AgentSummary};
use crate::desktop::{
    components::{Tooltip, copy_chip, divider, dot, glyph, line, status_item, zpx},
    paths::{shorten, tilde},
    theme::{self, color, icon, size},
    workspace::SpaceGit,
};
use gpui::{
    AnyElement, Bounds, Context, Div, ElementId, InteractiveElement, IntoElement, ParentElement,
    Pixels, Stateful, StatefulInteractiveElement, Styled, Window, canvas, div,
    prelude::FluentBuilder,
};
use std::{cell::Cell, rc::Rc};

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

pub(super) fn status_button(id: impl Into<ElementId>, open: bool) -> Stateful<Div> {
    div()
        .id(id)
        .h(zpx(26.))
        .px(zpx(8.))
        .flex()
        .items_center()
        .rounded(zpx(size::CONTROL_RADIUS - 2.))
        .cursor_pointer()
        .when(open, |button| button.bg(color(theme::RAISED)))
        .hover(|button| button.bg(color(theme::RAISED)))
}

fn mark(symbol: &'static str, n: usize, tint: u32) -> Option<Div> {
    (n > 0).then(|| {
        status_item(tint)
            .gap(zpx(1.))
            .child(symbol)
            .child(n.to_string())
    })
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
    }

    pub(super) fn close_menus(&mut self) {
        self.space_menu = None;
        self.files_menu = false;
        self.tab_menu = None;
        self.session_menu = None;
        self.close_status_menus();
        self.help_menu = false;
        self.sidebar_menu = false;
    }

    fn git_status(&self) -> Option<Div> {
        let show = |key| self.settings.flag(key);
        let git = self.snapshot.cwd_git.as_ref()?;
        let group = status_item(theme::MUTED)
            .gap(zpx(12.))
            .when(show("status.branch"), |group| {
                group.child(
                    status_item(theme::MUTED)
                        .gap(zpx(6.))
                        .child(glyph(icon::BRANCH, size::ICON_SMALL, color(theme::MUTED)))
                        .child(git.branch.clone().unwrap_or_else(|| "HEAD".into())),
                )
            });
        if !show("status.changed") {
            return Some(group);
        }
        Some(if self.settings.text("status.git_style") != "detailed" {
            self.symbol_marks(group, git)
        } else {
            self.detailed_marks(group, git)
        })
    }

    fn symbol_marks(&self, group: Div, git: &SpaceGit) -> Div {
        let files = &self.snapshot.git;
        let marks = [
            mark("⇡", git.ahead, theme::MUTED),
            mark("⇣", git.behind, theme::MUTED),
            mark("=", files.conflicted, theme::DANGER),
            mark("+", files.staged, theme::OK),
            mark("!", files.modified, theme::WARM),
            mark("?", files.untracked, theme::MUTED),
            mark("$", git.stashes, theme::MUTED),
        ];
        group.child(
            status_item(theme::MUTED)
                .gap(zpx(8.))
                .children(marks.into_iter().flatten()),
        )
    }

    fn detailed_marks(&self, group: Div, git: &SpaceGit) -> Div {
        let files = &self.snapshot.git;
        let upstream = [
            mark("⇡", git.ahead, theme::MUTED),
            mark("⇣", git.behind, theme::MUTED),
        ];
        group
            .children(upstream.into_iter().flatten())
            .when(git.files > 0, |group| {
                group
                    .child(
                        status_item(theme::WARM)
                            .gap(zpx(4.))
                            .child("~")
                            .child(git.files.to_string()),
                    )
                    .child(
                        status_item(theme::MUTED)
                            .gap(zpx(6.))
                            .child(
                                div()
                                    .text_color(color(theme::OK))
                                    .child(format!("+{}", git.added)),
                            )
                            .child(
                                div()
                                    .text_color(color(theme::DANGER))
                                    .child(format!("−{}", git.removed)),
                            ),
                    )
            })
            .when(files.conflicted > 0, |group| {
                group.child(
                    status_item(theme::DANGER)
                        .gap(zpx(4.))
                        .child(div().font_weight(gpui::FontWeight::BOLD).child("!"))
                        .child(files.conflicted.to_string()),
                )
            })
            .when(git.stashes > 0, |group| {
                group.child(
                    status_item(theme::MUTED)
                        .gap(zpx(5.))
                        .child(glyph(icon::STASH, size::ICON_SMALL, color(theme::MUTED)))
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
            .rounded(zpx(size::CONTROL_RADIUS - 2.))
            .hover(|item| item.bg(color(theme::RAISED)))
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
            .pl(zpx(8.))
            .pr(zpx(6.))
            .flex()
            .items_center()
            .gap(zpx(16.))
            .border_t(line())
            .border_color(color(theme::BORDER))
            .bg(color(theme::PANE))
            .font_family(theme::MONO)
            .text_size(zpx(if compact { size::LABEL } else { size::META }))
            .text_color(color(theme::MUTED))
            .when_some(agents, |bar, agents| bar.child(agents).child(divider(18.)))
            .children(directory)
            .when(self.snapshot.core_error.is_some(), |bar| {
                bar.child(
                    status_item(theme::DANGER)
                        .child(dot(color(theme::DANGER)))
                        .child("core unreachable"),
                )
            })
            .children(self.git_status())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(color(theme::SUBTLE))
                    .children(notice),
            )
            .children(self.server_item(cx))
            .when(show("status.usage"), |bar| {
                bar.children(self.usage_meter(cx))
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
}
