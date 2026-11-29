use super::{branch::error_note, chip_above, measure};
use crate::desktop::{
    files::FilesView,
    git::diff::Source,
    shell::Shell,
    ui::{
        components::{
            Menu, menu, menu_item, menu_separator, modal_button, status_chip, switch, zpx,
        },
        theme::{
            self, icon, radius, size, space,
            token::{self, Tone},
        },
    },
    workspace::SpaceGit,
};
use gpui::{
    AnyElement, Context, Div, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent,
    ParentElement, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
};
use limora_git::changes;
use std::path::{Path, PathBuf};

const MENU_WIDTH: f32 = 320.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ChangeAction {
    Stage,
    Stash,
    Push,
    Discard,
}

impl ChangeAction {
    fn run(self, dir: &Path, keep_new: bool) -> Result<(), limora_git::Error> {
        match self {
            Self::Stage => changes::stage_all(dir),
            Self::Stash => changes::stash(dir),
            Self::Push => changes::push(dir),
            Self::Discard => changes::discard(dir, keep_new),
        }
    }

    fn running(self) -> &'static str {
        match self {
            Self::Stage => "Staging…",
            Self::Stash => "Stashing…",
            Self::Push => "Pushing…",
            Self::Discard => "Discarding…",
        }
    }
}

pub(crate) struct ChangesMenu {
    dir: PathBuf,
    focus: FocusHandle,
    confirm: bool,
    keep_new: bool,
    error: Option<String>,
}

fn summary(git: &SpaceGit) -> Div {
    let counts = (git.files > 0).then(|| {
        [
            (format!("+{}", git.added), Tone::Ok.solid()),
            (format!("−{}", git.removed), Tone::Danger.solid()),
        ]
        .map(|(text, tint)| div().text_color(tint).child(text))
    });
    let title = match git.files {
        0 => "No uncommitted changes".to_owned(),
        1 => "1 file changed".to_owned(),
        n => format!("{n} files changed"),
    };
    div()
        .px(zpx(space::S12))
        .py(zpx(space::S10))
        .flex()
        .items_center()
        .gap(zpx(space::S10))
        .rounded(zpx(radius::LG))
        .bg(token::menu_card())
        .font_family(theme::MONO)
        .text_size(zpx(size::META))
        .child(div().flex_1().text_color(token::text()).child(title))
        .children(counts.into_iter().flatten())
}

impl Shell {
    pub(super) fn changes_item(&self, marks: Div, cx: &mut Context<Self>) -> impl IntoElement {
        status_chip("git-changes", self.changes_menu.is_some())
            .relative()
            .child(measure(&self.changes_at))
            .child(marks)
            .on_click(cx.listener(|this, _, window, cx| {
                let open = this.changes_menu.is_none();
                this.close_status_menus();
                if open {
                    this.open_changes_menu(window, cx);
                }
                cx.notify();
            }))
    }

