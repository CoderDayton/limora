//! The checks, commits and files of a pull request, and the box to answer in.
use super::{Compose, PullEvent, PullView, body::column, compose::framed};
use crate::desktop::{
    git::pulls::{
        action, age,
        data::{Check, Detail, Op, Outcome, Verdict},
        outcome_look,
    },
    ui::{
        components::{empty, glyph, icon_button, keyed, line, skeleton, zpx},
        theme::{MONO, icon, size, space, token},
    },
};
use gpui::{
    AnyElement, Context, Div, InteractiveElement, IntoElement, ParentElement, Stateful,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder,
};
use std::time::Duration;

const BOX_HEIGHT: f32 = 130.;

/// "42s", "3m 5s", "1h 2m".
fn took(time: Duration) -> String {
    let seconds = time.as_secs();
    match seconds {
        0..60 => format!("{seconds}s"),
        60..3600 => format!("{}m {}s", seconds / 60, seconds % 60),
        _ => format!("{}h {}m", seconds / 3600, seconds % 3600 / 60),
    }
}

/// The Actions runs with a failed check, each once.
fn failed_runs(checks: &[Check]) -> Vec<u64> {
    let failed = checks.iter().filter(|c| c.outcome == Outcome::Failed);
    let mut runs: Vec<u64> = failed.filter_map(|check| check.run).collect();
    runs.sort_unstable();
    runs.dedup();
    runs
}

fn row(name: &'static str, at: usize) -> Stateful<Div> {
    div()
        .id(keyed(name, at))
        .px(zpx(space::S10))
        .py(zpx(space::S8))
        .flex()
        .items_center()
        .gap(zpx(space::S10))
        .rounded(zpx(size::CONTROL_RADIUS))
        .text_size(zpx(size::META))
        .line_height(zpx(size::META_LINE))
}

fn faint(text: impl Into<gpui::SharedString>) -> Div {
    div()
        .flex_none()
        .text_color(token::text_faint())
        .child(text.into())
}

fn page(id: &'static str, rows: Div) -> AnyElement {
    div()
        .id(id)
        .size_full()
        .overflow_y_scroll()
        .py(zpx(space::S14))
        .child(column(rows))
        .into_any_element()
}

impl PullView {
    pub(super) fn checks(&self, detail: &Detail, cx: &mut Context<Self>) -> AnyElement {
        if detail.checks.is_empty() {
            return empty(icon::CHECKS, "No checks", "Nothing ran for its last commit")
                .into_any_element();
        }
        let runs = failed_runs(&detail.checks);
        let hidden = detail
            .pull
            .checks
            .total()
            .saturating_sub(detail.checks.len());
        let rows = detail.checks.iter().enumerate().map(|(at, check)| {
            let (glyph_path, tint) = outcome_look(check.outcome);
            let url = check.url.clone();
            row("pull-check", at)
                .child(glyph(glyph_path, size::ICON_SMALL, tint))
                .child(
                    div()
                        .flex_none()
                        .max_w_1_2()
                        .truncate()
                        .text_color(token::text())
                        .child(check.name.clone()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(token::text_muted())
                        .child(check.group.clone()),
                )
                .when(check.required, |row| row.child(faint("Required")))
                .children(
                    check
                        .took
                        .filter(|time| time.as_secs() > 0)
                        .map(|time| faint(took(time))),
                )
                .when(!url.is_empty(), |row| {
                    row.cursor_pointer()
                        .hover(|row| row.bg(token::raised()))
                        .child(glyph(icon::GLOBE, size::ICON_SMALL, token::text_faint()))
                        .on_click(move |_, _, cx| cx.open_url(&url))
                })
        });
        let list =
            div()
                .when(detail.repo.can_write && !runs.is_empty(), |list| {
                    list.child(
                        div().pb(zpx(space::S10)).flex().child(
                            action(
                                "pull-rerun",
                                icon::REFRESH,
                                "Run failed checks again",
                                false,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| this.run(Op::Rerun(runs.clone()), cx),
                            )),
                        ),
                    )
                })
                .children(rows)
                .when(hidden > 0, |list| {
                    list.child(
                        row("pull-checks-rest", 0).child(faint(format!("{hidden} more on GitHub"))),
                    )
                });
        page("pull-checks", list)
    }

