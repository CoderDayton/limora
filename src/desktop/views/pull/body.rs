//! What the pull request view draws: its header, and the conversation.
use super::{Compose, PullEvent, PullView, Read, Tab};
use crate::desktop::{
    editor::hover::{Block, Look, prose},
    files::line_totals,
    git::pulls::{
        action, age, can_merge, checks_bar, checks_text,
        data::{Detail, Entry, Mergeable, Note, Op, Outcome, Status, Thread, Verdict},
        of_branch, outcome_look, overall, status_look,
    },
    terminal::{OpenFile, PaneCommand, input::pane_shortcut},
    ui::{
        components::{
            chip, copy_chip, dismiss_layer, empty, glyph, icon_button, key, keyed, line, menu,
            menu_item, menu_separator, modal_notice, more_menu, outlined, pill, segmented,
            skeleton, zpx,
        },
        theme::{
            SANS, icon, radius, size, space,
            token::{self, Tone},
        },
    },
};
use gpui::{
    AnyElement, Context, Div, FontWeight, Hsla, InteractiveElement, IntoElement, KeyDownEvent,
    ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder,
};
use std::time::SystemTime;

/// The list's items before the first entry: the state and the description.
pub(super) const BEFORE: usize = 2;
/// The widest text column, so lines stay readable in a wide pane.
pub(super) const COLUMN: f32 = 900.;
const MENU_WIDTH: f32 = 250.;

fn verdict_look(verdict: Verdict) -> (&'static str, &'static str, Hsla) {
    match verdict {
        Verdict::Approved => (icon::PASSED, "approved", Tone::Ok.solid()),
        Verdict::Changes => (icon::DIFF, "requested changes", Tone::Danger.solid()),
        Verdict::Commented => (icon::COMMENT, "reviewed", token::text_muted()),
        Verdict::Dismissed => (icon::SKIPPED, "review dismissed", token::text_faint()),
        Verdict::Waiting => (icon::WAITING, "asked to review", Tone::Warm.solid()),
    }
}

/// Whether it can merge, in words.
fn state_look(detail: &Detail) -> (&'static str, Hsla, String) {
    let pull = &detail.pull;
    let base = &pull.base;
    let muted = token::text_muted();
    let when = detail.ended.map(age).unwrap_or_default();
    match (pull.status, detail.mergeable) {
        (Status::Merged, _) => (
            icon::MERGE,
            Tone::Accent.solid(),
            format!("Merged into {base} by {} · {when}", detail.merged_by),
        ),
        (Status::Closed, _) => (
            icon::PULL_CLOSED,
            Tone::Danger.solid(),
            format!("Closed without merging · {when}"),
        ),
        _ if detail.queued => (
            icon::WAITING,
            Tone::Warm.solid(),
            "In the merge queue".to_owned(),
        ),
        (_, Mergeable::Conflicts) => (
            icon::FAILED,
            Tone::Danger.solid(),
            format!("Conflicts with {base}"),
        ),
        (Status::Draft, _) => (icon::PULL_DRAFT, muted, "Still a draft".to_owned()),
        (_, Mergeable::Clean) => (
            icon::PASSED,
            Tone::Ok.solid(),
            format!("Ready to merge into {base}"),
        ),
        (_, Mergeable::Unstable) => (
            icon::PASSED,
            Tone::Warm.solid(),
            "Can merge, but not every check passed".to_owned(),
        ),
        (_, Mergeable::Behind) => (
            icon::WAITING,
            Tone::Warm.solid(),
            format!("Behind {base}: update the branch first"),
        ),
        (_, Mergeable::Blocked) => (
            icon::WAITING,
            Tone::Warm.solid(),
            "Waiting for a required review or check".to_owned(),
        ),
        (_, Mergeable::Unknown) => (
            icon::WAITING,
            muted,
            "GitHub is working out whether it can merge".to_owned(),
        ),
    }
}

pub(super) fn column(child: impl IntoElement) -> Div {
    div()
        .w_full()
        .flex()
        .justify_center()
        .px(zpx(space::S14))
        .child(div().w_full().max_w(zpx(COLUMN)).min_w_0().child(child))
}

pub(super) fn card() -> Div {
    outlined(radius::LG, token::raised_faint())
}

impl PullView {
    pub(super) fn prose(&self, id: impl Into<gpui::ElementId>, docs: &[Block]) -> AnyElement {
        div()
            .id(id)
            .child(prose(docs, &Look::new(&self.look)))
            .into_any_element()
    }

