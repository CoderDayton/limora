//! The Changes list: staged and unstaged files with their actions, the
//! commit box under them, and the right-click menus of both git lists.
use super::{
    diff::Source,
    panel::{GitAsk, GitMenu, GitOp, MenuTarget, NameKind, Picked},
};
use crate::desktop::{
    files::{badge_letter, line_totals},
    shell::Shell,
    ui::{
        components::{
            Input, InputState, file_glyph, group_header, hover_button, line, menu, menu_item,
            menu_separator, meta, tip, toggle_pill, zpx,
        },
        theme::{
            self, icon, radius, size, space,
            token::{self, Tone},
        },
    },
    workspace::Badge,
};
use gpui::{
    AnyElement, ClipboardItem, Context, InteractiveElement, IntoElement, KeyDownEvent,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder,
};
use limora_git::{changes, commit};
use std::path::{Path, PathBuf};

const MENU_WIDTH: f32 = 268.;

type Action = Box<dyn Fn(&mut Shell, &mut Window, &mut Context<Shell>)>;

/// Splits files into what `git checkout` restores and what `git clean` removes.
fn split(files: &[(PathBuf, Badge)]) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let (new, tracked): (Vec<_>, Vec<_>) = files
        .iter()
        .partition(|(_, badge)| *badge == Badge::Untracked);
    let paths = |files: Vec<&(PathBuf, Badge)>| files.into_iter().map(|(p, _)| p.clone()).collect();
    (paths(tracked), paths(new))
}

fn discard_ask(files: &[(PathBuf, Badge)], base: &Path) -> GitAsk {
    let (tracked, new) = split(files);
    let body = match files {
        [(path, _)] => format!(
            "The changes to {} are lost for good.",
            path.strip_prefix(base).unwrap_or(path).display()
        ),
        _ => format!(
            "The unstaged changes to {} files are lost for good.",
            files.len()
        ),
    };
    let body = if new.is_empty() {
        body
    } else {
        format!("{body} New files are deleted.")
    };
    GitAsk::Confirm {
        op: GitOp::Discard { tracked, new },
        title: "Discard changes?".into(),
        body,
        button: "Discard",
    }
}

