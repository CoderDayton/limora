use super::{
    diff::Source,
    panel::{MenuTarget, Picked},
};
use crate::desktop::{
    files::{drag::DraggedFile, line_totals, scrollbar::Scroller},
    shell::{
        Shell,
        format::{day_groups, short_age},
    },
    ui::{
        components::{Changed, InputState, glyph, group_header, line, meta, skeleton, zpx},
        theme::{
            self, icon, size, space,
            token::{self, Tone},
        },
    },
};
use gpui::{
    AnyElement, AppContext, Context, Div, Entity, HighlightStyle, InteractiveElement, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, StyledText, Subscription,
    Window, div, prelude::FluentBuilder,
};
use limora_git::log::{Commit, PAGE, Ref, RefKind};
use std::time::SystemTime;

/// One row of History; only those on screen are built.
#[derive(Clone, PartialEq)]
pub(crate) enum HistoryRow {
    /// A day group, with the count shown beside "Not pushed".
    Header(&'static str, Option<usize>),
    /// A commit by its index in the snapshot, and its id.
    Commit(usize, String),
    More,
}

pub(crate) fn history_input(
    window: &mut Window,
    cx: &mut Context<Shell>,
) -> (Entity<InputState>, Subscription) {
    let input = cx.new(|cx| InputState::new("Find commits", window, cx));
    let changes = cx.subscribe_in(&input, window, |_, _, _: &Changed, _, cx| cx.notify());
    (input, changes)
}

impl Shell {
    pub(crate) fn commit_list(&self, cx: &mut Context<Self>) -> AnyElement {
        if !self.snapshot.commits_read {
            return div()
                .px(zpx(theme::space::S16))
                .pt(zpx(space::S14))
                .child(skeleton(
                    "history-loading",
                    &[0.3, 0.9, 0.75, 0.85, 0.6, 0.8, 0.7],
                    size::META,
                ))
                .into_any_element();
        }
        let rows = self.history_rows(cx);
        if rows.is_empty() {
            let loaded = self.snapshot.commits.len();
            let older = self.more_commits();
            let empty = match (loaded, older) {
                (0, _) => "no commits".to_owned(),
                (_, false) => "no matching commits".to_owned(),
                (_, true) => format!("none in the newest {loaded}"),
            };
            return div()
                .child(div().px(zpx(theme::space::S16)).child(meta(empty)))
                .children(older.then(|| self.older_row(cx)))
                .into_any_element();
        }
        self.sync_history(rows);
        div()
            .relative()
            .size_full()
            .child(
                gpui::list(
                    self.git_panel.history.clone(),
                    cx.processor(|this, index, _, cx| this.history_row(index, cx)),
                )
                .size_full(),
            )
            .children(self.scrollbar(Scroller::History, cx))
            .into_any_element()
    }

    /// Older commits may be left to load.
    fn more_commits(&self) -> bool {
        self.snapshot.commits.len() >= self.git_panel.limit
    }

    /// Every row of the list, without building any of them.
    fn history_rows(&self, cx: &Context<Self>) -> Vec<HistoryRow> {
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
            return Vec::new();
        }
        let unpushed = commits.iter().filter(|(_, c)| c.unpushed).count();
        let mut days = day_groups(
            commits
                .iter()
                .filter(|(_, c)| !c.unpushed)
                .map(|(_, c)| c.time),
            SystemTime::now(),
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
                rows.push(HistoryRow::Header(
                    name,
                    commit.unpushed.then_some(unpushed),
                ));
            }
            rows.push(HistoryRow::Commit(index, commit.id.clone()));
        }
        if self.more_commits() {
            rows.push(HistoryRow::More);
        }
        rows
    }

    /// Keeps the rows that did not change, so loading more or a refresh
    /// leaves the scroll where it was.
    fn sync_history(&self, rows: Vec<HistoryRow>) {
        let mut old = self.git_panel.history_rows.borrow_mut();
        if *old == rows {
            return;
        }
        let same = old.iter().zip(&rows).take_while(|(a, b)| a == b).count();
        let list = &self.git_panel.history;
        list.splice(same..old.len(), rows.len() - same);
        // Measures the new rows too, so the scrollbar spans all of them.
        if rows.len() > same {
            list.remeasure_items(same..rows.len());
        }
        *old = rows;
    }

    fn history_row(&self, at: usize, cx: &mut Context<Self>) -> AnyElement {
        let row = self.git_panel.history_rows.borrow().get(at).cloned();
        let row = match row {
            Some(HistoryRow::Header(name, count)) => {
                group_header(name, count, None).into_any_element()
            }
            Some(HistoryRow::Commit(index, _)) => match self.snapshot.commits.get(index) {
                Some(commit) => {
                    let rows = self.git_panel.history_rows.borrow();
                    let above = at.checked_sub(1).and_then(|at| rows.get(at));
                    let spot = Spot {
                        head: index == 0,
                        unpushed: commit.unpushed,
                        first: matches!(above, Some(HistoryRow::Header(..))),
                        joined: !self.history_search || self.history_input.read(cx).is_empty(),
                    };
                    drop(rows);
                    self.commit_row(index, commit, spot, SystemTime::now(), cx)
                }
                None => div().into_any_element(),
            },
            Some(HistoryRow::More) => self.older_row(cx),
            None => div().into_any_element(),
        };
        let last = at + 1 == self.git_panel.history_rows.borrow().len();
        div()
            .w_full()
            .when(last, |row| row.pb(zpx(space::S10)))
            .child(row)
            .into_any_element()
    }

    /// Reads another page of history, below the last commit.
    fn older_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let loading = self.git_panel.loading_more;
        div()
            .id("history-older")
            .mx(zpx(space::S8))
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
                "Load more".to_owned()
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
        spot: Spot,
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
        let group = SharedString::from(format!("commit-{index}"));
        let set_apart = HighlightStyle {
            color: Some(token::text_muted()),
            ..Default::default()
        };
        let summary = StyledText::new(commit.summary.clone())
            .with_highlights([(0..prefix(&commit.summary), set_apart)]);
        div()
            .id(("commit", index))
            .group(group.clone())
            .relative()
            .on_drag(drag, |commit, _, _, cx| {
                gpui::AppContext::new(cx, |_| commit.clone())
            })
            .mx(zpx(space::S8))
            .px(zpx(space::S8))
            .py(zpx(space::S6))
            .flex()
            .gap(zpx(space::S10))
            .rounded(zpx(size::CONTROL_RADIUS - 1.))
            .cursor_pointer()
            .when(open, |row| row.bg(token::raised()))
            .hover(|row| row.bg(token::raised()))
            .children(branch_line(spot))
            .child(rail(spot, open, group))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .line_height(zpx(size::META_LINE))
                    .child(
                        div()
                            .truncate()
                            .text_size(zpx(size::META))
                            .text_color(token::text())
                            .child(summary),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(zpx(space::S8))
                            .text_size(zpx(size::LABEL))
                            .children(commit.refs.iter().map(ref_pill))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(token::text_muted())
                                    .child(commit.author.clone()),
                            )
                            .child(div().flex_none().text_color(token::text_faint()).child(age))
                            .child(div().flex_1())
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