    fn header(&self, cx: &mut Context<Self>) -> Div {
        let pull = self.detail.as_ref().map(|detail| &detail.pull);
        let bar = div()
            .flex_none()
            .h(zpx(size::HEADER))
            .px(zpx(space::S14))
            .flex()
            .items_center()
            .gap(zpx(space::S10));
        let title = |text: SharedString| {
            div()
                .min_w_0()
                .truncate()
                .text_color(token::text())
                .font_weight(FontWeight::MEDIUM)
                .child(text)
        };
        let bar = match pull {
            Some(pull) => {
                let (glyph_path, text, tint) = status_look(pull.status);
                bar.child(
                    div()
                        .flex_none()
                        .h(zpx(26.))
                        .px(zpx(space::S10))
                        .flex()
                        .items_center()
                        .gap(zpx(space::S6))
                        .rounded_full()
                        .bg(token::tint(tint))
                        .text_size(zpx(size::META))
                        .text_color(tint)
                        .child(glyph(glyph_path, size::ICON_SMALL, tint))
                        .child(text),
                )
                .child(title(pull.title.clone().into()))
                .child(
                    div()
                        .flex_none()
                        .text_color(token::text_muted())
                        .child(format!("#{}", pull.number)),
                )
            }
            None => bar.child(title(self.title())),
        };
        let spinning = self.busy.is_some() || self._load.is_some();
        bar.child(div().flex_1())
            .children(self.busy.map(|busy| {
                div()
                    .flex_none()
                    .text_size(zpx(size::META))
                    .text_color(token::text_muted())
                    .child(busy)
            }))
            .child(if spinning {
                div()
                    .size(zpx(size::ROW))
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .child(self.spinners.get(
                        key("pull-view-busy", 0),
                        (size::ICON_SMALL, token::text_muted()),
                        cx,
                    ))
                    .into_any_element()
            } else {
                icon_button("pull-view-reload", icon::REFRESH)
                    .tooltip("Reload")
                    .on_click(cx.listener(|this, _, _, cx| this.reload(cx)))
                    .into_any_element()
            })
            .children(self.detail.as_ref().map(|detail| self.more(detail, cx)))
    }