    fn open_changes_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dir) = self.cwd() else {
            return;
        };
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        self.changes_menu = Some(ChangesMenu {
            dir,
            focus,
            confirm: false,
            keep_new: false,
            error: None,
        });
    }

    fn close_changes_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.changes_menu = None;
        self.focus_pane(window, cx);
        cx.notify();
    }

    fn run_change(&mut self, action: ChangeAction, window: &mut Window, cx: &mut Context<Self>) {
        if self.changes_running.is_some() {
            return;
        }
        let Some(open) = self.changes_menu.as_mut() else {
            return;
        };
        let (dir, keep_new, menu) = (open.dir.clone(), open.keep_new, open.focus.clone());
        open.error = None;
        self.changes_running = Some(action);
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let done = cx
                .background_executor()
                .spawn(async move { action.run(&dir, keep_new) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.changes_running = None;
                let open = this.changes_menu.as_mut().filter(|open| open.focus == menu);
                match (done, open) {
                    (Ok(()), Some(_)) => this.close_changes_menu(window, cx),
                    (Err(error), Some(open)) => open.error = Some(error.to_string()),
                    (_, None) => {}
                }
                this.read_soon(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn changes_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = self.changes_menu.as_mut() else {
            return;
        };
        if event.keystroke.key != "escape" {
            return;
        }
        if open.confirm {
            open.confirm = false;
            cx.notify();
        } else {
            self.close_changes_menu(window, cx);
        }
        cx.stop_propagation();
    }

    fn view_changes(&mut self, panel: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.changes_menu = None;
        if panel {
            self.files = true;
            self.files_view = FilesView::Changes;
            self.refresh(cx);
            self.focus_pane(window, cx);
        } else {
            self.open_diff(Source::Uncommitted, None, window, cx);
        }
        cx.notify();
    }

    pub(crate) fn changes_menu_popup(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let open = self.changes_menu.as_ref()?;
        let git = self.snapshot.cwd_git.clone().unwrap_or_default();
        let keys = cx.listener(|this, event, window, cx| this.changes_key(event, window, cx));
        let popup = menu("changes-menu", MENU_WIDTH)
            .font_family(theme::SANS)
            .track_focus(&open.focus)
            .on_key_down(keys);
        let popup = if open.confirm {
            popup.label(self.discard_confirm(open, &git, cx))
        } else {
            self.change_actions(popup.label(summary(&git)), &git, cx)
        };
        let error = open.error.clone();
        let popup = popup.when_some(error, |menu, error| menu.label(error_note(error)));
        Some(chip_above(&self.changes_at, popup, MENU_WIDTH, window))
    }

    fn change_label(&self, action: ChangeAction, text: &str) -> String {
        match self.changes_running {
            Some(running) if running == action => running.running().to_owned(),
            _ => text.to_owned(),
        }
    }

    fn change_actions(&self, popup: Menu, git: &SpaceGit, cx: &mut Context<Self>) -> Menu {
        let changed = git.files > 0 || self.snapshot.git.changed > 0;
        let unstaged = self.snapshot.git.modified + self.snapshot.git.untracked > 0;
        let push = match git.ahead {
            1 => "Push 1 commit".to_owned(),
            n => format!("Push {n} commits"),
        };
        let actions = [
            (
                unstaged,
                "changes-stage",
                icon::PLUS,
                ChangeAction::Stage,
                "Stage all",
            ),
            (
                changed,
                "changes-stash",
                icon::STASH,
                ChangeAction::Stash,
                "Stash changes",
            ),
            (
                git.ahead > 0,
                "changes-push",
                icon::ARROW_UP,
                ChangeAction::Push,
                &push,
            ),
        ];
        let items = actions
            .into_iter()
            .filter(|(shown, ..)| *shown)
            .map(|(_, id, glyph, action, text)| {
                menu_item(id, glyph, self.change_label(action, text), false).on_click(
                    cx.listener(move |this, _, window, cx| this.run_change(action, window, cx)),
                )
            })
            .collect::<Vec<_>>();
        let view = |id: &'static str, glyph: &'static str, text: &'static str, panel: bool| {
            menu_item(id, glyph, text, false).on_click(
                cx.listener(move |this, _, window, cx| this.view_changes(panel, window, cx)),
            )
        };
        popup
            .child(view("changes-view", icon::SHOW, "View all changes", false))
            .child(view(
                "changes-panel",
                icon::SIDEBAR,
                "Show in Changes panel",
                true,
            ))
            .child(menu_separator())
            .children(items)
            .child(menu_separator())
            .when(changed, |menu| {
                menu.child(
                    menu_item("changes-discard", icon::TRASH, "Discard all changes…", true)
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(open) = this.changes_menu.as_mut() {
                                open.confirm = true;
                                open.error = None;
                            }
                            cx.notify();
                        })),
                )
            })
    }

    fn discard_confirm(&self, open: &ChangesMenu, git: &SpaceGit, cx: &mut Context<Self>) -> Div {
        let title = match git.files {
            1 => "Discard 1 changed file?".to_owned(),
            n => format!("Discard all {n} changed files?"),
        };
        let keep_new = open.keep_new;
        let running = self.changes_running == Some(ChangeAction::Discard);
        div()
            .flex()
            .flex_col()
            .gap(zpx(space::S6))
            .child(
                div()
                    .p(zpx(space::S12))
                    .flex()
                    .flex_col()
                    .gap(zpx(space::S10))
                    .rounded(zpx(radius::LG))
                    .bg(token::menu_card())
                    .child(div().text_size(zpx(size::SMALL)).text_color(token::text()).child(title))
                    .child(
                        div()
                            .text_size(zpx(size::META))
                            .text_color(token::text_secondary())
                            .whitespace_normal()
                            .child(if keep_new {
                                "Edits go back to the last commit. New files stay, unstaged. This can't be undone."
                            } else {
                                "Edits go back to the last commit and new files are deleted. Ignored files stay. This can't be undone."
                            }),
                    )
                    .child(self.keep_new_row(keep_new, cx)),
            )
            .child(
                div()
                    .flex()
                    .gap(zpx(space::S6))
                    .child(
                        modal_button("changes-cancel", "Cancel", None)
                            .flex_1()
                            .justify_center()
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(open) = this.changes_menu.as_mut() {
                                    open.confirm = false;
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        modal_button(
                            "changes-discard-confirm",
                            if running { "Discarding…" } else { "Discard" },
                            Some(Tone::Danger),
                        )
                        .flex_1()
                        .justify_center()
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.run_change(ChangeAction::Discard, window, cx)
                        })),
                    ),
            )
    }

    fn keep_new_row(&self, keep_new: bool, cx: &mut Context<Self>) -> Div {
        let shell = cx.entity().downgrade();
        div()
            .flex()
            .items_center()
            .gap(zpx(space::S10))
            .text_size(zpx(size::META))
            .text_color(token::text_secondary())
            .child(switch("changes-keep-new", keep_new, move |_, _, cx| {
                let _ = shell.update(cx, |this, cx| {
                    if let Some(open) = this.changes_menu.as_mut() {
                        open.keep_new = !open.keep_new;
                    }
                    cx.notify();
                });
            }))
            .child("Keep new files")
    }
}
