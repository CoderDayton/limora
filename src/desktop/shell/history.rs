//! The Changes tab's two groups: the uncommitted files, folding under their
//! header, and the commit history pinned to the card's bottom, which folds
//! down to its header. Each commit opens to the files it changed; a file, or
//! a commit's diff button, opens the diff.
use super::{Shell, files::badge_tint, format::short_age};
use crate::desktop::{
    components::{chevron, file_glyph, icon_button, label, meta, zpx},
    git_diff::Source,
    git_log::{self, Commit, MAX_COMMITS},
    theme::{self, color, icon, size},
    workspace::Badge,
};
use gpui::{
    AnyElement, Context, Div, ElementId, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
    relative,
};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    time::SystemTime,
};

/// The graph's column, and the share of the card the open history takes.
const GRAPH: f32 = 22.;
const HISTORY_SHARE: f32 = 0.45;
/// Commits whose files are kept once read; past this the cache starts over.
const CACHED: usize = 64;

#[derive(Default)]
pub(super) struct History {
    uncommitted_folded: bool,
    open: bool,
    expanded: HashSet<String>,
    files: HashMap<String, Vec<(PathBuf, Badge)>>,
}

impl Shell {
    /// The uncommitted files under a header that folds them away.
    pub(super) fn uncommitted(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let open = !self.history.uncommitted_folded;
        let header = section_header(
            "uncommitted",
            "UNCOMMITTED",
            self.snapshot.git.changed.to_string(),
            open,
        )
        .on_click(cx.listener(|this, _, _, cx| {
            this.history.uncommitted_folded = !this.history.uncommitted_folded;
            cx.notify();
        }));
        // The refresh sits beside the header, not in it, so it never folds.
        let header = div()
            .flex()
            .items_center()
            .pr(zpx(8.))
            .child(header.flex_1().min_w_0())
            .child(self.action_button(
                "refresh-changes",
                icon::REFRESH,
                "Reload the changes",
                cx,
                |this, _, cx| this.refresh(cx),
            ));
        let mut rows = vec![header.into_any_element()];
        if open {
            rows.extend(self.change_rows(cx));
        }
        rows
    }

    /// The commit history, pinned under the list; open, it rises to take
    /// part of the card.
    pub(super) fn commits_panel(&self, cx: &mut Context<Self>) -> Div {
        let commits = &self.snapshot.commits;
        let open = self.history.open;
        let count = if commits.len() >= MAX_COMMITS {
            format!("{MAX_COMMITS}+")
        } else {
            commits.len().to_string()
        };
        let header = section_header("commits", "COMMITS", count, open).on_click(cx.listener(
            |this, _, _, cx| {
                this.history.open = !this.history.open;
                cx.notify();
            },
        ));
        let now = SystemTime::now();
        let last = commits.len().saturating_sub(1);
        let rows = commits
            .iter()
            .enumerate()
            .flat_map(|(index, commit)| self.commit_rows(index, commit, index == last, now, cx));
        div()
            .flex_none()
            .flex()
            .flex_col()
            .border_t_1()
            .border_color(color(theme::BORDER))
            .child(header)
            .when(open, |panel| {
                panel.h(relative(HISTORY_SHARE)).child(
                    div()
                        .id("commit-list")
                        .flex_1()
                        .min_h_0()
                        .pb(zpx(8.))
                        .overflow_y_scroll()
                        .children(rows)
                        .when(commits.is_empty(), |list| {
                            list.child(div().px(zpx(16.)).child(meta("no commits")))
                        }),
                )
            })
    }

    /// A commit's row and, while it is open, who made it and its files.
    fn commit_rows(
        &self,
        index: usize,
        commit: &Commit,
        last: bool,
        now: SystemTime,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let open = self.history.expanded.contains(&commit.id);
        let id = commit.id.clone();
        let age = short_age(now.duration_since(commit.time).unwrap_or_default());
        let whole = commit.id.clone();
        let group = SharedString::from(format!("commit-{index}"));
        let row = row(("commit", index))
            .group(group.clone())
            .cursor_pointer()
            .child(slot(chevron(
                ("commit-fold", index),
                open,
                color(theme::FAINT),
            )))
            .child(graph(index > 0, !last, Some(commit.merge)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(color(theme::SUBTLE))
                    .child(commit.summary.clone()),
            )
            .child(age_or_diff(index, age, whole, group, cx))
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_commit(&id, cx)));
        let mut rows = vec![row.into_any_element()];
        if !open {
            return rows;
        }
        let short = &commit.id[..commit.id.len().min(7)];
        rows.push(
            detail(("commit-who", index), !last)
                .child(meta(format!("{short} · {}", commit.author)).text_color(color(theme::FAINT)))
                .into_any_element(),
        );
        match self.history.files.get(&commit.id) {
            None => rows.push(
                detail(("commit-wait", index), !last)
                    .child(meta("reading…"))
                    .into_any_element(),
            ),
            Some(files) => rows.extend(files.iter().enumerate().map(|(at, (path, badge))| {
                let file = CommitFile {
                    commit: &commit.id,
                    index,
                    at,
                    path,
                    badge: *badge,
                };
                self.commit_file(file, !last, cx)
            })),
        }
        rows
    }

    /// A file under an open commit; it opens the commit's diff at itself.
    fn commit_file(
        &self,
        CommitFile {
            commit,
            index,
            at,
            path,
            badge,
        }: CommitFile,
        line_below: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let folder = self
            .cwd()
            .and_then(|cwd| {
                path.parent()?
                    .strip_prefix(cwd)
                    .ok()
                    .map(|f| f.to_string_lossy().into_owned())
            })
            .unwrap_or_default();
        let (open, source) = (path.to_path_buf(), Source::Commit(commit.to_owned()));
        let drag = self.diff_drag(path, source.clone());
        detail(
            SharedString::from(format!("commit-file-{index}-{at}")),
            line_below,
        )
        .cursor_pointer()
        .on_drag(drag, |file, _, _, cx| {
            gpui::AppContext::new(cx, |_| file.clone())
        })
        .hover(|row| row.bg(color(theme::RAISED)))
        .child(file_glyph(path, size::ICON_SMALL, false))
        .child(
            div()
                .flex_none()
                .text_color(color(theme::SUBTLE))
                .child(name),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(color(theme::FAINT))
                .child(folder),
        )
        .child(
            meta(badge.letter())
                .flex_none()
                .text_color(color(badge_tint(badge))),
        )
        .on_click(cx.listener(move |this, _, window: &mut Window, cx| {
            this.open_diff(source.clone(), Some(open.clone()), window, cx)
        }))
        .into_any_element()
    }

    /// Open or close a commit, reading its files the first time.
    fn toggle_commit(&mut self, id: &str, cx: &mut Context<Self>) {
        if !self.history.expanded.remove(id) {
            self.history.expanded.insert(id.to_owned());
            if !self.history.files.contains_key(id) {
                self.read_commit(id.to_owned(), cx);
            }
        }
        cx.notify();
    }

    /// Read a commit's files in the background.
    fn read_commit(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(cwd) = self.cwd() else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let read = id.clone();
            let files = cx
                .background_executor()
                .spawn(async move { git_log::files(&cwd, &read) })
                .await;
            let _ = this.update(cx, |this, cx| {
                // Open commits keep their files, or they would wait forever.
                if this.history.files.len() >= CACHED {
                    let expanded = &this.history.expanded;
                    this.history.files.retain(|id, _| expanded.contains(id));
                }
                this.history.files.insert(id, files);
                cx.notify();
            });
        })
        .detach();
    }
}