    fn more(&self, detail: &Detail, cx: &mut Context<Self>) -> Div {
        let pull = &detail.pull;
        let url = pull.url.clone();
        let copied = pull.url.clone();
        let mut popup = menu("pull-view-menu", MENU_WIDTH);
        if !url.is_empty() {
            popup = popup
                .child(
                    menu_item("pull-view-web", icon::GLOBE, "Open on GitHub", false).on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.menu = false;
                            cx.open_url(&url);
                            cx.notify();
                        }),
                    ),
                )
                .child(
                    menu_item("pull-view-link", icon::COPY, "Copy link", false).on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.menu = false;
                            cx.write_to_clipboard(gpui::ClipboardItem::new_string(copied.clone()));
                            cx.notify();
                        }),
                    ),
                );
        }
        if detail.can_update && pull.status != Status::Merged {
            popup = popup.child(menu_separator());
            if pull.status == Status::Open {
                popup = popup.child(
                    menu_item(
                        "pull-view-draft",
                        icon::PULL_DRAFT,
                        "Convert to draft",
                        false,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.run(Op::Draft(true), cx))),
                );
            }
            popup = if pull.status == Status::Closed {
                popup.child(
                    menu_item("pull-view-reopen", icon::PULL, "Reopen", false)
                        .on_click(cx.listener(|this, _, _, cx| this.run(Op::Open(true), cx))),
                )
            } else {
                let pull = pull.clone();
                popup.child(
                    menu_item("pull-view-close", icon::PULL_CLOSED, "Close…", true).on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.menu = false;
                            cx.emit(PullEvent::Close(pull.clone()));
                            cx.notify();
                        }),
                    ),
                )
            };
        }
        more_menu(
            "pull-view-more",
            self.menu,
            cx.listener(|this, _, _, cx| {
                this.menu = !this.menu;
                cx.notify();
            }),
            popup,
        )
    }

    /// The branches, who opened it and its size.
    fn facts(&self, detail: &Detail) -> Div {
        let pull = &detail.pull;
        let head = if pull.fork {
            format!("{}:{}", pull.head_owner, pull.head)
        } else {
            pull.head.clone()
        };
        div()
            .flex_none()
            .px(zpx(space::S14))
            .pb(zpx(space::S10))
            .flex()
            .flex_wrap()
            .items_center()
            .gap(zpx(space::S8))
            .text_size(zpx(size::META))
            .text_color(token::text_muted())
            .child(copy_chip(
                "pull-view-head",
                icon::BRANCH,
                head,
                pull.head.clone(),
            ))
            .child("into")
            .child(copy_chip(
                "pull-view-base",
                icon::BRANCH,
                pull.base.clone(),
                pull.base.clone(),
            ))
            .child(format!("{} · {}", pull.author, age(pull.created)))
            .child(line_totals(pull.added, pull.removed))
            .children(pull.labels.iter().map(|label| {
                let tint: Hsla = gpui::rgb(label.color).into();
                div()
                    .h(zpx(22.))
                    .px(zpx(space::S8))
                    .flex()
                    .items_center()
                    .gap(zpx(space::S6))
                    .rounded_full()
                    .bg(token::raised())
                    .text_size(zpx(size::LABEL))
                    .text_color(token::text_secondary())
                    .child(div().size(zpx(8.)).rounded_full().bg(tint))
                    .child(label.name.clone())
            }))
    }

    fn tabs(&self, detail: &Detail, cx: &mut Context<Self>) -> Div {
        let count = |name: &str, count: usize| match count {
            0 => name.to_owned(),
            count => format!("{name} {count}"),
        };
        let tabs = [
            ("pull-tab-talk", Tab::Talk, "Conversation".to_owned()),
            ("pull-tab-files", Tab::Files, count("Files", detail.files)),
            (
                "pull-tab-commits",
                Tab::Commits,
                count("Commits", detail.commit_total),
            ),
            (
                "pull-tab-checks",
                Tab::Checks,
                count("Checks", detail.pull.checks.total()),
            ),
        ];
        div()
            .flex_none()
            .px(zpx(space::S14))
            .pb(zpx(space::S10))
            .flex()
            .flex_wrap()
            .items_center()
            .gap(zpx(space::S8))
            .border_b(line())
            .border_color(token::border())
            .child(
                segmented()
                    .min_w_0()
                    .flex_wrap()
                    .children(tabs.map(|(id, tab, text)| {
                        pill(id, text, self.tab == tab).on_click(
                            cx.listener(move |this, _, window, cx| this.choose(tab, window, cx)),
                        )
                    })),
            )
            .child(div().flex_1())
            .children(self.actions(detail, cx))
    }

    /// What can be done to it now, the likely one accented.
    fn actions(&self, detail: &Detail, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let (pull, repo) = (&detail.pull, &detail.repo);
        let mut actions = Vec::new();
        let run = |id, glyph_path, text, accent, op: Op, cx: &mut Context<Self>| {
            action(id, glyph_path, text, accent)
                .on_click(cx.listener(move |this, _, _, cx| this.run(op.clone(), cx)))
                .into_any_element()
        };
        let here = self
            .place
            .as_ref()
            .is_some_and(|place| of_branch(place, std::iter::once(pull)).is_some());
        if pull.status.live() && !here {
            let pull = pull.clone();
            actions.push(
                action("pull-view-checkout", icon::BRANCH, "Check out", false)
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(PullEvent::Checkout(pull.clone()));
                    }))
                    .into_any_element(),
            );
        }
        if pull.status == Status::Draft && detail.can_update {
            let op = Op::Draft(false);
            actions.push(run(
                "pull-view-ready",
                icon::PULL,
                "Mark ready",
                true,
                op,
                cx,
            ));
        }
        let behind = detail.mergeable == Mergeable::Behind;
        if pull.status.live() && behind && detail.can_update_branch {
            let op = Op::UpdateBranch;
            let text = "Update branch";
            actions.push(run("pull-view-update", icon::REFRESH, text, true, op, cx));
        }
        if !can_merge(repo, pull) || detail.queued {
            return actions;
        }
        let waits = behind || detail.mergeable == Mergeable::Blocked;
        if detail.auto_merge.is_some() {
            let op = Op::AutoMerge(None);
            let text = "Cancel auto-merge";
            actions.push(run("pull-view-auto-off", icon::CLOSE, text, false, op, cx));
        } else if waits && repo.auto_merge && !repo.queue {
            let op = Op::AutoMerge(repo.methods.first().copied());
            let text = "Merge when ready";
            actions.push(run("pull-view-auto", icon::MERGE, text, !behind, op, cx));
        }
        if !waits || repo.queue {
            let (pull, repo) = (pull.clone(), repo.clone());
            let ready = detail.mergeable == Mergeable::Clean;
            actions.push(
                action("pull-view-merge", icon::MERGE, "Merge…", ready)
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(PullEvent::Merge(pull.clone(), repo.clone()));
                    }))
                    .into_any_element(),
            );
        }
        actions
    }

    fn item(&self, at: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(detail) = &self.detail else {
            return div().into_any_element();
        };
        let last = at + 1 == self.entries.len() + BEFORE;
        let item = match at {
            0 => self.state_card(detail, cx).into_any_element(),
            1 => self.description(detail).into_any_element(),
            at => match self.entries.get(at - BEFORE) {
                Some(read) => self.entry(at, read, cx),
                None => div().into_any_element(),
            },
        };
        column(item)
            .pt(zpx(space::S14))
            .when(last, |item| item.pb(zpx(space::S24)))
            .into_any_element()
    }

    fn state_card(&self, detail: &Detail, cx: &mut Context<Self>) -> Div {
        let pull = &detail.pull;
        let (glyph_path, tint, text) = state_look(detail);
        let row = || {
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(zpx(space::S10))
                .text_size(zpx(size::META))
                .text_color(token::text_secondary())
        };
        card()
            .p(zpx(space::S14))
            .flex()
            .flex_col()
            .gap(zpx(space::S10))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(zpx(space::S10))
                    .child(glyph(glyph_path, size::ICON, tint))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(zpx(size::SMALL))
                            .text_color(token::text())
                            .child(text),
                    ),
            )
            .when_some(
                detail.auto_merge.filter(|_| pull.status.live()),
                |card, by| {
                    card.child(row().child(format!("Merges by itself when ready ({})", by.label())))
                },
            )
            .when_some(overall(pull.checks), |card, outcome: Outcome| {
                let (glyph_path, tint) = outcome_look(outcome);
                card.child(checks_bar(pull.checks)).child(
                    row()
                        .id("pull-view-checks")
                        .cursor_pointer()
                        .child(glyph(glyph_path, size::ICON_SMALL, tint))
                        .flex_nowrap()
                        .child(
                            div()
                                .min_w_0()
                                .child(format!("Checks: {}", checks_text(pull.checks))),
                        )
                        .on_click(
                            cx.listener(|this, _, window, cx| this.choose(Tab::Checks, window, cx)),
                        ),
                )
            })
            .when(!detail.reviewers.is_empty(), |card| {
                card.child(
                    row().children(detail.reviewers.iter().map(|(name, verdict)| {
                        let (glyph_path, text, tint) = verdict_look(*verdict);
                        div()
                            .max_w_full()
                            .flex()
                            .items_center()
                            .gap(zpx(space::S6))
                            .child(glyph(glyph_path, size::ICON_SMALL, tint))
                            .child(div().min_w_0().truncate().child(format!("{name} {text}")))
                    })),
                )
            })
    }

    fn by_line(glyph_path: &'static str, tint: Hsla, who: &str, what: &str, at: SystemTime) -> Div {
        div()
            .flex()
            .items_center()
            .gap(zpx(space::S8))
            .text_size(zpx(size::META))
            .line_height(zpx(size::META_LINE))
            .text_color(token::text_muted())
            .child(glyph(glyph_path, size::ICON_SMALL, tint))
            .child(
                div()
                    .text_color(token::text())
                    .font_weight(FontWeight::MEDIUM)
                    .child(who.to_owned()),
            )
            .child(what.to_owned())
            .child(div().text_color(token::text_faint()).child(age(at)))
    }

    fn description(&self, detail: &Detail) -> Div {
        let pull = &detail.pull;
        card()
            .p(zpx(space::S14))
            .flex()
            .flex_col()
            .gap(zpx(space::S10))
            .child(Self::by_line(
                icon::PERSON,
                token::text_muted(),
                &pull.author,
                "opened this",
                pull.created,
            ))
            .child(match &self.description {
                Some(docs) => self.prose("pull-description", docs),
                None => div()
                    .text_size(zpx(size::META))
                    .text_color(token::text_faint())
                    .child("No description")
                    .into_any_element(),
            })
            .when(detail.older > 0, |card| {
                card.child(
                    div()
                        .text_size(zpx(size::META))
                        .text_color(token::text_muted())
                        .child(format!("{} older comments are on GitHub", detail.older)),
                )
            })
    }

    fn entry(&self, at: usize, read: &Read, cx: &mut Context<Self>) -> AnyElement {
        let note = |note: &Note, glyph_path, tint, what: &str| {
            let head = Self::by_line(glyph_path, tint, &note.author, what, note.at);
            let docs = read.notes.first().and_then(Option::as_ref);
            // A bare approval is one line, not a card.
            match docs {
                Some(docs) => card()
                    .p(zpx(space::S14))
                    .flex()
                    .flex_col()
                    .gap(zpx(space::S10))
                    .child(head)
                    .child(self.prose(keyed("pull-note", at), docs)),
                None => div().px(zpx(space::S14)).child(head),
            }
            .into_any_element()
        };
        match &read.entry {
            Entry::Comment(by) => note(by, icon::COMMENT, token::text_muted(), "commented"),
            Entry::Review(verdict, by) => {
                let (glyph_path, what, tint) = verdict_look(*verdict);
                note(by, glyph_path, tint, what)
            }
            Entry::Thread(thread) => self.thread(at, thread, read, cx).into_any_element(),
        }
    }

    fn thread_head(
        &self,
        at: usize,
        thread: &Thread,
        gist: Option<SharedString>,
        cx: &mut Context<Self>,
    ) -> Div {
        let open = gist.is_none();
        let place = match thread.line {
            Some(line) => format!("{}:{line}", thread.path),
            None => thread.path.clone(),
        };
        let link = OpenFile {
            path: self.cwd.join(&thread.path),
            line: thread.line.and_then(|line| u32::try_from(line).ok()),
            column: None,
            end_column: None,
        };
        // The path is GitHub's word: it must stay inside the folder.
        let inside = std::path::Path::new(&thread.path)
            .components()
            .all(|part| matches!(part, std::path::Component::Normal(_)));
        let id = thread.id.clone();
        let small = |text: &'static str| {
            div()
                .flex_none()
                .text_size(zpx(size::LABEL))
                .text_color(token::text_faint())
                .child(text)
        };
        div()
            .px(zpx(space::S14))
            .py(zpx(space::S8))
            .flex()
            .items_center()
            .gap(zpx(space::S8))
            .child(glyph(icon::CODE, size::ICON_SMALL, token::text_muted()))
            .child(
                div()
                    .id(keyed("pull-thread-file", at))
                    .min_w_0()
                    .truncate()
                    .text_size(zpx(size::META))
                    .text_color(token::text_secondary())
                    .child(place)
                    .when(inside, |file| {
                        file.cursor_pointer()
                            .on_click(cx.listener(move |_, _, _, cx| cx.emit(link.clone())))
                    }),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(zpx(size::META))
                    .text_color(token::text_faint())
                    .children(gist),
            )
            .when(thread.outdated, |head| head.child(small("Outdated")))
            .when(thread.resolved, |head| {
                head.child(
                    chip(keyed("pull-thread-fold", at), false)
                        .text_size(zpx(size::META))
                        .child(if open { "Hide" } else { "Resolved" })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !this.unfolded.remove(&id) {
                                this.unfolded.insert(id.clone());
                            }
                            this.list.remeasure_items(at..at + 1);
                            cx.notify();
                        })),
                )
            })
    }

    fn thread(&self, at: usize, thread: &Thread, read: &Read, cx: &mut Context<Self>) -> Div {
        if thread.resolved && !self.unfolded.contains(&thread.id) {
            return card().child(self.thread_head(at, thread, Some(read.gist.clone()), cx));
        }
        let head = self.thread_head(at, thread, None, cx);
        let notes = thread.notes.iter().zip(&read.notes).enumerate();
        let body = div()
            .p(zpx(space::S14))
            .border_t(line())
            .border_color(token::border_subtle())
            .flex()
            .flex_col()
            .gap(zpx(space::S14))
            .children(notes.map(|(nth, (note, docs))| {
                let head = Self::by_line(
                    icon::COMMENT,
                    token::text_muted(),
                    &note.author,
                    "",
                    note.at,
                );
                div()
                    .flex()
                    .flex_col()
                    .gap(zpx(space::S6))
                    .child(head)
                    .children(docs.as_ref().map(|docs| {
                        self.prose(SharedString::from(format!("pull-thread-{at}-{nth}")), docs)
                    }))
            }))
            .child(self.thread_buttons(at, thread, cx));
        card().child(head).child(body)
    }

    fn thread_buttons(&self, at: usize, thread: &Thread, cx: &mut Context<Self>) -> Div {
        let button = |name: &'static str, text: &'static str| {
            chip(keyed(name, at), false)
                .text_size(zpx(size::META))
                .child(text)
        };
        let to = thread.notes.first().map(|note| note.author.clone());
        let reply = Compose::Reply {
            thread: thread.id.clone(),
            to: to.unwrap_or_default(),
        };
        let resolve = Op::Resolve {
            thread: thread.id.clone(),
            on: !thread.resolved,
        };
        div()
            .flex()
            .gap(zpx(space::S8))
            .when(thread.can_reply, |row| {
                row.child(button("pull-thread-reply", "Reply").on_click(
                    cx.listener(move |this, _, window, cx| {
                        this.open_box(reply.clone(), window, cx)
                    }),
                ))
            })
            .when(thread.can_resolve, |row| {
                let text = if thread.resolved {
                    "Unresolve"
                } else {
                    "Resolve"
                };
                row.child(
                    button("pull-thread-resolve", text)
                        .on_click(cx.listener(move |this, _, _, cx| this.run(resolve.clone(), cx))),
                )
            })
    }

    /// What there is before the first answer, or instead of one.
    fn waiting(&self, cx: &mut Context<Self>) -> AnyElement {
        let button = |id, text: &'static str| action(id, icon::REFRESH, text, false);
        let body = match &self.error {
            _ if self.signed_out => empty(
                icon::PULL,
                "Not signed in to GitHub",
                "Sign in from the PRs tab of the side panel",
            )
            .child(
                button("pull-view-sign", "Open the PRs tab")
                    .mt(zpx(space::S10))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(PullEvent::SignIn))),
            ),
            Some(error) => empty(icon::PULL, "The pull request was not loaded", error.clone())
                .child(
                    button("pull-view-retry", "Try again")
                        .mt(zpx(space::S10))
                        .on_click(cx.listener(|this, _, _, cx| this.reload(cx))),
                ),
            None => {
                return column(div().pt(zpx(space::S24)).child(skeleton(
                    "pull-view-loading",
                    &[0.5, 0.9, 0.8, 0.6],
                    18.,
                )))
                .into_any_element();
            }
        };
        div().size_full().child(body).into_any_element()
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(command) = pane_shortcut(&event.keystroke, cx) {
            cx.emit(command);
        } else if event.keystroke.key == "escape" && self.menu {
            self.menu = false;
            cx.notify();
        } else if event.keystroke.key == "escape" && self.compose.is_some() {
            self.close_box(window, cx);
        } else {
            return;
        }
        cx.stop_propagation();
    }
}

