//! The window-wide status bar, fixed along the bottom edge under every card.
use super::{
    Shell,
    agents::{Agent, AgentSummary},
};
use crate::desktop::{
    components::{Glow, Tooltip, copy_chip, dot, glyph, line, mix, status_item, zpx},
    paths::{shorten, tilde},
    theme::{self, color, icon, size},
};
use gpui::{
    AnyElement, Context, Div, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder,
};

/// The directory shows at most this many characters.
const PATH_CHARS: usize = 32;
const LISTED_AGENTS: usize = 8;

fn agents_list<'a>(agents: impl Iterator<Item = (String, &'a Agent)>) -> Option<SharedString> {
    let mut lines: Vec<String> = Vec::new();
    let mut more = 0;
    for (name, agent) in agents {
        if lines.len() < LISTED_AGENTS {
            lines.push(format!("{name} · {}", agent.line()));
        } else {
            more += 1;
        }
    }
    if more > 0 {
        lines.push(format!("+{more} more"));
    }
    (!lines.is_empty()).then(|| lines.join("\n").into())
}

impl Shell {
    /// The open space's git state as one group, all from the same diff the
    /// sidebar shows: the branch, then the tracked files edited and the
    /// lines added and removed in them.
    fn git_status(&self) -> Option<Div> {
        let show = |key| self.settings.flag(key);
        let space = self.current_space()?;
        let git = self.space_git.get(&space.path)?.as_ref()?;
        let count = |text: String, tint| div().text_color(color(tint)).child(text);
        let group = status_item(theme::MUTED)
            .gap(zpx(12.))
            .when(show("status.branch"), |group| {
                group.child(
                    status_item(theme::MUTED)
                        .gap(zpx(6.))
                        .child(glyph(icon::BRANCH, size::ICON_SMALL, color(theme::MUTED)))
                        .child(git.branch.clone().unwrap_or_else(|| "HEAD".into())),
                )
            })
            .when(git.files > 0 && show("status.changed"), |group| {
                group
                    .child(
                        status_item(theme::WARM)
                            .gap(zpx(4.))
                            .child(glyph(icon::CHANGES, size::ICON_SMALL, color(theme::WARM)))
                            .child(git.files.to_string()),
                    )
                    .child(
                        status_item(theme::MUTED)
                            .gap(zpx(6.))
                            .child(count(format!("+{}", git.added), theme::OK))
                            .child(count(format!("−{}", git.removed), theme::DANGER)),
                    )
            });
        Some(group)
    }

    fn agents_item(&self, cx: &mut Context<Self>) -> AnyElement {
        let agents = self.agents(cx);
        let summary = AgentSummary::of(agents.iter().map(|(_, agent)| agent));
        let mark = self.agent_marks.get(0, summary.mood(), cx);
        let target = agents.first().map(|(session, _)| session.selector.clone());
        let details = agents_list(
            agents
                .iter()
                .map(|(session, agent)| (self.pane_title(&session.selector), agent)),
        );
        let hover = mix(color(theme::PANE), color(theme::RAISED), 0.62);
        let glow = self.hover_glow("agents", hover, cx);
        let item = div()
            .id("agents")
            .relative()
            .flex_none()
            .rounded(zpx(size::CONTROL_RADIUS))
            .tooltip(Tooltip::build(summary.describe().into(), details))
            .on_hover(Glow::hover(&glow))
            .child(glow)
            .child(mark);
        match target {
            Some(target) => item
                .cursor_pointer()
                .on_click(
                    cx.listener(move |this, _, window, cx| this.open(target.clone(), window, cx)),
                )
                .into_any_element(),
            None => item.into_any_element(),
        }
    }

    pub(super) fn status_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let _bench = crate::desktop::bench::render(crate::desktop::bench::View::StatusBar);
        let notice = self.error.clone().or_else(|| self.status.notice.clone());
        let show = |key| self.settings.flag(key);
        let compact = self.settings.text("status.size") == "compact";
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
            .when(show("status.agents"), |bar| bar.child(self.agents_item(cx)))
            .children(self.server_item(cx))
            .when(show("status.usage"), |bar| {
                bar.children(self.usage_meter(cx))
            })
    }
}