/// How much of a summary is its `type(scope): ` prefix, in bytes.
fn prefix(summary: &str) -> usize {
    let Some(colon) = summary.find(": ") else {
        return 0;
    };
    let head = summary[..colon].trim_end_matches('!');
    let kind = match head.split_once('(') {
        Some((kind, scope)) if scope.ends_with(')') => kind,
        Some(_) => return 0,
        None => head,
    };
    if !kind.is_empty() && kind.bytes().all(|b| b.is_ascii_lowercase()) {
        colon + 1
    } else {
        0
    }
}

/// Where a commit sits on the branch's line.
#[derive(Clone, Copy)]
struct Spot {
    head: bool,
    unpushed: bool,
    /// The first of its group, where the line starts at the dot.
    first: bool,
    /// The neighbours are its real ones, so a line may join them.
    joined: bool,
}

const RAIL: f32 = 13.;
/// From a row's top to the middle of its dot.
const DOT_AT: f32 = space::S6 + size::META_LINE / 2.;

/// The branch's line down the side of a row, behind its dot.
fn branch_line(spot: Spot) -> Option<Div> {
    spot.joined.then(|| {
        div()
            .absolute()
            .top(zpx(if spot.first { DOT_AT } else { 0. }))
            .bottom_0()
            .left(zpx(space::S8 + RAIL / 2.))
            .ml(-line() / 2.)
            .w(line())
            .bg(if spot.unpushed {
                Tone::Accent.solid().opacity(0.5)
            } else {
                token::border()
            })
    })
}

/// The commit's dot: hollow for the newest, filled while not pushed, faint
/// after. A ring of the row's own shade holds the line off it.
fn rail(spot: Spot, open: bool, group: SharedString) -> Div {
    let accent = Tone::Accent.solid();
    let mark = div().size(zpx(9.)).rounded_full();
    div()
        .size(zpx(RAIL))
        .mt(zpx((size::META_LINE - RAIL) / 2.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(if open { token::raised() } else { token::pane() })
        .group_hover(group, |ring| ring.bg(token::raised()))
        .child(match (spot.head, spot.unpushed) {
            (true, _) => mark.border_2().border_color(accent),
            (false, true) => mark.bg(accent),
            (false, false) => mark.bg(token::text_faint()),
        })
}

fn ref_pill(reference: &Ref) -> Div {
    let tone = match reference.kind {
        RefKind::Branch => Tone::Accent,
        RefKind::Remote => Tone::Neutral,
        RefKind::Tag => Tone::Warm,
    };
    div()
        .flex_shrink_1()
        .min_w_0()
        .max_w(gpui::relative(0.6))
        .px(zpx(5.))
        .rounded(zpx(theme::radius::XS))
        .bg(tone.tint())
        .font_family(theme::MONO)
        .text_size(zpx(size::LABEL - 1.))
        .text_color(tone.solid())
        .truncate()
        .child(reference.name.clone())
}

#[cfg(test)]
mod tests {
    use super::prefix;

    #[test]
    fn only_a_conventional_prefix_is_set_apart() {
        assert_eq!(prefix("feat(panel): add tabs"), "feat(panel):".len());
        assert_eq!(prefix("fix!: stop"), "fix!:".len());
        for plain in [
            "Merge branch 'a': b",
            "add tabs",
            "Note: read this",
            "a (b: c",
        ] {
            assert_eq!(prefix(plain), 0, "{plain}");
        }
    }
}