impl Render for PullView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.spinners.begin();
        let this = &*self;
        let view = cx.entity().downgrade();
        let root = div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .key_context("PullView")
            .track_focus(&this.focus)
            .when(this.menu, |root| {
                root.on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    this.menu = false;
                    cx.notify();
                }))
            })
            .on_key_down(cx.listener(Self::key_down))
            .on_any_mouse_down(cx.listener(|this, _, window, cx| {
                // The box and the diff take the keys for themselves.
                if !this.focus.contains_focused(window, cx) {
                    window.focus(&this.focus, cx);
                }
                cx.emit(PaneCommand::Activate);
            }))
            .bg(token::pane())
            .font_family(SANS)
            .text_size(zpx(size::SMALL))
            .child(this.header(cx));
        let root = match &this.detail {
            None => root.child(div().flex_1().min_h_0().child(this.waiting(cx))),
            Some(detail) => root
                .child(this.facts(detail))
                .child(this.tabs(detail, cx))
                .children(this.error.clone().map(|error| {
                    div()
                        .flex_none()
                        .px(zpx(space::S14))
                        .pt(zpx(space::S10))
                        .child(modal_notice(icon::PULL, error))
                }))
                .child(
                    div().flex_1().min_h_0().child(match this.tab {
                        Tab::Talk => gpui::list(
                            this.list.clone(),
                            cx.processor(|this, at, _, cx| this.item(at, cx)),
                        )
                        .size_full()
                        .into_any_element(),
                        Tab::Checks => this.checks(detail, cx),
                        Tab::Commits => this.commits(detail, cx),
                        Tab::Files => this.files(cx),
                    }),
                )
                .when(this.tab == Tab::Talk, |root| {
                    root.child(this.composer(detail, cx))
                }),
        };
        let root = root.when(this.menu, |root| {
            root.child(dismiss_layer("pull-view-dismiss", move |_, cx| {
                let _ = view.update(cx, |this, cx| {
                    this.menu = false;
                    cx.notify();
                });
            }))
        });
        self.spinners.end();
        root
    }
}
