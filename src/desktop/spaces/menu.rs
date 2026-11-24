//! A space's menu (rename, copy path, remove) and the remove confirmation.
use crate::{
    desktop::{
        shell::{Dialog, Shell},
        spaces,
        ui::{
            components::{
                glyph, line, menu, menu_item, menu_separator, meta, modal_button, modal_panel, zpx,
            },
            paths,
            theme::{
                self, icon, radius, size, space,
                token::{self, Tone},
            },
        },
        workspace::State,
    },
    worker::protocol::{self, Request},
};
use gpui::{
    ClipboardItem, Context, InteractiveElement, IntoElement, KeyDownEvent, ParentElement,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
};
use std::path::{Path, PathBuf};

const MENU_WIDTH: f32 = 264.;
const DIALOG_WIDTH: f32 = 460.;

impl Shell {
    /// Open `path`'s menu, or close it when it is already open.
    pub(crate) fn toggle_space_menu(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.space_menu = (self.space_menu.as_ref() != Some(&path)).then_some(path);
        self.menu_point = None;
        self.launcher = false;
        cx.notify();
    }

    pub(crate) fn space_menu_popup(&self, path: &Path, cx: &mut Context<Self>) -> impl IntoElement {
        let rename = path.to_path_buf();
        let copy = path.to_path_buf();
        let reveal = path.to_path_buf();
        let remove = path.to_path_buf();
        let (up, down) = (path.to_path_buf(), path.to_path_buf());
        let index = self.snapshot.spaces.iter().position(|s| s.path == path);
        let last = self.snapshot.spaces.len().saturating_sub(1);
        let can_up = index.is_some_and(|index| index > 0);
        let can_down = index.is_some_and(|index| index < last);
        let hidden = index
            .and_then(|index| self.snapshot.spaces.get(index))
            .map_or(0, crate::desktop::sidebar::hidden_count);
        let unhide = path.to_path_buf();
        let git = index
            .and_then(|index| self.snapshot.spaces.get(index))
            .is_some_and(|space| space.common.is_some());
        let branch_off = path.to_path_buf();
        menu("space-menu", MENU_WIDTH)
            .child(
                menu_item("space-edit", icon::PENCIL, "Edit", false).on_click(cx.listener(
                    move |this, _, window, cx| this.start_space_edit(rename.clone(), window, cx),
                )),
            )
            .child(
                menu_item("space-copy", icon::COPY, "Copy path", false).on_click(cx.listener(
                    move |this, _, _, cx| {
                        let text = copy.display().to_string();
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                        this.space_menu = None;
                        cx.notify();
                    },
                )),
            )
            .child(
                menu_item("space-open", icon::REVEAL, "Open in file manager", false).on_click(
                    cx.listener(move |this, _, _, cx| {
                        cx.open_with_system(&reveal);
                        this.space_menu = None;
                        cx.notify();
                    }),
                ),
            )
            .when(git, |menu| {
                menu.child(
                    menu_item("space-worktree", icon::BRANCH, "New worktree…", false).on_click(
                        cx.listener(move |this, _, window, cx| {
                            this.show_new_worktree(branch_off.clone(), window, cx)
                        }),
                    ),
                )
            })
            .when(hidden > 0, |menu| {
                let label = format!("Show hidden worktrees ({hidden})");
                menu.child(
                    menu_item("space-unhide", icon::SHOW, label, false).on_click(cx.listener(
                        move |this, _, _, cx| this.show_hidden_worktrees(unhide.clone(), cx),
                    )),
                )
            })
            .when(can_up || can_down, |menu| menu.child(menu_separator()))
            .when(can_up, |menu| {
                menu.child(
                    menu_item("space-up", icon::ARROW_UP, "Move up", false).on_click(
                        cx.listener(move |this, _, _, cx| this.nudge_space(up.clone(), false, cx)),
                    ),
                )
            })
            .when(can_down, |menu| {
                menu.child(
                    menu_item("space-down", icon::ARROW_DOWN, "Move down", false).on_click(
                        cx.listener(move |this, _, _, cx| this.nudge_space(down.clone(), true, cx)),
                    ),
                )
            })
            .child(menu_separator())
            .child(
                menu_item("space-remove", icon::TRASH, "Remove space…", true).on_click(
                    cx.listener(move |this, _, window, cx| {
                        this.show_dialog(Dialog::RemoveSpace(remove.clone()), window, cx)
                    }),
                ),
            )
    }

    /// Live sessions in the space at `path`, which removing it ends.
    fn live_in(&self, path: &Path) -> Vec<String> {
        self.snapshot
            .spaces
            .iter()
            .filter(|space| space.path == path)
            .flat_map(|space| &space.sessions)
            .filter(|session| session.state == State::Live)
            .map(|session| session.selector.clone())
            .collect()
    }

