use super::{
    diff::Source,
    panel::{MenuTarget, Picked},
};
use crate::desktop::{
    files::{drag::DraggedFile, line_totals},
    shell::{
        Shell,
        format::{day_groups, short_age},
    },
    ui::{
        components::{Changed, InputState, glyph, group_header, meta, skeleton, tag, zpx},
        theme::{
            self, icon, size, space,
            token::{self, Tone},
        },
    },
};
use gpui::{
    AnyElement, AppContext, Context, Div, Entity, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Subscription, Window, div, prelude::FluentBuilder,
};
use limora_git::log::{Commit, PAGE, Ref, RefKind};
use std::time::SystemTime;

pub(crate) fn history_input(
    window: &mut Window,
    cx: &mut Context<Shell>,
) -> (Entity<InputState>, Subscription) {
    let input = cx.new(|cx| InputState::new("Find commits", window, cx));
    let changes = cx.subscribe_in(&input, window, |_, _, _: &Changed, _, cx| cx.notify());
    (input, changes)
}

impl Shell {
    pub(crate) fn commit_list(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        if !self.snapshot.commits_read {
            return vec![
                div()
                    .px(zpx(theme::space::S16))
                    .pt(zpx(space::S14))
                    .child(skeleton(
                        "history-loading",
                        &[0.3, 0.9, 0.75, 0.85, 0.6, 0.8, 0.7],
                        size::META,
                    ))
                    .into_any_element(),
            ];
        }
        let wanted = self
            .history_search
            .then(|| self.history_input.read(cx).text().trim().to_lowercase());
        let commits: Vec<(usize, &Commit)> = self
            .snapshot
            .commits
            .iter()
            .enumerate()
            .filter(|(_, commit)| {
                wanted
                    .as_deref()
                    .is_none_or(|wanted| matches(commit, wanted))
            })
            .collect();
        if commits.is_empty() {
            let empty = if self.snapshot.commits.is_empty() {
                "no commits"
            } else {
                "no matching commits"
            };
            return vec![
                div()
                    .px(zpx(theme::space::S16))
                    .child(meta(empty))
                    .into_any_element(),
            ];
        }
        let now = SystemTime::now();
        let unpushed = commits.iter().filter(|(_, c)| c.unpushed).count();
        let mut days = day_groups(
            commits
                .iter()
                .filter(|(_, c)| !c.unpushed)
                .map(|(_, c)| c.time),
            now,
        )
        .into_iter();
        let mut rows = Vec::new();
        let mut group = None;
        for (index, commit) in commits {
            let name = if commit.unpushed {
                "Not pushed"
            } else {
                days.next().unwrap_or("Earlier")
            };
            if group != Some(name) {
                group = Some(name);
                let count =
                    (commit.unpushed).then(|| meta(unpushed.to_string()).into_any_element());
                rows.push(group_header(name, count).into_any_element());
            }
            rows.push(self.commit_row(index, commit, now, cx));
        }
        if self.snapshot.commits.len() >= self.git_panel.limit {
            rows.push(self.older_row(cx));
        }
        rows
    }

