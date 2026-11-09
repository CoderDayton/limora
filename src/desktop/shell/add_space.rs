//! The "Add a space" dialog: pick a folder and it becomes a space.
use super::{Dialog, Shell};
use crate::desktop::{
    components::{
        glyph, icon_button, key_hint, label, line, meta, modal_backdrop, modal_panel, modal_title,
        zpx,
    },
    spaces,
    theme::{self, color, icon, size},
};
use gpui::{
    Context, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, PathPromptOptions,
    SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
};
use std::path::PathBuf;

const WIDTH: f32 = 520.;

impl Shell {
    pub(super) fn show_add_space(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_dialog(Dialog::AddSpace, window, cx);
    }

    pub(super) fn show_dialog(
        &mut self,
        dialog: Dialog,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if dialog == Dialog::Settings {
            self.reset_settings_ui();
        }
        self.dialog = Some(dialog);
        self.launcher = false;
        self.space_menu = None;
        self.help_menu = false;
        window.focus(&self.dialog_focus, cx);
        cx.notify();
    }

    /// Close the dialog and give keys back to the terminal, or the chrome.
    pub(super) fn close_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dialog = None;
        match &self.terminal {
            Some(terminal) => terminal.update(cx, |terminal, cx| terminal.focus(window, cx)),
            None => window.focus(&self.chrome_focus, cx),
        }
        cx.notify();
    }

    /// The system folder picker; the chosen folder becomes the focused space.
    fn browse_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_dialog(window, cx);
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Add space".into()),
        });
        let root = self.root.clone();
        cx.spawn_in(window, async move |this, cx| {
            let folder = match picked.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                Ok(Ok(None)) | Err(_) => None,
                Ok(Err(error)) => {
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
    pub(super) fn dialog_header(
        &self,
        title: impl Into<SharedString>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .flex()
            .items_center()
            .gap(zpx(12.))
            .child(modal_title(title))
            .child(
                icon_button("dialog-close", icon::CLOSE)
                    .on_click(cx.listener(|this, _, window, cx| this.close_dialog(window, cx))),
            )
    }

    /// The open dialog over the whole window, or nothing.
    pub(super) fn dialog(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let panel = match self.dialog.as_ref()? {
            Dialog::AddSpace => self.add_space_dialog(cx).into_any_element(),
            Dialog::RemoveSpace(path) => self.remove_space_dialog(path, cx).into_any_element(),
            Dialog::Settings => self.settings_window(cx).into_any_element(),
            Dialog::Shortcuts => self.shortcuts_dialog(cx).into_any_element(),
            Dialog::EditSpace(_) => self.edit_space_dialog(cx).into_any_element(),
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
                    .text_color(color(theme::MUTED))
                    .child("A space is a folder. New tabs in it start there."),
            )
            .child(
                option(
                    "add-browse",
                    icon::FOLDER,
                    "Browse folder",
                    "A project, a git repo, or any folder",
                    true,
                )
                .bg(color(theme::RAISED))
                .border_color(color(theme::BORDER))
                .child(key_hint("Enter"))
                .on_click(cx.listener(|this, _, window, cx| this.browse_folder(window, cx))),
            )
            .child(label("OTHER WAYS TO ADD").mt(zpx(4.)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(zpx(4.))
                    .child(option(
                        "add-clone",
                        icon::BRANCH,
                        "Clone from URL",
                        "Coming soon",
                        false,
                    ))
                    .child(option(
                        "add-new",
                        icon::PLUS,
                        "Create new project",
                        "Coming soon",
                        false,
                    )),
            )
    }

    /// Focus a space: its live tab, or its empty pane when nothing runs there.
    pub(super) fn enter_space(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The space left behind stays open unless it was folded.
        if let Some(left) = self.current_space().map(|space| space.path.clone())
            && !self.folded.contains(&left)
        {
            self.unfolded.insert(left);
        }
        self.folded.remove(&path);
        self.unfolded.insert(path.clone());
        // The pane last focused there, else the space's last tab, else its
        // newest running session not closed.
        let last = self.space_focus.get(&path).map(String::as_str);
        let tab = super::handoff::pick(&path, last, &self.tabs, |_| true);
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
    enabled: bool,
) -> gpui::Stateful<gpui::Div> {
    let tint = if enabled { theme::TEXT } else { theme::FAINT };
    div()
        .id(id)
        .px(zpx(14.))
        .py(zpx(12.))
        .flex()
        .items_center()
        .gap(zpx(14.))
        .rounded(zpx(size::CONTROL_RADIUS + 2.))
        .border(line())
        .border_color(color(theme::BORDER).opacity(0.))
        .when(enabled, |row| {
            row.cursor_pointer()
                .hover(|row| row.bg(color(theme::TEXT).opacity(0.06)))
        })
        .child(
            div()
                .size(zpx(40.))
                .flex_none()
                .rounded(zpx(size::CONTROL_RADIUS))
                .bg(color(theme::APP))
                .flex()
                .items_center()
                .justify_center()
                .child(glyph(glyph_icon, size::ICON, color(tint))),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(
                    div()
                        .text_color(color(tint))
                        .child(SharedString::from(name)),
                )
                .child(meta(hint)),
        )
}