    pub(crate) fn remove_space_dialog(
        &self,
        path: &Path,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let name = self
            .snapshot
            .spaces
            .iter()
            .find(|space| space.path == path)
            .map(|space| space.name.clone())
            .unwrap_or_default();
        let live = self.live_in(path).len();
        let target = path.to_path_buf();
        modal_panel("remove-space", DIALOG_WIDTH)
            .track_focus(&self.dialog_focus)
            .on_key_down(cx.listener(Self::remove_space_key))
            .child(self.dialog_header(format!("Remove “{name}”?"), cx))
            .child(
                div()
                    .px(zpx(space::S12))
                    .py(zpx(space::S10))
                    .flex()
                    .items_center()
                    .gap(zpx(space::S10))
                    .rounded(zpx(radius::MD))
                    .bg(token::raised())
                    .border(line())
                    .border_color(token::border())
                    .child(glyph(icon::FOLDER, size::ICON_SMALL, token::text_muted()))
                    .child(meta(paths::tilde(path)).min_w_0().truncate()),
            )
            .child(
                div()
                    .text_size(zpx(size::SMALL))
                    .text_color(token::text_muted())
                    .child("The folder and its files stay on disk; only the space is removed."),
            )
            .when(live > 0, |dialog| {
                let sessions = if live == 1 { "session" } else { "sessions" };
                dialog.child(
                    div()
                        .px(zpx(space::S12))
                        .py(zpx(space::S8))
                        .flex()
                        .items_center()
                        .gap(zpx(space::S10))
                        .rounded(zpx(radius::MD))
                        .bg(Tone::Danger.tint())
                        .text_size(zpx(size::SMALL))
                        .text_color(Tone::Danger.solid())
                        .child(glyph(
                            icon::TERMINAL,
                            size::ICON_SMALL,
                            Tone::Danger.solid(),
                        ))
                        .child(format!("{live} running {sessions} in it will be ended.")),
                )
            })
            .child(
                div()
                    .mt(zpx(space::S4))
                    .flex()
                    .justify_end()
                    .gap(zpx(space::S8))
                    .child(
                        modal_button("remove-cancel", "Cancel", None).on_click(
                            cx.listener(|this, _, window, cx| this.close_dialog(window, cx)),
                        ),
                    )
                    .child(
                        modal_button(
                            "remove-confirm",
                            "Remove space",
                            Some(theme::token::Tone::Danger),
                        )
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.remove_space(target.clone(), window, cx)
                            },
                        )),
                    ),
            )
    }

    fn remove_space_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event.keystroke.key.as_str() {
            "escape" => self.close_dialog(window, cx),
            "enter" => {
                if let Some(Dialog::RemoveSpace(path)) = self.dialog.clone() {
                    self.remove_space(path, window, cx);
                }
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    /// Forget the space and end its running sessions. Focus moves to the next
    /// space, or the previous one, or the empty pane.
    fn remove_space(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.close_dialog(window, cx);
        let live = self.live_in(&path);
        let index = self.snapshot.spaces.iter().position(|s| s.path == path);
        let focused = self.current_space().is_some_and(|space| space.path == path);
        let gone: Vec<String> = index
            .map(|index| &self.snapshot.spaces[index].sessions)
            .into_iter()
            .flatten()
            .map(|session| session.selector.clone())
            .collect();
        if let Some(index) = index {
            self.snapshot.spaces.remove(index);
        }
        if focused {
            let next = index.and_then(|index| {
                let spaces = &self.snapshot.spaces;
                spaces
                    .get(index)
                    .or_else(|| spaces.get(index.checked_sub(1)?))
            });
            match next.map(|space| space.path.clone()) {
                Some(next) => self.enter_space(next, window, cx),
                None => {
                    self.space_path = None;
                    self.show_empty(window, cx);
                }
            }
        }
        for selector in &gone {
            self.forget(selector);
        }
        // A refresh before the removal lands must not tab them again.
        self.closed.extend(gone.iter().cloned());
        let root = self.root.clone();
        cx.spawn(async move |this, cx| {
            let failed = cx
                .background_executor()
                .spawn(async move {
                    // The removal record must exist before sessions end, or a
                    // refresh in between re-adds the space.
                    if let Err(error) = spaces::remove(&root, &path) {
                        return Some(format!("Remove space failed: {error:#}"));
                    }
                    let mut failed = None;
                    for selector in &live {
                        if let Err(error) =
                            protocol::request(&root.join(selector), Request::Terminate)
                        {
                            failed = Some(format!("Ending a session failed: {error:#}"));
                        }
                    }
                    failed
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if failed.is_some() {
                    this.error = failed;
                }
                this.refresh(cx);
            });
        })
        .detach();
        cx.notify();
    }
}
