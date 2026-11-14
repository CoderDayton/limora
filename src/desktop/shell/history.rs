use super::{
    Shell,
    files::{group_header, line_totals},
    format::{day_groups, short_age},
};
use crate::desktop::{
    components::{Changed, InputState, meta, skeleton, zpx},
    file_drag::DraggedFile,
    git_diff::Source,
    git_log::{Commit, Ref, RefKind},
    theme::{self, color, size},
};
use gpui::{
    AnyElement, AppContext, Context, Div, Entity, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Subscription, Window, div,
};
use std::time::SystemTime;

pub(super) fn history_input(
    window: &mut Window,
    cx: &mut Context<Shell>,
) -> (Entity<InputState>, Subscription) {
    let input = cx.new(|cx| InputState::new("Find commits", window, cx));
    let changes = cx.subscribe_in(&input, window, |_, _, _: &Changed, _, cx| cx.notify());
    (input, changes)
}

impl Shell {
    pub(super) fn commit_list(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        if !self.snapshot.commits_read {
            return vec![
                div()
                    .px(zpx(16.))
                    .pt(zpx(14.))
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
            return vec![div().px(zpx(16.)).child(meta(empty)).into_any_element()];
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
        rows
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
        div()
            .id(("commit", index))
            .on_drag(drag, |commit, _, _, cx| {
                gpui::AppContext::new(cx, |_| commit.clone())
            })
            .mx(zpx(6.))
            .px(zpx(10.))
            .py(zpx(7.))
            .flex()
            .gap(zpx(10.))
            .rounded(zpx(size::CONTROL_RADIUS - 1.))
            .cursor_pointer()
            .hover(|row| row.bg(color(theme::RAISED)))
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
                            .gap(zpx(10.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(zpx(size::META))
                                    .text_color(color(theme::SUBTLE))
                                    .child(commit.summary.clone()),
                            )
                            .child(small(age).flex_none().text_color(color(theme::FAINT))),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(zpx(10.))
                            .overflow_hidden()
                            .children(commit.refs.iter().map(ref_pill))
                            .child(line_totals(commit.added, commit.removed)),
                    ),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open_diff(Source::Commit(id.clone()), None, window, cx)
            }))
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
    let accent = color(theme::ACCENT);
    div()
        .w(zpx(14.))
        .pt(zpx(6.))
        .flex_none()
        .flex()
        .justify_center()
        .child(
            div()
                .size(zpx(9.))
                .rounded_full()
                .border_2()
                .border_color(accent)
                .bg(if head { accent } else { color(theme::PANE) }),
        )
}

fn small(text: impl Into<gpui::SharedString>) -> Div {
    div()
        .font_family(theme::MONO)
        .text_size(zpx(size::LABEL - 0.5))
        .child(text.into())
}

fn ref_pill(reference: &Ref) -> Div {
    let tint = match reference.kind {
        RefKind::Branch => color(theme::ACCENT),
        RefKind::Remote => color(theme::MUTED),
        RefKind::Tag => color(theme::WARM),
    };
    let edge = match reference.kind {
        RefKind::Remote => color(theme::BORDER),
        _ => tint.opacity(0.3),
    };
    small(reference.name.clone())
        .flex_none()
        .px(zpx(5.))
        .rounded(zpx(5.))
        .border_1()
        .border_color(edge)
        .text_size(zpx(size::LABEL - 1.5))
        .text_color(tint)
}
