//! The "Add a space" dialog: pick a folder and it becomes a space.
use crate::desktop::{
    platform::folders,
    shell::{Dialog, Shell},
    spaces,
    ui::{
        components::{
            glyph, icon_button, key_hint, label, line, meta, modal_backdrop, modal_panel,
            modal_title, zpx,
        },
        theme::{icon, radius, size, space, token},
    },
};
use gpui::{
    Context, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div,
};
use std::path::PathBuf;

const WIDTH: f32 = 520.;

impl Shell {
    pub(crate) fn show_add_space(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_dialog(Dialog::AddSpace, window, cx);
    }

    pub(crate) fn show_dialog(
        &mut self,
        dialog: Dialog,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if dialog == Dialog::Settings {
            self.reset_settings_ui(window, cx);
            self.look_for_agents(cx);
            self.look_for_tools(cx);
            self.look_for_restore(cx);
            self.look_for_core(cx);
        }
        self.dialog = Some(dialog);
        self.launcher = false;
        self.space_menu = None;
        self.help_menu = false;
        if self.dialog == Some(Dialog::Settings) {
            // Typing searches straight away.
            let query = self.settings_ui.query.read(cx).focus_handle();
            window.focus(&query, cx);
        } else {
            window.focus(&self.dialog_focus, cx);
        }
        cx.notify();
    }