impl Shell {
    pub(crate) fn change_rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let git = &self.snapshot.git;
        let staged = git.staged_changes();
        let unstaged = git.unstaged_changes();
        if staged.is_empty() && unstaged.is_empty() {
            return vec![
                div()
                    .px(zpx(space::S16))
                    .child(meta("no changes"))
                    .into_any_element(),
            ];
        }
        let mut rows = Vec::new();
        if !staged.is_empty() {
            let (added, removed) = git.staged_lines;
            let unstage = hover_button("unstage-all", "", icon::MINIMIZE, true).on_click(
                cx.listener(|this, _, window, cx| this.run_git(GitOp::UnstageAll, window, cx)),
            );
            rows.push(self.change_header(
                "Staged",
                staged.len(),
                (added, removed),
                vec![tip(unstage, "Unstage all").into_any_element()],
            ));
            rows.extend(staged.iter().enumerate().map(|(index, (path, badge))| {
                self.change_row(("staged", index), path.clone(), *badge, true, cx)
            }));
        }
        if !unstaged.is_empty() {
            let (added, removed) = git.unstaged_lines;
            let base = self.cwd().unwrap_or_default();
            let ask = discard_ask(&unstaged, &base);
            let discard = hover_button("discard-unstaged", "", icon::UNDO, true).on_click(
                cx.listener(move |this, _, window, cx| this.ask_git(ask.clone(), window, cx)),
            );
            let stage = hover_button("stage-unstaged", "", icon::PLUS, true).on_click(
                cx.listener(|this, _, window, cx| this.run_git(GitOp::StageAll, window, cx)),
            );
            rows.push(self.change_header(
                "Unstaged",
                unstaged.len(),
                (added, removed),
                vec![
                    tip(discard, "Discard all unstaged changes").into_any_element(),
                    tip(stage, "Stage all").into_any_element(),
                ],
            ));
            rows.extend(unstaged.iter().enumerate().map(|(index, (path, badge))| {
                self.change_row(("unstaged", index), path.clone(), *badge, false, cx)
            }));
        }
        rows
    }

    fn change_header(
        &self,
        title: &'static str,
        count: usize,
        (added, removed): (usize, usize),
        buttons: Vec<AnyElement>,
    ) -> AnyElement {
        group_header(
            title,
            Some(count),
            Some(
                div()
                    .flex()
                    .items_center()
                    .gap(zpx(space::S6))
                    .child(line_totals(added, removed).mr(zpx(space::S4)))
                    .children(buttons)
                    .into_any_element(),
            ),
        )
        .into_any_element()
    }

    fn change_row(
        &self,
        id: (&'static str, usize),
        path: PathBuf,
        badge: Badge,
        staged: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let base = self.cwd().unwrap_or_default();
        let shown = path.strip_prefix(&base).unwrap_or(&path);
        let name = shown
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let folder = shown
            .parent()
            .map(|folder| folder.to_string_lossy().into_owned())
            .filter(|folder| !folder.is_empty());
        let deleted = badge == Badge::Deleted;
        let drag = self.diff_drag(&path, Source::Uncommitted);
        let glyph = file_glyph(&path, size::ICON_SMALL, deleted);
        let group = SharedString::from(format!("change-{}-{}", id.0, id.1));
        let open = self.git_panel.menu.as_ref().is_some_and(|menu| {
            matches!(&menu.target, MenuTarget::Change { path: p, staged: s, .. } if *p == path && *s == staged)
        });
        let menu_path = path.clone();
        div()
            .id(id)
            .group(group.clone())
            .cursor_pointer()
            .on_drag(drag, |file, _, _, cx| {
                gpui::AppContext::new(cx, |_| file.clone())
            })
            .mx(zpx(space::S8))
            .px(zpx(space::S8))
            .h(zpx(theme::look::row() - 2.))
            .flex()
            .items_center()
            .gap(zpx(space::S8))
            .rounded(zpx(size::CONTROL_RADIUS - 1.))
            .text_size(zpx(size::SMALL - 1.))
            .when(open, |row| row.bg(token::raised()))
            .hover(|row| row.bg(token::raised()))
            .child(glyph)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(zpx(space::S6))
                    .child(
                        div()
                            .flex_shrink_1()
                            .min_w_0()
                            .max_w(gpui::relative(0.7))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis_middle()
                            .text_color(if deleted {
                                token::text_muted()
                            } else {
                                token::text_secondary()
                            })
                            .when(deleted, |name| name.line_through())
                            .child(name),
                    )
                    .children(folder.map(|folder| {
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis_start()
                            .text_color(token::text_faint())
                            .child(folder)
                    })),
            )
            .children(self.row_buttons(id, &path, badge, staged, open, cx))
            .child(badge_letter(badge))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open_diff(Source::Uncommitted, Some(path.clone()), window, cx)
            }))
            .on_mouse_down(
                gpui::MouseButton::Right,
                cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    let target = MenuTarget::Change {
                        path: menu_path.clone(),
                        staged,
                        badge,
                    };
                    this.open_git_menu(target, event.position, cx)
                }),
            )
            .into_any_element()
    }

    /// Stage, unstage and discard, shown while the row is under the pointer.
    fn row_buttons(
        &self,
        (key, index): (&'static str, usize),
        path: &Path,
        badge: Badge,
        staged: bool,
        shown: bool,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let id = |what: &str| SharedString::from(format!("{what}-{key}-{index}"));
        let group = &SharedString::from(format!("change-{key}-{index}"));
        let paths = vec![path.to_owned()];
        if staged {
            let unstage = hover_button(id("unstage"), group.clone(), icon::MINIMIZE, shown)
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.run_git(GitOp::Unstage(paths.clone()), window, cx)
                }));
            return vec![tip(unstage, "Unstage").into_any_element()];
        }
        let base = self.cwd().unwrap_or_default();
        let ask = discard_ask(&[(path.to_owned(), badge)], &base);
        let discard = hover_button(id("discard"), group.clone(), icon::UNDO, shown).on_click(
            cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.ask_git(ask.clone(), window, cx)
            }),
        );
        let stage = hover_button(id("stage"), group.clone(), icon::PLUS, shown).on_click(
            cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.run_git(GitOp::Stage(paths.clone()), window, cx)
            }),
        );
        vec![
            tip(discard, "Discard changes").into_any_element(),
            tip(stage, "Stage").into_any_element(),
        ]
    }

    /// The message box and button that commit, under the Changes list.
    pub(crate) fn commit_box(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        let git = &self.snapshot.git;
        if !git.repository {
            return None;
        }
        let panel = &self.git_panel;
        let staged = git.staged;
        let changed = git.changed;
        let amend = panel.amend;
        let empty = panel.message.read(cx).text().trim().is_empty();
        let text = match (amend, staged, changed) {
            (true, _, _) => "Amend last commit".to_owned(),
            (false, 0, 0) => "Nothing to commit".to_owned(),
            (false, 0, n) => format!("Commit all {n}"),
            (false, n, _) => format!("Commit {n} staged"),
        };
        let ready = panel.busy.is_none() && (amend || (changed > 0 && !empty));
        let button = div()
            .id("commit-run")
            .flex_none()
            .h(zpx(size::ROW - 2.))
            .px(zpx(space::S12))
            .flex()
            .items_center()
            .rounded(zpx(radius::SM))
            .bg(token::selected())
            .text_color(token::text())
            .child(text)
            .map(|button| {
                if ready {
                    button
                        .cursor_pointer()
                        .hover(|button| button.bg(Tone::Accent.solid().opacity(0.4)))
                        .on_click(cx.listener(|this, _, window, cx| this.commit(window, cx)))
                } else {
                    button.opacity(0.45)
                }
            });
        let amend_pill = toggle_pill("commit-amend", "Amend", amend)
            .h(zpx(size::ROW - 2.))
            .rounded(zpx(radius::SM))
            .when(!amend, |pill| {
                pill.border_color(gpui::transparent_black())
                    .text_color(token::text_muted())
            })
            .on_click(cx.listener(|this, _, window, cx| this.flip_amend(window, cx)));
        let focused = panel.message.read(cx).focused(window);
        Some(
            div()
                .flex_none()
                .mx(zpx(space::S10))
                .mt(zpx(space::S6))
                .mb(zpx(space::S10))
                .flex()
                .flex_col()
                .rounded(zpx(radius::LG))
                .bg(token::chrome())
                .border(line())
                .border_color(if focused {
                    token::focus_ring()
                } else {
                    token::border()
                })
                .child(
                    Input::new(&panel.message)
                        .h(zpx(40.))
                        .px(zpx(space::S12))
                        .border_0()
                        .bg(gpui::transparent_black())
                        .text_size(zpx(size::SMALL - 1.))
                        .on_key_down(cx.listener(Self::commit_key)),
                )
                .child(
                    div()
                        .p(zpx(space::S6))
                        .flex()
                        .items_center()
                        .justify_between()
                        .text_size(zpx(size::META))
                        .child(tip(amend_pill, "Rewrite the last commit"))
                        .child(button),
                ),
        )
    }

    fn commit_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event.keystroke.key.as_str() {
            "enter" => self.commit(window, cx),
            "escape" => self.focus_pane(window, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    fn commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let message = self.git_panel.message.read(cx).text();
        let git = &self.snapshot.git;
        let amend = self.git_panel.amend;
        if !amend && (git.changed == 0 || message.trim().is_empty()) {
            return;
        }
        let all = !amend && git.staged == 0;
        self.run_git(
            GitOp::Commit {
                message,
                all,
                amend,
            },
            window,
            cx,
        );
    }

    /// Amending starts from the last commit's message.
    fn flip_amend(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let panel = &mut self.git_panel;
        panel.amend = !panel.amend;
        let input = panel.message.clone();
        if panel.amend && input.read(cx).is_empty() {
            if let Some(last) = self.cwd().and_then(|cwd| changes::last_message(&cwd)) {
                input.update(cx, |input, cx| input.set_text(last.trim_end(), cx));
            }
        } else if !panel.amend {
            // Clear only the prefilled message, not one the user typed.
            let text = input.read(cx).text();
            let last = self.cwd().and_then(|cwd| changes::last_message(&cwd));
            if last.is_some_and(|last| last.trim_end() == text.trim_end()) {
                input.update(cx, |input, cx| input.clear(cx));
            }
        }
        InputState::focus(&input, window, cx);
        cx.notify();
    }

    pub(crate) fn git_menu_popup(
        &self,
        open: &GitMenu,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let groups = match &open.target {
            MenuTarget::Change {
                path,
                staged,
                badge,
            } => self.change_menu_items(path, *staged, *badge),
            MenuTarget::Commit(picked) => commit_menu_items(picked, open.web.clone()),
        };
        let mut popup = menu("git-menu", MENU_WIDTH);
        for (at, items) in groups.into_iter().enumerate() {
            if at > 0 {
                popup = popup.child(menu_separator());
            }
            for (id, glyph, text, danger, action) in items {
                popup = popup.child(menu_item(id, glyph, text, danger).on_click(cx.listener(
                    move |this, _, window, cx| {
                        this.git_panel.menu = None;
                        action(this, window, cx);
                        cx.notify();
                    },
                )));
            }
        }
        popup
    }

    fn change_menu_items(&self, path: &Path, staged: bool, badge: Badge) -> Vec<Vec<Item>> {
        let base = self.cwd().unwrap_or_default();
        let relative = path
            .strip_prefix(&base)
            .unwrap_or(path)
            .display()
            .to_string();
        let full = path.display().to_string();
        let folder = path.parent().map(Path::to_owned).unwrap_or_default();
        let ask = discard_ask(&[(path.to_owned(), badge)], &base);
        let (diff, file, toggle, ignore) = (
            path.to_owned(),
            path.to_owned(),
            vec![path.to_owned()],
            path.to_owned(),
        );
        let mut first: Vec<Item> = vec![item(
            "git-menu-diff",
            icon::SHOW,
            "Open diff",
            false,
            move |this, window, cx| {
                this.open_diff(Source::Uncommitted, Some(diff.clone()), window, cx)
            },
        )];
        if badge != Badge::Deleted {
            first.push(item(
                "git-menu-file",
                icon::FILE,
                "Open file",
                false,
                move |this, window, cx| this.open_entry(file.clone(), window, cx),
            ));
        }
        let mut second: Vec<Item> = vec![if staged {
            item(
                "git-menu-unstage",
                icon::MINIMIZE,
                "Unstage",
                false,
                move |this, window, cx| this.run_git(GitOp::Unstage(toggle.clone()), window, cx),
            )
        } else {
            item(
                "git-menu-stage",
                icon::PLUS,
                "Stage",
                false,
                move |this, window, cx| this.run_git(GitOp::Stage(toggle.clone()), window, cx),
            )
        }];
        if !staged {
            second.push(item(
                "git-menu-discard",
                icon::UNDO,
                "Discard changes…",
                true,
                move |this, window, cx| this.ask_git(ask.clone(), window, cx),
            ));
        }
        if badge == Badge::Untracked {
            second.push(item(
                "git-menu-ignore",
                icon::HIDE,
                "Add to .gitignore",
                false,
                move |this, window, cx| this.run_git(GitOp::Ignore(ignore.clone()), window, cx),
            ));
        }
        let third: Vec<Item> = vec![
            item(
                "git-menu-copy",
                icon::COPY,
                "Copy path",
                false,
                move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(full.clone())),
            ),
            item(
                "git-menu-copy-relative",
                icon::COPY,
                "Copy relative path",
                false,
                move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(relative.clone())),
            ),
            item(
                "git-menu-reveal",
                icon::REVEAL,
                "Open containing folder",
                false,
                move |_, _, cx| cx.open_with_system(&folder),
            ),
        ];
        vec![first, second, third]
    }
}

