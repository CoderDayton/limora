//! The core's list of commands to run again, edited through the core.
use super::controls::{band, field};
use crate::desktop::{
    shell::Shell,
    ui::{
        components::{Input, outlined_button, zpx},
        theme::{
            self, radius, size, space,
            token::{self, Tone},
        },
    },
};
use gpui::{Context, IntoElement, ParentElement, StatefulInteractiveElement, Styled, Window, div};
use limora_core::coordinator::wire::Request;

/// The new command's field, as the settings window names what is typed into.
pub(super) const NEW: &str = "restore.new";

#[derive(Default)]
pub(crate) struct RestoreUi {
    commands: Vec<String>,
    error: Option<String>,
    /// A command the core refused, to correct.
    draft: String,
}

impl Shell {
    pub(crate) fn look_for_restore(&mut self, cx: &mut Context<Self>) {
        self.settings_ui.restore = RestoreUi::default();
        self.ask_restore(Request::RestoreList, String::new(), cx);
    }

    pub(super) fn add_restore(&mut self, command: String, cx: &mut Context<Self>) {
        let command = command.trim().to_owned();
        if command.is_empty() {
            self.settings_ui.restore.draft.clear();
            self.settings_ui.restore.error = None;
            return;
        }
        let request = Request::RestoreAdd {
            command: command.clone(),
        };
        self.ask_restore(request, command, cx);
    }

    fn ask_restore(&mut self, request: Request, draft: String, cx: &mut Context<Self>) {
        let root = self.root.clone();
        cx.spawn(async move |this, cx| {
            let answer = cx
                .background_executor()
                .spawn(async move { limora_core::cli::restore_commands(&root, request) })
                .await;
            let _ = this.update(cx, |this, cx| {
                let ui = &mut this.settings_ui.restore;
                match answer {
                    Ok(commands) => {
                        *ui = RestoreUi {
                            commands,
                            ..RestoreUi::default()
                        }
                    }
                    Err(error) => {
                        ui.error = Some(format!("{error:#}"));
                        ui.draft = draft;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn edit_restore(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings_ui.open_select = None;
        self.settings_ui.recording = None;
        let draft = self.settings_ui.restore.draft.clone();
        self.edit_setting(NEW, &draft, "npm run dev".into(), window, cx);
    }

    pub(super) fn restore_list(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = &self.settings_ui.restore;
        let editing = self
            .settings_ui
            .editing
            .as_ref()
            .filter(|editing| editing.key == NEW);
        let new = match editing {
            Some(editing) => Input::new(&editing.input)
                .mono()
                .h(zpx(34.))
                .rounded(zpx(radius::MD))
                .bg(token::raised())
                .text_size(zpx(size::META))
                .into_any_element(),
            None => {
                let (text, tint) = if ui.draft.is_empty() {
                    ("Add a command".to_owned(), token::text_faint())
                } else {
                    (ui.draft.clone(), token::text())
                };
                field(NEW.into(), false)
                    .cursor_text()
                    .font_family(theme::MONO)
                    .text_size(zpx(size::META))
                    .child(div().min_w_0().truncate().text_color(tint).child(text))
                    .on_click(cx.listener(|this, _, window, cx| this.edit_restore(window, cx)))
                    .into_any_element()
            }
        };
        div()
            .flex()
            .flex_col()
            .children(ui.commands.iter().enumerate().map(|(index, command)| {
                let gone = command.clone();
                band()
                    .py(zpx(space::S12))
                    .flex()
                    .items_center()
                    .gap(zpx(space::S24))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_family(theme::MONO)
                            .text_color(token::text())
                            .child(command.clone()),
                    )
                    .child(
                        outlined_button(("restore-remove", index))
                            .h(zpx(32.))
                            .px(zpx(space::S14))
                            .child("Remove")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let request = Request::RestoreRemove {
                                    command: gone.clone(),
                                };
                                this.ask_restore(request, String::new(), cx);
                            })),
                    )
            }))
            .child(
                band()
                    .py(zpx(space::S12))
                    .flex()
                    .flex_col()
                    .gap(zpx(space::S8))
                    .child(new)
                    .children(ui.error.clone().map(|error| {
                        div()
                            .text_size(zpx(size::META))
                            .text_color(Tone::Danger.solid())
                            .child(error)
                    })),
            )
    }
}
