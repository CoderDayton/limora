//! The Pull requests tab: this branch's own on a card, then the list.
use super::{
    Access, PullAsk, PullMenu, Target, can_merge, checks_text,
    data::{Checks, Decision, Filter, Listing, Op, Outcome, Pull, Status},
    github::Origin,
};
use crate::desktop::{
    files::{drag::DraggedFile, line_totals, scrollbar::Scroller},
    shell::{Shell, format::short_age},
    ui::{
        components::{
            Input, SearchBox, Tooltip, empty, glyph, group_header, icon_button, key, keyed, line,
            menu, menu_item, menu_separator, modal_button, modal_notice, outlined, pill, segmented,
            skeleton, zpx,
        },
        theme::{
            icon, radius, size, space,
            token::{self, Tone},
        },
    },
};
use gpui::{
    AnyElement, ClipboardItem, Context, Div, FontWeight, Hsla, InteractiveElement, IntoElement,
    ParentElement, SharedString, Stateful, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder,
};
use std::time::SystemTime;

const MENU_WIDTH: f32 = 268.;
/// How wide the panel is before a row has room for its line counts.
const ROOMY: f32 = 380.;
const NEW_TOKEN: &str = "https://github.com/settings/tokens/new?scopes=repo&description=limora";

/// One row of the list; only those on screen are built.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Row {
    Header(&'static str, usize),
    Pull(u64),
    More,
    /// The rest is on GitHub.
    Web,
    /// A typed number that is not in the list.
    Jump(u64),
    Nothing(&'static str),
}

pub(crate) fn status_look(status: Status) -> (&'static str, &'static str, Hsla) {
    match status {
        Status::Open => (icon::PULL, "Open", Tone::Ok.solid()),
        Status::Draft => (icon::PULL_DRAFT, "Draft", token::text_muted()),
        Status::Merged => (icon::MERGE, "Merged", Tone::Accent.solid()),
        Status::Closed => (icon::PULL_CLOSED, "Closed", Tone::Danger.solid()),
    }
}

pub(crate) fn outcome_look(outcome: Outcome) -> (&'static str, Hsla) {
    match outcome {
        Outcome::Passed => (icon::PASSED, Tone::Ok.solid()),
        Outcome::Failed => (icon::FAILED, Tone::Danger.solid()),
        Outcome::Running => (icon::RUNNING, Tone::Warm.solid()),
        Outcome::Skipped => (icon::SKIPPED, token::text_faint()),
    }
}

/// What the checks come to: one failure outweighs the rest.
pub(crate) fn overall(checks: Checks) -> Option<Outcome> {
    [
        (checks.failed, Outcome::Failed),
        (checks.running, Outcome::Running),
        (checks.passed, Outcome::Passed),
        (checks.skipped, Outcome::Skipped),
    ]
    .into_iter()
    .find(|(count, _)| *count > 0)
    .map(|(_, outcome)| outcome)
}

fn decision_look(decision: Decision) -> (&'static str, &'static str, Hsla) {
    match decision {
        Decision::Approved => (icon::CHECK, "Approved", Tone::Ok.solid()),
        Decision::Changes => (icon::DIFF, "Changes requested", Tone::Danger.solid()),
        Decision::Needed => (icon::PERSON, "Needs a review", token::text_muted()),
    }
}

/// A bar split by how the checks went.
pub(crate) fn checks_bar(checks: Checks) -> Div {
    let parts = [
        (checks.passed, Outcome::Passed),
        (checks.failed, Outcome::Failed),
        (checks.running, Outcome::Running),
        (checks.skipped, Outcome::Skipped),
    ];
    div()
        .w_full()
        .h(zpx(4.))
        .flex()
        .gap(zpx(space::S2))
        .children(
            parts
                .into_iter()
                .filter(|(count, _)| *count > 0)
                .map(|(count, outcome)| {
                    let share = count as f32 / checks.total() as f32;
                    div()
                        .flex_grow_1()
                        .flex_basis(gpui::relative(share))
                        .min_w(zpx(4.))
                        .h_full()
                        .rounded_full()
                        .bg(outcome_look(outcome).1)
                }),
        )
}

/// What a row's hint says under the title.
fn pull_hint(pull: &Pull, decision: Option<Decision>) -> String {
    let mut hint = vec![format!("{} into {}", pull.head, pull.base)];
    hint.extend(Some(checks_text(pull.checks)).filter(|text| !text.is_empty()));
    hint.extend(decision.map(|decision| decision_look(decision).1.to_owned()));
    hint.extend(pull.conflicts.then(|| "Has conflicts".to_owned()));
    let labels: Vec<&str> = pull
        .labels
        .iter()
        .map(|label| label.name.as_str())
        .collect();
    hint.extend((!labels.is_empty()).then(|| labels.join(", ")));
    hint.join(" · ")
}

pub(crate) fn age(at: SystemTime) -> String {
    short_age(SystemTime::now().duration_since(at).unwrap_or_default())
}

/// `rows` for what `listing` holds that matches `query`, in lowercase.
fn rows(listing: &Listing, filter: Filter, query: &str) -> Vec<Row> {
    let found: Vec<&Pull> = listing.pulls.iter().filter(|p| p.matches(query)).collect();
    let mut rows = Vec::new();
    if filter == Filter::Open {
        let group = |pull: &Pull| match (pull.mine, pull.asked) {
            (true, _) => "Yours",
            (_, true) => "Needs your review",
            _ => "Others",
        };
        for name in ["Needs your review", "Yours", "Others"] {
            let of: Vec<Row> = found
                .iter()
                .filter(|pull| group(pull) == name)
                .map(|pull| Row::Pull(pull.number))
                .collect();
            if !of.is_empty() {
                rows.push(Row::Header(name, of.len()));
                rows.extend(of);
            }
        }
    } else {
        rows.extend(found.iter().map(|pull| Row::Pull(pull.number)));
    }
    let number = query.trim_start_matches('#').parse::<u64>().ok();
    if let Some(number) = number.filter(|n| *n > 0 && found.iter().all(|p| p.number != *n)) {
        rows.push(Row::Jump(number));
    }
    if rows.is_empty() {
        rows.push(Row::Nothing(match (query.is_empty(), filter) {
            (false, _) => "No matching pull requests",
            (_, Filter::Open) => "No open pull requests",
            (_, Filter::Merged) => "Nothing merged yet",
            (_, Filter::Closed) => "Nothing closed without merging",
        }));
    }
    if listing.pulls.len() < listing.total {
        rows.push(if listing.pulls.len() < super::MOST {
            Row::More
        } else {
            Row::Web
        });
    }
    rows
}

fn fact(glyph_path: &'static str, tint: Hsla, text: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .items_center()
        .gap(zpx(space::S6))
        .text_size(zpx(size::META))
        .line_height(zpx(size::META_LINE))
        .text_color(token::text_secondary())
        .child(glyph(glyph_path, size::ICON_SMALL, tint))
        .child(div().min_w_0().truncate().child(text.into()))
}

/// A small button for the card and the view's bar; accented when it is the
/// thing to do next.
pub(crate) fn action(
    id: &'static str,
    glyph_path: &'static str,
    text: impl Into<SharedString>,
    accent: bool,
) -> Stateful<Div> {
    let ink = if accent {
        Tone::Accent.solid()
    } else {
        token::text_secondary()
    };
    div()
        .id(id)
        .flex_none()
        .h(zpx(size::ROW - 2.))
        .px(zpx(space::S10))
        .flex()
        .items_center()
        .gap(zpx(space::S6))
        .rounded(zpx(radius::SM))
        .border(line())
        .text_size(zpx(size::META))
        .text_color(ink)
        .cursor_pointer()
        .map(|button| match accent {
            true => button
                .bg(Tone::Accent.tint())
                .border_color(Tone::Accent.edge())
                .hover(|button| button.bg(Tone::Accent.tint_strong())),
            false => button
                .bg(token::raised())
                .border_color(token::border())
                .hover(|button| button.bg(token::hover_raised())),
        })
        .child(glyph(glyph_path, size::ICON_SMALL, ink))
        .child(text.into())
}

fn wide_row(id: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .mx(zpx(space::S8))
        .mt(zpx(space::S4))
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
        .hover(|row| row.bg(token::raised()))
}

fn loading_rows(id: &'static str) -> Div {
    div()
        .px(zpx(space::S16))
        .pt(zpx(space::S14))
        .child(skeleton(id, &[0.8, 0.45, 0.9, 0.5, 0.7, 0.4], size::META))
}

impl Shell {
    pub(crate) fn pull_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let state = &self.pulls;
        let Some((_, place)) = &state.here else {
            return loading_rows("pulls-place").into_any_element();
        };
        if place.is_none() {
            return empty(
                icon::PULL,
                "Not on GitHub",
                "This folder has no remote on github.com",
            )
            .into_any_element();
        }
        if state.access == Access::Out {
            return self.sign_in_card(cx).into_any_element();
        }
        let failed = state.error.as_ref().map(ToString::to_string);
        let Some(loaded) = state.shown() else {
            let body = match failed {
                Some(error) => empty(icon::PULL, "GitHub was not reached", error)
                    .px(zpx(space::S16))
                    .text_center()
                    .child(
                        action("pulls-retry", icon::REFRESH, "Try again", false)
                            .mt(zpx(space::S10))
                            .on_click(cx.listener(|this, _, _, cx| this.refresh_pulls(true, cx))),
                    ),
                None => loading_rows("pulls-loading"),
            };
            return div()
                .size_full()
                .flex()
                .flex_col()
                .child(self.filter_row(cx))
                .child(div().flex_1().min_h_0().child(body))
                .into_any_element();
        };
        let query = state.find.read(cx).text().trim().to_lowercase();
        self.sync_pulls(rows(&loaded.listing, state.filter, &query));
        div()
            .size_full()
            .flex()
            .flex_col()
            .when(query.is_empty(), |panel| {
                panel.children(self.branch_card(cx))
            })
            .child(self.filter_row(cx))
            // What is shown is from before the failure.
            .children(failed.map(|error| {
                div()
                    .mx(zpx(space::S10))
                    .mt(zpx(space::S8))
                    .child(modal_notice(icon::PULL, error).text_size(zpx(size::META)))
            }))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        gpui::list(
                            state.list.clone(),
                            cx.processor(|this, at, _, cx| this.pull_row(at, cx)),
                        )
                        .size_full(),
                    )
                    .children(self.scrollbar(Scroller::Pulls, cx)),
            )
            .into_any_element()
    }

    fn sync_pulls(&self, rows: Vec<Row>) {
        let mut old = self.pulls.rows.borrow_mut();
        if *old == rows {
            return;
        }
        let same = old.iter().zip(&rows).take_while(|(a, b)| a == b).count();
        self.pulls.list.splice(same..old.len(), rows.len() - same);
        if rows.len() > same {
            self.pulls.list.remeasure_items(same..rows.len());
        }
        *old = rows;
    }

    pub(crate) fn pull_list(&self) -> &gpui::ListState {
        &self.pulls.list
    }

    pub(crate) fn pulls_box(&self, cx: &mut Context<Self>) -> SearchBox {
        let shell = cx.entity().downgrade();
        SearchBox::new(&self.pulls.find).on_key_down(move |event, window, cx| {
            let key = event.keystroke.key.as_str();
            if key != "escape" && key != "enter" {
                return;
            }
            let _ = shell.update(cx, |this, cx| {
                let find = this.pulls.find.clone();
                if key == "enter" {
                    let first = this.pulls.rows.borrow().iter().find_map(|row| match row {
                        Row::Pull(number) | Row::Jump(number) => Some(*number),
                        _ => None,
                    });
                    if let Some(number) = first {
                        this.open_pull(number, window, cx);
                    }
                } else if find.read(cx).is_empty() {
                    this.focus_pane(window, cx);
                } else {
                    find.update(cx, |input, cx| input.clear(cx));
                }
                cx.stop_propagation();
                cx.notify();
            });
        })
    }

    fn filter_row(&self, cx: &mut Context<Self>) -> Div {
        let chosen = self.pulls.filter;
        let loading = self.pulls.loading.is_some();
        div()
            .flex_none()
            .px(zpx(space::S10))
            .pt(zpx(space::S4))
            .pb(zpx(space::S4))
            .flex()
            .items_center()
            .gap(zpx(space::S8))
            .child(
                segmented().children(
                    [
                        ("pulls-open", "Open", Filter::Open),
                        ("pulls-merged", "Merged", Filter::Merged),
                        ("pulls-closed", "Closed", Filter::Closed),
                    ]
                    .map(|(id, text, filter)| {
                        pill(id, text, chosen == filter).on_click(cx.listener(
                            move |this, _, _, cx| {
                                this.filter_pulls(filter, cx);
                            },
                        ))
                    }),
                ),
            )
            .child(div().flex_1())
            .child(if loading {
                div()
                    .size(zpx(size::ROW))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(self.spinners.get(
                        key("pulls-loading", 0),
                        (size::ICON_SMALL, token::text_muted()),
                        cx,
                    ))
                    .into_any_element()
            } else {
                icon_button("pulls-reload", icon::REFRESH)
                    .tooltip("Reload")
                    .on_click(cx.listener(|this, _, _, cx| this.refresh_pulls(true, cx)))
                    .into_any_element()
            })
    }

    /// The checked-out branch's pull request, or a button to open one.
    fn branch_card(&self, cx: &mut Context<Self>) -> Option<Div> {
        let card = || {
            outlined(radius::LG, token::raised_faint())
                .flex_none()
                .mx(zpx(space::S10))
                .mt(zpx(space::S4))
                .mb(zpx(space::S6))
                .p(zpx(space::S12))
                .flex()
                .flex_col()
                .gap(zpx(space::S8))
        };
        let Some(pull) = self.pulls.current() else {
            return self.create_card(card(), cx);
        };
        let place = self.pulls.place()?;
        let target = Target {
            slug: place.slug.clone(),
            pull: pull.clone(),
        };
        let number = pull.number;
        let (glyph_path, status, tint) = status_look(pull.status);
        let checks = checks_text(pull.checks);
        let mergeable = self.pulls.repo().is_some_and(|repo| can_merge(repo, pull));
        let settled = pull.checks.failed == 0 && pull.checks.running == 0;
        let (merge, ready, more) = (target.clone(), target.clone(), target);
        Some(
            card()
                .child(
                    div()
                        .id("branch-pull")
                        .flex()
                        .gap(zpx(space::S8))
                        .cursor_pointer()
                        .child(glyph(glyph_path, size::ICON, tint))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    div()
                                        .text_size(zpx(size::SMALL))
                                        .line_height(zpx(size::META_LINE + 1.))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(token::text())
                                        .line_clamp(2)
                                        .child(pull.title.clone()),
                                )
                                .child(
                                    div()
                                        .mt(zpx(space::S2))
                                        .flex()
                                        .items_center()
                                        .gap(zpx(space::S8))
                                        .text_size(zpx(size::LABEL))
                                        .line_height(zpx(size::META_LINE))
                                        .text_color(token::text_muted())
                                        .child(div().text_color(tint).child(status))
                                        .child(format!("#{number}"))
                                        .child(
                                            div()
                                                .min_w_0()
                                                .truncate()
                                                .child(format!("into {}", pull.base)),
                                        )
                                        .child(div().flex_1())
                                        .child(line_totals(pull.added, pull.removed)),
                                ),
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_pull(number, window, cx)
                        })),
                )
                .when(!checks.is_empty(), |card| {
                    card.child(checks_bar(pull.checks))
                })
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(zpx(space::S2))
                        .children(overall(pull.checks).map(|outcome| {
                            let (glyph_path, tint) = outcome_look(outcome);
                            fact(glyph_path, tint, checks)
                        }))
                        .children(
                            pull.decision
                                .filter(|_| pull.status.live())
                                .map(|decision| {
                                    let (glyph_path, text, tint) = decision_look(decision);
                                    fact(glyph_path, tint, text)
                                }),
                        )
                        .when(pull.conflicts, |facts| {
                            facts.child(fact(
                                icon::MERGE,
                                Tone::Danger.solid(),
                                format!("Conflicts with {}", pull.base),
                            ))
                        }),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(zpx(space::S6))
                        .when(mergeable, |row| {
                            row.child(
                                action("branch-merge", icon::MERGE, "Merge…", settled).on_click(
                                    cx.listener(move |this, _, window, cx| {
                                        this.ask_merge(merge.clone(), window, cx)
                                    }),
                                ),
                            )
                        })
                        .when(pull.status == Status::Draft && pull.mine, |row| {
                            row.child(
                                action("branch-ready", icon::PULL, "Mark ready", true).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        this.run_pull(ready.clone(), Op::Draft(false), cx)
                                    }),
                                ),
                            )
                        })
                        .child(action("branch-open", icon::SHOW, "Open", false).on_click(
                            cx.listener(move |this, _, window, cx| {
                                this.open_pull(number, window, cx)
                            }),
                        ))
                        .child(div().flex_1())
                        .child(
                            icon_button("branch-more", icon::MORE)
                                .tooltip("More")
                                .on_click(cx.listener(
                                    move |this, event: &gpui::ClickEvent, _, cx| {
                                        this.open_pull_menu(more.clone(), event.position(), cx)
                                    },
                                )),
                        ),
                ),
        )
    }

    fn create_card(&self, card: Div, cx: &mut Context<Self>) -> Option<Div> {
        if !self.pulls.can_create() {
            return None;
        }
        let place = self.pulls.place()?;
        let branch = place.branch.clone()?;
        let base = self.pulls.repo()?.default_branch.clone();
        let ahead = self.pulls.ahead.len();
        let text = match ahead {
            0 => format!("No commits that are not in {base}"),
            1 => format!("1 commit ahead of {base}"),
            50 => format!("50 or more commits ahead of {base}"),
            many => format!("{many} commits ahead of {base}"),
        };
        let button = if place.pushed {
            "Create pull request"
        } else {
            "Push and create"
        };
        Some(
            card.child(
                div()
                    .flex()
                    .items_center()
                    .gap(zpx(space::S8))
                    .child(glyph(icon::BRANCH, size::ICON, token::text_muted()))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .text_size(zpx(size::SMALL))
                                    .text_color(token::text())
                                    .child(branch),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(zpx(size::LABEL))
                                    .text_color(token::text_muted())
                                    .child(text),
                            ),
                    ),
            )
            .when(ahead > 0, |card| {
                card.child(
                    div().flex().child(
                        action("pull-create", icon::PULL_NEW, button, true).on_click(
                            cx.listener(|this, _, window, cx| this.ask_create(window, cx)),
                        ),
                    ),
                )
            }),
        )
    }

    fn pull_row(&self, at: usize, cx: &mut Context<Self>) -> AnyElement {
        let row = self.pulls.rows.borrow().get(at).cloned();
        let last = at + 1 == self.pulls.rows.borrow().len();
        let row = match row {
            Some(Row::Header(name, count)) => {
                group_header(name, Some(count), None).into_any_element()
            }
            Some(Row::Pull(number)) => {
                let listing = self.pulls.shown().map(|loaded| &loaded.listing);
                match listing.and_then(|list| list.pulls.iter().find(|p| p.number == number)) {
                    Some(pull) => self.one_pull(pull, cx).into_any_element(),
                    None => div().into_any_element(),
                }
            }
            Some(Row::More) => wide_row("pulls-more")
                .child(glyph(
                    icon::ARROW_DOWN,
                    size::ICON_SMALL,
                    token::text_muted(),
                ))
                .child(match self.pulls.loading {
                    Some(_) => "Loading…",
                    None => "Load more",
                })
                .on_click(cx.listener(|this, _, _, cx| this.more_pulls(cx)))
                .into_any_element(),
            Some(Row::Web) => {
                let url = self.pulls.repo().map(|repo| format!("{}/pulls", repo.url));
                wide_row("pulls-web")
                    .child(glyph(icon::GLOBE, size::ICON_SMALL, token::text_muted()))
                    .child("See the rest on GitHub")
                    .on_click(move |_, _, cx| {
                        if let Some(url) = &url {
                            cx.open_url(url);
                        }
                    })
                    .into_any_element()
            }
            Some(Row::Jump(number)) => wide_row("pulls-jump")
                .child(glyph(icon::PULL, size::ICON_SMALL, token::text_muted()))
                .child(format!("Open #{number}"))
                .on_click(
                    cx.listener(move |this, _, window, cx| this.open_pull(number, window, cx)),
                )
                .into_any_element(),
            Some(Row::Nothing(text)) => div()
                .px(zpx(space::S16))
                .py(zpx(space::S14))
                .text_size(zpx(size::META))
                .text_color(token::text_muted())
                .child(text)
                .into_any_element(),
            None => div().into_any_element(),
        };
        div()
            .w_full()
            .when(last, |row| row.pb(zpx(space::S10)))
            .child(row)
            .into_any_element()
    }

    fn one_pull(&self, pull: &Pull, cx: &mut Context<Self>) -> Stateful<Div> {
        let number = pull.number;
        let (glyph_path, _, tint) = status_look(pull.status);
        let menu = self.pulls.menu.as_ref();
        let open = menu.is_some_and(|menu| menu.target.pull.number == number);
        let quiet = menu.is_some();
        let cwd = self.cwd().unwrap_or_default();
        let drag = DraggedFile {
            diff: Some(crate::desktop::views::pull::key(&cwd, number)),
            path: cwd,
            directory: false,
            commit: Some((pull.url.clone(), pull.title.clone())),
        };
        let target = self.pulls.place().map(|place| Target {
            slug: place.slug.clone(),
            pull: pull.clone(),
        });
        let mark = |glyph_path, tint| glyph(glyph_path, size::ICON_SMALL - 1., tint);
        let decision = pull
            .decision
            .filter(|decision| *decision != Decision::Needed && pull.status.live());
        div()
            .id(keyed("pull-row", number))
            .mx(zpx(space::S8))
            .px(zpx(space::S8))
            .py(zpx(space::S6))
            .flex()
            .gap(zpx(space::S8))
            .rounded(zpx(size::CONTROL_RADIUS - 1.))
            .cursor_pointer()
            .when(open, |row| row.bg(token::raised()))
            .hover(|row| row.bg(token::raised()))
            .child(
                div()
                    .h(zpx(size::META_LINE))
                    .flex()
                    .items_center()
                    .child(glyph(glyph_path, size::ICON_SMALL, tint)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .line_height(zpx(size::META_LINE))
                    .child(
                        div()
                            .truncate()
                            .text_size(zpx(size::META))
                            .text_color(token::text())
                            .child(pull.title.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(zpx(space::S8))
                            .text_size(zpx(size::LABEL))
                            .text_color(token::text_muted())
                            .child(div().flex_none().child(format!("#{number}")))
                            .child(div().min_w_0().truncate().child(pull.author.clone()))
                            .child(
                                div()
                                    .flex_none()
                                    .text_color(token::text_faint())
                                    .child(age(pull.updated)),
                            )
                            .child(div().flex_1())
                            .when(self.files_width >= ROOMY, |row| {
                                row.child(line_totals(pull.added, pull.removed))
                            })
                            .when(pull.comments > 0, |row| {
                                row.child(
                                    div()
                                        .flex_none()
                                        .flex()
                                        .items_center()
                                        .gap(zpx(space::S4))
                                        .child(mark(icon::COMMENT, token::text_faint()))
                                        .child(pull.comments.to_string()),
                                )
                            })
                            .when(pull.conflicts, |row| {
                                row.child(mark(icon::MERGE, Tone::Danger.solid()))
                            })
                            .children(decision.map(|decision| {
                                let (glyph_path, _, tint) = decision_look(decision);
                                mark(glyph_path, tint)
                            }))
                            .children(overall(pull.checks).map(|outcome| {
                                let (glyph_path, tint) = outcome_look(outcome);
                                mark(glyph_path, tint)
                            })),
                    ),
            )
            .on_drag(drag, |pull, _, _, cx| {
                gpui::AppContext::new(cx, |_| pull.clone())
            })
            .when(!quiet, |row| {
                row.tooltip(Tooltip::build(
                    pull.title.clone().into(),
                    Some(pull_hint(pull, decision).into()),
                ))
            })
            .on_click(cx.listener(move |this, _, window, cx| this.open_pull(number, window, cx)))
            .on_mouse_down(
                gpui::MouseButton::Right,
                cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    if let Some(target) = target.clone() {
                        this.open_pull_menu(target, event.position, cx);
                    }
                }),
            )
    }

    pub(crate) fn open_pull_menu(
        &mut self,
        target: Target,
        at: gpui::Point<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.close_menus();
        self.pulls.menu = Some(PullMenu { at, target });
        cx.notify();
    }

    pub(crate) fn pull_menu_popup(
        &self,
        open: &PullMenu,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        type Run = Box<dyn Fn(&mut Shell, &mut Window, &mut Context<Shell>)>;
        let target = &open.target;
        let pull = &target.pull;
        let number = pull.number;
        let repo = self.pulls.repo();
        let writes = repo.is_some_and(|repo| repo.can_write);
        let item = |id, glyph_path, text: &str, danger, run: Run| {
            menu_item(id, glyph_path, text.to_owned(), danger).on_click(cx.listener(
                move |this, _, window, cx| {
                    this.pulls.menu = None;
                    run(this, window, cx);
                    cx.notify();
                },
            ))
        };
        let copy = |text: String| -> Run {
            Box::new(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
            })
        };
        let does = |op: Op| -> Run {
            let target = target.clone();
            Box::new(move |this, _, cx| this.run_pull(target.clone(), op.clone(), cx))
        };
        let url = pull.url.clone();
        let mut popup = menu("pull-menu", MENU_WIDTH)
            .child(item(
                "pull-menu-open",
                icon::SHOW,
                "Open",
                false,
                Box::new(move |this, window, cx| this.open_pull(number, window, cx)),
            ))
            .child(item(
                "pull-menu-web",
                icon::GLOBE,
                "Open on GitHub",
                false,
                Box::new(move |_, _, cx| cx.open_url(&url)),
            ));
        let away = self.pulls.current().map(|pull| pull.number) != Some(number);
        if pull.status.live() && away {
            let pull = pull.clone();
            popup = popup.child(item(
                "pull-menu-checkout",
                icon::BRANCH,
                "Check out its branch",
                false,
                Box::new(move |this, _, cx| {
                    if let Some(cwd) = this.cwd() {
                        this.checkout_pull(&cwd, &pull, cx);
                    }
                }),
            ));
        }
        popup = popup
            .child(menu_separator())
            .child(item(
                "pull-menu-link",
                icon::COPY,
                "Copy link",
                false,
                copy(pull.url.clone()),
            ))
            .child(item(
                "pull-menu-branch",
                icon::COPY,
                "Copy branch name",
                false,
                copy(pull.head.clone()),
            ));
        if (writes || pull.mine) && pull.status != Status::Merged {
            popup = popup.child(menu_separator());
            if repo.is_some_and(|repo| can_merge(repo, pull)) {
                let target = target.clone();
                popup = popup.child(item(
                    "pull-menu-merge",
                    icon::MERGE,
                    "Merge…",
                    false,
                    Box::new(move |this, window, cx| this.ask_merge(target.clone(), window, cx)),
                ));
            }
            popup = match pull.status {
                Status::Open => popup.child(item(
                    "pull-menu-draft",
                    icon::PULL_DRAFT,
                    "Convert to draft",
                    false,
                    does(Op::Draft(true)),
                )),
                Status::Draft => popup.child(item(
                    "pull-menu-ready",
                    icon::PULL,
                    "Mark as ready",
                    false,
                    does(Op::Draft(false)),
                )),
                _ => popup,
            };
            popup = if pull.status == Status::Closed {
                popup.child(item(
                    "pull-menu-reopen",
                    icon::PULL,
                    "Reopen",
                    false,
                    does(Op::Open(true)),
                ))
            } else {
                let target = target.clone();
                popup.child(item(
                    "pull-menu-close",
                    icon::PULL_CLOSED,
                    "Close…",
                    true,
                    Box::new(move |this, window, cx| {
                        this.ask_pull(PullAsk::Close(Box::new(target.clone())), window, cx)
                    }),
                ))
            };
        }
        popup
    }

    /// The tab's own lines in the panel's ⋯ menu.
    pub(crate) fn pulls_more_items(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut items = vec![
            menu_item("pulls-menu-reload", icon::REFRESH, "Reload", false)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.files_menu = false;
                    this.refresh_pulls(true, cx);
                }))
                .into_any_element(),
        ];
        if let Some(repo) = self.pulls.repo() {
            let url = format!("{}/pulls", repo.url);
            items.push(
                menu_item("pulls-menu-web", icon::GLOBE, "Open on GitHub", false)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.files_menu = false;
                        cx.open_url(&url);
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }
        if self.pulls.client.origin() == Some(Origin::Keyring) {
            items.push(
                menu_item("pulls-menu-out", icon::PERSON, "Sign out of GitHub", false)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.files_menu = false;
                        this.sign_out(cx);
                    }))
                    .into_any_element(),
            );
        }
        items
    }

    fn sign_in_card(&self, cx: &mut Context<Self>) -> Div {
        let state = &self.pulls;
        let ready = !state.token.read(cx).is_empty() && !state.checking;
        div()
            .size_full()
            .px(zpx(space::S16))
            .pt(zpx(space::S24))
            .flex()
            .flex_col()
            .gap(zpx(space::S12))
            .child(glyph(icon::PULL, 28., token::text_muted()))
            .child(
                div()
                    .text_color(token::text())
                    .font_weight(FontWeight::MEDIUM)
                    .child("Sign in to GitHub"),
            )
            .child(
                div()
                    .text_size(zpx(size::META))
                    .line_height(zpx(size::META_LINE))
                    .text_color(token::text_muted())
                    .child(
                        "Create a token, then paste it here. It is kept in your system \
                         keyring. If you use GitHub's gh command, its login works too.",
                    ),
            )
            .child(
                div().flex().child(
                    action("token-new", icon::GLOBE, "Create a token", true)
                        .on_click(|_, _, cx| cx.open_url(NEW_TOKEN)),
                ),
            )
            .child(
                Input::new(&state.token)
                    .mono()
                    .invalid(state.token_error.is_some())
                    .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                        if event.keystroke.key == "enter" {
                            this.submit_token(window, cx);
                            cx.stop_propagation();
                        }
                    })),
            )
            .children(
                state
                    .token_error
                    .clone()
                    .map(|error| modal_notice(icon::PULL, error).text_size(zpx(size::META))),
            )
            .child(
                div()
                    .flex()
                    .gap(zpx(space::S8))
                    .child(
                        modal_button(
                            "token-use",
                            if state.checking {
                                "Checking…"
                            } else {
                                "Sign in"
                            },
                            Some(Tone::Accent),
                        )
                        .when(!ready, |button| button.opacity(0.45))
                        .on_click(cx.listener(|this, _, window, cx| this.submit_token(window, cx))),
                    )
                    .child(
                        modal_button("token-look", "Look again", None)
                            .on_click(cx.listener(|this, _, _, cx| this.find_login(cx))),
                    ),
            )
    }

    /// What is being done to a pull request, under the list.
    pub(crate) fn pulls_note(&self, cx: &mut Context<Self>) -> Option<Div> {
        let (number, text) = self.pulls.busy?;
        Some(
            div()
                .mx(zpx(space::S12))
                .mb(zpx(space::S8))
                .px(zpx(space::S10))
                .py(zpx(space::S8))
                .flex()
                .items_center()
                .gap(zpx(space::S8))
                .rounded(zpx(radius::MD))
                .bg(token::raised())
                .text_size(zpx(size::META))
                .text_color(token::text_secondary())
                .child(self.spinners.get(
                    key("pull-busy", 0),
                    (size::ICON_SMALL, token::text_muted()),
                    cx,
                ))
                .child(format!("#{number}: {text}")),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{super::tests::pull, *};
    use crate::desktop::git::pulls::data::Repo;

    fn listing(pulls: Vec<Pull>, total: usize) -> Listing {
        Listing {
            viewer: "ada".into(),
            repo: Repo {
                id: String::new(),
                url: String::new(),
                can_write: true,
                methods: Vec::new(),
                auto_merge: false,
                deletes_branch: false,
                queue: false,
                default_branch: "main".into(),
                template: String::new(),
            },
            open: total,
            total,
            pulls,
            heads: Vec::new(),
        }
    }

    #[test]
    fn open_ones_are_grouped_by_what_they_need_from_you() {
        let mut asked = pull(1, Status::Open, "a", "bob");
        asked.asked = true;
        let mut mine = pull(2, Status::Draft, "b", "ada");
        mine.mine = true;
        let other = pull(3, Status::Open, "c", "eve");
        let list = listing(vec![other, mine, asked], 3);
        assert_eq!(
            rows(&list, Filter::Open, ""),
            [
                Row::Header("Needs your review", 1),
                Row::Pull(1),
                Row::Header("Yours", 1),
                Row::Pull(2),
                Row::Header("Others", 1),
                Row::Pull(3),
            ]
        );
        assert_eq!(
            rows(&list, Filter::Merged, "eve"),
            [Row::Pull(3)],
            "no groups once finished"
        );
    }

    #[test]
    fn a_number_not_listed_can_still_be_opened() {
        let list = listing(vec![pull(12, Status::Open, "a", "bob")], 60);
        assert_eq!(
            rows(&list, Filter::Open, "#400"),
            [Row::Jump(400), Row::More]
        );
        assert_eq!(
            rows(&list, Filter::Merged, "#12"),
            [Row::Pull(12), Row::More]
        );
        let none = listing(Vec::new(), 0);
        assert!(matches!(
            rows(&none, Filter::Open, "")[..],
            [Row::Nothing(_)]
        ));
    }
}