type Item = (&'static str, &'static str, String, bool, Action);

fn item(
    id: &'static str,
    glyph: &'static str,
    text: impl Into<String>,
    danger: bool,
    action: impl Fn(&mut Shell, &mut Window, &mut Context<Shell>) + 'static,
) -> Item {
    (id, glyph, text.into(), danger, Box::new(action))
}

fn copy(text: String) -> impl Fn(&mut Shell, &mut Window, &mut Context<Shell>) + 'static {
    move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(text.clone()))
}

fn commit_menu_items(picked: &Picked, web: Option<(String, String)>) -> Vec<Vec<Item>> {
    let id = picked.id.clone();
    let short = id[..id.len().min(7)].to_owned();
    let diff = id.clone();
    let mut first: Vec<Item> = vec![item(
        "commit-menu-diff",
        icon::SHOW,
        "Open diff",
        false,
        move |this, window, cx| this.open_diff(Source::Commit(diff.clone()), None, window, cx),
    )];
    if let Some((host, url)) = web {
        first.push(item(
            "commit-menu-web",
            icon::GLOBE,
            format!("Open on {host}"),
            false,
            move |_, _, cx| cx.open_url(&url),
        ));
    }
    let copies: Vec<Item> = vec![
        item(
            "commit-menu-copy-id",
            icon::COPY,
            "Copy commit ID",
            false,
            copy(id.clone()),
        ),
        item(
            "commit-menu-copy-short",
            icon::COPY,
            format!("Copy {short}"),
            false,
            copy(short.clone()),
        ),
        item(
            "commit-menu-copy-message",
            icon::COPY,
            "Copy summary",
            false,
            copy(picked.summary.clone()),
        ),
    ];
    let (branch, tag) = (picked.clone(), picked.clone());
    let make: Vec<Item> = vec![
        item(
            "commit-menu-branch",
            icon::BRANCH,
            "Create branch here…",
            false,
            move |this, window, cx| {
                this.ask_git(
                    GitAsk::Name {
                        kind: NameKind::Branch,
                        commit: branch.clone(),
                    },
                    window,
                    cx,
                )
            },
        ),
        item(
            "commit-menu-tag",
            icon::TAG,
            "Create tag here…",
            false,
            move |this, window, cx| {
                this.ask_git(
                    GitAsk::Name {
                        kind: NameKind::Tag,
                        commit: tag.clone(),
                    },
                    window,
                    cx,
                )
            },
        ),
    ];
    let mut change: Vec<Item> = Vec::new();
    let checkout = GitAsk::Confirm {
        op: GitOp::Checkout(id.clone()),
        title: format!("Check out {short}?"),
        body: "HEAD is detached at this commit. Switch to a branch to leave it.".into(),
        button: "Check out",
    };
    change.push(item(
        "commit-menu-checkout",
        icon::COMMIT,
        "Check out commit…",
        false,
        move |this, window, cx| this.ask_git(checkout.clone(), window, cx),
    ));
    let revert = GitOp::Revert {
        id: id.clone(),
        merge: picked.merge,
    };
    change.push(item(
        "commit-menu-revert",
        icon::UNDO,
        "Revert commit",
        false,
        move |this, window, cx| this.run_git(revert.clone(), window, cx),
    ));
    if picked.head && picked.unpushed {
        change.push(item(
            "commit-menu-undo",
            icon::UNDO,
            "Undo commit",
            false,
            |this, window, cx| this.run_git(GitOp::UndoLast, window, cx),
        ));
    }
    if !picked.head {
        let reset = GitAsk::Confirm {
            op: GitOp::ResetTo(id.clone()),
            title: format!("Reset the branch to {short}?"),
            body:
                "Later commits leave the branch. Their changes stay in the working tree, unstaged."
                    .into(),
            button: "Reset",
        };
        change.push(item(
            "commit-menu-reset",
            icon::HISTORY,
            "Reset branch to here…",
            true,
            move |this, window, cx| this.ask_git(reset.clone(), window, cx),
        ));
    }
    vec![first, copies, make, change]
}

/// The host's name and the commit's page there, for the menu.
pub(crate) fn web_page(cwd: &Path, id: &str) -> Option<(String, String)> {
    let url = commit::web_url(cwd, id)?;
    let host = url
        .trim_start_matches("https://")
        .split('/')
        .next()?
        .to_owned();
    let name = match host.as_str() {
        "github.com" => "GitHub".to_owned(),
        "gitlab.com" => "GitLab".to_owned(),
        "bitbucket.org" => "Bitbucket".to_owned(),
        "codeberg.org" => "Codeberg".to_owned(),
        _ => host,
    };
    Some((name, url))
}