    /// Close the dialog and give keys back to the terminal, or the chrome.
    pub(crate) fn close_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dialog = None;
        self.settings_ui.note = None;
        self.focus_pane(window, cx);
        cx.notify();
    }

    /// The system folder picker; the chosen folder becomes the focused space.
    fn browse_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_dialog(window, cx);
        let start = self.settings.folder("general.default_folder");
        let picked = folders::pick(start, "Add space", window, cx);
        let root = self.root.clone();
        cx.spawn_in(window, async move |this, cx| {
            let folder = match picked.await {
                Ok(folder) => folder,
                Err(error) => {
                    let _ = this.update(cx, |this, cx| {
                        this.error = Some(format!("Folder picker unavailable: {error:#}"));
                        cx.notify();
                    });
                    None
                }
            };
            let Some(folder) = folder else {
                return;
            };
            let added = cx
                .background_executor()
                .spawn(async move { spaces::add(&root, &folder) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| match added {
                Ok(path) => this.enter_space(path, window, cx),
                Err(error) => {
                    this.error = Some(format!("Add space failed: {error:#}"));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn add_space_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event.keystroke.key.as_str() {
            "escape" => self.close_dialog(window, cx),
            "enter" => self.browse_folder(window, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    /// A dialog's title row with its close button.
    pub(crate) fn dialog_header(
        &self,
        title: impl Into<SharedString>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .flex()
            .items_center()
            .gap(zpx(space::S12))
            .child(modal_title(title))
            .child(
                icon_button("dialog-close", icon::CLOSE)
                    .on_click(cx.listener(|this, _, window, cx| this.close_dialog(window, cx))),
            )
    }

    /// The open dialog over the whole window, or nothing.
    pub(crate) fn dialog(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let panel = match self.dialog.as_ref()? {
            Dialog::AddSpace => self.add_space_dialog(cx).into_any_element(),
            Dialog::NewProject => self.new_project_dialog(cx).into_any_element(),
            Dialog::Clone => self.clone_dialog(cx),
            Dialog::RemoveSpace(path) => self.remove_space_dialog(path, cx).into_any_element(),
            Dialog::Settings => self.settings_window(cx).into_any_element(),
            Dialog::EditSpace(_) => self.edit_space_dialog(cx).into_any_element(),
            Dialog::Unsaved(files, _) => self.unsaved_dialog(files, cx).into_any_element(),
            Dialog::Running(programs, _) => self.running_dialog(programs, cx).into_any_element(),
            Dialog::NewWorktree => self.new_worktree_dialog(cx).into_any_element(),
            Dialog::RemoveWorktree => self.remove_worktree_dialog(cx).into_any_element(),
            Dialog::DeleteFile(path) => self.delete_file_dialog(path, cx).into_any_element(),
            Dialog::Git(ask) => self.git_dialog(ask, cx).into_any_element(),
            Dialog::Pull(ask) => self.pull_dialog(ask, cx),
        };
        Some(
            modal_backdrop("dialog-backdrop")
                .on_click(cx.listener(|this, _, window, cx| this.close_dialog(window, cx)))
                .child(panel),
        )
    }

    fn add_space_dialog(&self, cx: &mut Context<Self>) -> impl IntoElement {
        modal_panel("add-space", WIDTH)
            .track_focus(&self.dialog_focus)
            .on_key_down(cx.listener(Self::add_space_key))
            .child(self.dialog_header("Add a space", cx))
            .child(
                div()
                    .text_size(zpx(size::SMALL))
                    .text_color(token::text_muted())
                    .child("A space is a folder. New tabs in it start there."),
            )
            .child(
                option(
                    "add-browse",
                    icon::FOLDER,
                    "Browse folder",
                    "A project, a git repo, or any folder",
                )
                .bg(token::raised())
                .border_color(token::border())
                .child(key_hint("Enter"))
                .on_click(cx.listener(|this, _, window, cx| this.browse_folder(window, cx))),
            )
            .child(label("OTHER WAYS TO ADD").mt(zpx(space::S4)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(zpx(space::S4))
                    .child(
                        option(
                            "add-clone",
                            icon::BRANCH,
                            "Clone from URL",
                            "From GitHub, or any git server",
                        )
                        .on_click(cx.listener(|this, _, window, cx| this.show_clone(window, cx))),
                    )
                    .child(
                        option(
                            "add-new",
                            icon::PLUS,
                            "Create new project",
                            "Start from an empty folder",
                        )
                        .on_click(
                            cx.listener(|this, _, window, cx| this.show_new_project(window, cx)),
                        ),
                    ),
            )
    }

    /// Focus a space: its live tab, or its empty pane when nothing runs there.
    pub(crate) fn enter_space(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.leave_for(&path);
        // The pane last focused there, else the space's last tab, else its
        // newest running session not closed.
        let last = self.space_focus.get(&path).map(String::as_str);
        let tab = crate::desktop::shell::handoff::pick(&path, last, &self.tabs, |_| true);
        let pick = tab.or_else(|| {
            self.snapshot
                .spaces
                .iter()
                .find(|space| space.path == path)
                .and_then(|space| {
                    space.sessions.iter().rev().find(|s| {
                        s.state != crate::desktop::workspace::State::Ended
                            && !self.closed.contains(&s.selector)
                    })
                })
                .map(|s| s.selector.clone())
        });
        self.space_path = Some(path);
        match pick {
            Some(selector) => self.open(selector, window, cx),
            None => {
                self.show_empty(window, cx);
                self.refresh(cx);
                cx.notify();
            }
        }
    }
}

/// A row in the dialog: an icon tile, a name, and a line under it.
fn option(
    id: &'static str,
    glyph_icon: &'static str,
    name: &'static str,
    hint: &'static str,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .px(zpx(space::S14))
        .py(zpx(space::S12))
        .flex()
        .items_center()
        .gap(zpx(space::S14))
        .rounded(zpx(radius::LG))
        .border(line())
        .border_color(token::border().opacity(0.))
        .cursor_pointer()
        .hover(|row| row.bg(token::hover()))
        .child(
            div()
                .size(zpx(40.))
                .flex_none()
                .rounded(zpx(radius::MD))
                .bg(token::app())
                .flex()
                .items_center()
                .justify_center()
                .child(glyph(glyph_icon, size::ICON, token::text())),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(
                    div()
                        .text_color(token::text())
                        .child(SharedString::from(name)),
                )
                .child(meta(hint)),
        )
}