    /// Reads another page of history, below the last commit.
    fn older_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let loading = self.git_panel.loading_more;
        div()
            .id("history-older")
            .mx(zpx(space::S6))
            .mt(zpx(space::S4))
            .mb(zpx(space::S8))
            .px(zpx(space::S10))
            .py(zpx(space::S8))
            .flex()
            .items_center()
            .justify_center()
            .gap(zpx(space::S8))
            .rounded(zpx(size::CONTROL_RADIUS - 1.))
            .text_size(zpx(size::META))
            .text_color(token::text_muted())
            .cursor_pointer()
            .hover(|row| row.bg(token::raised()).text_color(token::text()))
            .child(if loading {
                self.spinners
                    .get(
                        crate::desktop::ui::components::key("history-older", 0),
                        (size::ICON_SMALL, token::text_muted()),
                        cx,
                    )
                    .into_any_element()
            } else {
                glyph(icon::ARROW_DOWN, size::ICON_SMALL, token::text_muted()).into_any_element()
            })
            .child(if loading {
                "Loading…".to_owned()
            } else {
                format!("Show {PAGE} older commits")
            })
            .on_click(cx.listener(|this, _, _, cx| {
                if this.git_panel.loading_more {
                    return;
                }
                this.git_panel.limit += PAGE;
                this.git_panel.loading_more = true;
                this.read_soon(cx);
                cx.notify();
            }))
            .into_any_element()
    }

    fn commit_row(
        &self,
        index: usize,
        commit: &Commit,
        now: SystemTime,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let age = short_age(now.duration_since(commit.time).unwrap_or_default());
        let id = commit.id.clone();
        let drag = self.commit_drag(commit);
        let picked = Picked {
            id: commit.id.clone(),
            summary: commit.summary.clone(),
            merge: commit.merge,
            unpushed: commit.unpushed,
            head: index == 0,
        };
        let open = self.git_panel.menu.as_ref().is_some_and(
            |menu| matches!(&menu.target, MenuTarget::Commit(picked) if picked.id == commit.id),
        );
        div()
            .id(("commit", index))
            .on_drag(drag, |commit, _, _, cx| {
                gpui::AppContext::new(cx, |_| commit.clone())
            })
            .mx(zpx(space::S6))
            .px(zpx(space::S10))
            .py(zpx(7.))
            .flex()
            .gap(zpx(space::S10))
            .rounded(zpx(size::CONTROL_RADIUS - 1.))
            .cursor_pointer()
            .when(open, |row| row.bg(token::raised()))
            .hover(|row| row.bg(token::raised()))
            .child(rail(index == 0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(zpx(3.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(zpx(space::S10))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(zpx(size::META))
                                    .text_color(token::text_secondary())
                                    .child(commit.summary.clone()),
                            )
                            .child(small(age).flex_none().text_color(token::text_faint())),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(zpx(space::S10))
                            .overflow_hidden()
                            .children(commit.refs.iter().map(ref_pill))
                            .child(
                                small(commit.author.clone())
                                    .min_w_0()
                                    .truncate()
                                    .text_color(token::text_faint()),
                            )
                            .child(line_totals(commit.added, commit.removed)),
                    ),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open_diff(Source::Commit(id.clone()), None, window, cx)
            }))
            .on_mouse_down(
                gpui::MouseButton::Right,
                cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.open_git_menu(MenuTarget::Commit(picked.clone()), event.position, cx)
                }),
            )
            .into_any_element()
    }

    fn commit_drag(&self, commit: &Commit) -> DraggedFile {
        DraggedFile {
            commit: Some((
                commit.id[..commit.id.len().min(7)].to_owned(),
                commit.summary.clone(),
            )),
            ..self.diff_drag(
                &self.cwd().unwrap_or_default(),
                Source::Commit(commit.id.clone()),
            )
        }
    }
}

fn matches(commit: &Commit, wanted: &str) -> bool {
    wanted.is_empty()
        || commit.summary.to_lowercase().contains(wanted)
        || commit.author.to_lowercase().contains(wanted)
        || commit.id.starts_with(wanted)
        || commit
            .refs
            .iter()
            .any(|r| r.name.to_lowercase().contains(wanted))
}

fn rail(head: bool) -> Div {
    let accent = Tone::Accent.solid();
    div()
        .w(zpx(14.))
        .pt(zpx(space::S6))
        .flex_none()
        .flex()
        .justify_center()
        .child(
            div()
                .size(zpx(9.))
                .rounded_full()
                .border_2()
                .border_color(accent)
                .bg(if head { accent } else { token::pane() }),
        )
}

fn small(text: impl Into<gpui::SharedString>) -> Div {
    div()
        .font_family(theme::MONO)
        .text_size(zpx(size::LABEL - 0.5))
        .child(text.into())
}

fn ref_pill(reference: &Ref) -> Div {
    tag(
        reference.name.clone(),
        match reference.kind {
            RefKind::Branch => Tone::Accent,
            RefKind::Remote => Tone::Neutral,
            RefKind::Tag => Tone::Warm,
        }
        .solid(),
    )
    .block()
    .flex_shrink_1()
    .min_w_0()
    .max_w(gpui::relative(0.6))
    .overflow_hidden()
    .whitespace_nowrap()
    .text_ellipsis()
}