    pub(super) fn commits(&self, detail: &Detail, cx: &mut Context<Self>) -> AnyElement {
        let hidden = detail.commit_total.saturating_sub(detail.commits.len());
        let rows = detail.commits.iter().enumerate().map(|(at, commit)| {
            let id = commit.id.clone();
            row("pull-commit", at)
                .cursor_pointer()
                .hover(|row| row.bg(token::raised()))
                .child(glyph(icon::COMMIT, size::ICON_SMALL, token::text_muted()))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(token::text())
                        .child(commit.title.clone()),
                )
                .children(commit.outcome.map(|outcome| {
                    let (glyph_path, tint) = outcome_look(outcome);
                    glyph(glyph_path, size::ICON_SMALL, tint)
                }))
                .child(
                    div()
                        .flex_none()
                        .text_color(token::text_muted())
                        .child(commit.author.clone()),
                )
                .child(faint(age(commit.at)))
                .child(faint(commit.id.chars().take(7).collect::<String>()).font_family(MONO))
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.emit(PullEvent::Commit(id.clone()));
                }))
        });
        let list = div().children(rows).when(hidden > 0, |list| {
            list.child(
                row("pull-commits-rest", 0).child(faint(format!("{hidden} older on GitHub"))),
            )
        });
        page("pull-commits", list)
    }

    pub(super) fn files(&self, cx: &mut Context<Self>) -> AnyElement {
        if let Some(error) = &self.files_error {
            return empty(icon::DIFF, "The files were not loaded", error.clone())
                .child(
                    action("pull-files-retry", icon::REFRESH, "Try again", false)
                        .mt(zpx(space::S10))
                        .on_click(cx.listener(|this, _, _, cx| this.fetch_files(cx))),
                )
                .into_any_element();
        }
        // The files from before a push stay until the new ones are here.
        match &self.files {
            Some(files) => files.clone().into_any_element(),
            None => column(div().pt(zpx(space::S24)).child(skeleton(
                "pull-files-loading",
                &[0.4, 0.8, 0.7, 0.9],
                18.,
            )))
            .into_any_element(),
        }
    }

    /// The box at the bottom: one line until it is written in.
    pub(super) fn composer(&self, detail: &Detail, cx: &mut Context<Self>) -> Div {
        let bar = div()
            .flex_none()
            .py(zpx(space::S10))
            .border_t(line())
            .border_color(token::border());
        // GitHub takes no review of one's own, and none once it is done.
        let reviews = !detail.pull.mine && detail.pull.status.live();
        let (Some(compose), Some(input)) = (&self.compose, &self.input) else {
            let open = |this: &mut Self, window: &mut gpui::Window, cx: &mut Context<Self>| {
                this.open_box(Compose::Comment, window, cx);
            };
            return bar.child(column(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(zpx(space::S8))
                    .child(
                        action("pull-write", icon::COMMENT, "Write a comment", false).on_click(
                            cx.listener(move |this, _, window, cx| open(this, window, cx)),
                        ),
                    )
                    .when(reviews, |row| {
                        row.child(
                            action("pull-review", icon::CHECK, "Review", detail.pull.asked)
                                .on_click(
                                    cx.listener(move |this, _, window, cx| open(this, window, cx)),
                                ),
                        )
                    }),
            ));
        };
        let what = match compose {
            Compose::Comment => "Comment".to_owned(),
            Compose::Reply { to, .. } => format!("Reply to {to}"),
        };
        let reply = matches!(compose, Compose::Reply { .. });
        let send = |id, glyph_path, text: &'static str, accent, verdict, cx: &mut Context<Self>| {
            action(id, glyph_path, text, accent)
                .when(self.busy.is_some(), |button| button.opacity(0.45))
                .on_click(cx.listener(move |this, _, _, cx| this.send(verdict, cx)))
        };
        let changes = Some(Verdict::Changes);
        let approved = Some(Verdict::Approved);
        let text = if reply { "Reply" } else { "Comment" };
        bar.child(column(
            div()
                .flex()
                .flex_col()
                .gap(zpx(space::S8))
                .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                    let stroke = &event.keystroke;
                    if stroke.key == "enter"
                        && crate::desktop::platform::keys::held(stroke.modifiers)
                    {
                        this.send(None, cx);
                        cx.stop_propagation();
                    }
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .text_size(zpx(size::META))
                        .text_color(token::text_muted())
                        .child(what)
                        .child(div().flex_1())
                        .child(
                            icon_button("pull-box-close", icon::CLOSE)
                                .compact()
                                .tooltip("Close")
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.close_box(window, cx)),
                                ),
                        ),
                )
                .child(framed(input, BOX_HEIGHT))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .justify_end()
                        .gap(zpx(space::S8))
                        .when(reviews && !reply, |row| {
                            row.child(send(
                                "pull-send-changes",
                                icon::DIFF,
                                "Request changes",
                                false,
                                changes,
                                cx,
                            ))
                            .child(send(
                                "pull-send-approve",
                                icon::CHECK,
                                "Approve",
                                false,
                                approved,
                                cx,
                            ))
                        })
                        .child(send("pull-send", icon::COMMENT, text, true, None, cx)),
                ),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::{failed_runs, took};
    use crate::desktop::git::pulls::data::{Check, Outcome};
    use std::time::Duration;

    #[test]
    fn times_read_short() {
        let said = |seconds| took(Duration::from_secs(seconds));
        assert_eq!([said(42), said(185), said(3725)], ["42s", "3m 5s", "1h 2m"]);
    }

    #[test]
    fn a_run_with_two_failures_starts_again_once() {
        let check = |outcome, run| Check {
            name: String::new(),
            group: String::new(),
            outcome,
            required: false,
            url: String::new(),
            took: None,
            run,
        };
        let checks = [
            check(Outcome::Failed, Some(7)),
            check(Outcome::Failed, Some(7)),
            check(Outcome::Failed, None),
            check(Outcome::Passed, Some(3)),
        ];
        assert_eq!(failed_runs(&checks), [7]);
    }
}