/// A commit's age, giving way to its diff button while the row is hovered.
fn age_or_diff(
    index: usize,
    age: String,
    commit: String,
    group: SharedString,
    cx: &mut Context<Shell>,
) -> Div {
    let button = icon_button(("commit-diff", index), icon::CODE)
        .tooltip("Show the commit's diff")
        .on_click(cx.listener(move |this, _, window, cx| {
            cx.stop_propagation();
            this.open_diff(Source::Commit(commit.clone()), None, window, cx);
        }));
    div()
        .relative()
        .h_full()
        .min_w(zpx(size::ROW))
        .flex_none()
        .flex()
        .items_center()
        .justify_end()
        .child(
            meta(age)
                .text_color(color(theme::FAINT))
                .group_hover(group.clone(), |age| age.opacity(0.)),
        )
        .child(
            div()
                .absolute()
                .top_0()
                .right(zpx(-6.))
                .opacity(0.)
                .group_hover(group, |slot| slot.opacity(1.))
                .child(button),
        )
}

/// A file a commit changed, and where its row sits.
struct CommitFile<'a> {
    commit: &'a str,
    index: usize,
    at: usize,
    path: &'a Path,
    badge: Badge,
}

/// A group's header: chevron, caps title and count.
fn section_header(
    id: &'static str,
    title: &'static str,
    count: String,
    open: bool,
) -> gpui::Stateful<Div> {
    row(id)
        .cursor_pointer()
        .child(slot(chevron((id, 0usize), open, color(theme::FAINT))))
        .child(label(title))
        .child(meta(count))
}

fn row(id: impl Into<ElementId>) -> gpui::Stateful<Div> {
    div()
        .id(id)
        .h(zpx(size::ROW))
        .mx(zpx(6.))
        .px(zpx(8.))
        .flex()
        .flex_none()
        .items_center()
        .gap(zpx(6.))
        .rounded(zpx(size::CONTROL_RADIUS))
        .text_size(zpx(size::SMALL))
        .hover(|row| row.bg(color(theme::RAISED)))
}

fn slot(child: impl IntoElement) -> Div {
    div().w(zpx(size::ICON_SMALL)).flex_none().child(child)
}

/// A row under an open commit: indented past the chevron, the graph's line
/// running through.
fn detail(id: impl Into<ElementId>, line_below: bool) -> gpui::Stateful<Div> {
    div()
        .id(id)
        .h(zpx(size::ROW - 6.))
        .mx(zpx(6.))
        .pl(zpx(8. + size::ICON_SMALL + 6.))
        .pr(zpx(8.))
        .flex()
        .flex_none()
        .items_center()
        .gap(zpx(6.))
        .rounded(zpx(size::CONTROL_RADIUS))
        .text_size(zpx(size::SMALL))
        .child(graph(line_below, line_below, None))
}

/// The graph's column: the line above and below, and a commit's dot, hollow
/// for a merge.
fn graph(above: bool, below: bool, dot: Option<bool>) -> Div {
    let accent = color(theme::ACCENT);
    let segment = || {
        div()
            .absolute()
            .left(zpx(GRAPH / 2. - 1.))
            .w(zpx(2.))
            .bg(accent)
    };
    div()
        .relative()
        .w(zpx(GRAPH))
        .h_full()
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .when(above, |cell| cell.child(segment().top_0().h(relative(0.5))))
        .when(below, |cell| {
            cell.child(segment().bottom_0().h(relative(0.5)))
        })
        .when_some(dot, |cell, merge| {
            cell.child(
                div()
                    .size(zpx(9.))
                    .rounded_full()
                    .border_2()
                    .border_color(accent)
                    .bg(if merge { color(theme::PANE) } else { accent }),
            )
        })
}
