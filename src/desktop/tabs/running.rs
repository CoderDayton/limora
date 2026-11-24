//! Asking before closing a pane or tab ends a program that is still going:
//! an agent, or anything in front of the shell. A shell waiting at its
//! prompt closes without asking.
use crate::desktop::{
    files::tabs::Closing,
    shell::{Dialog, Shell},
    ui::{
        components::{glyph, line, meta, modal_button, modal_panel, zpx},
        theme::{self, icon, radius, size, space, token},
    },
    workspace::{self, Session, State},
};
use gpui::{
    App, Context, InteractiveElement, IntoElement, KeyDownEvent, ParentElement,
    StatefulInteractiveElement, Styled, Window, div,
};

const DIALOG_WIDTH: f32 = 460.;

/// The program a live session is busy with, if it is. `foreground` is what
/// is in front on its terminal right now.
pub(crate) fn busy_with(shell: bool, program: &str, foreground: Option<&str>) -> Option<String> {
    match (shell, foreground) {
        (true, Some(front)) if front != program => Some(front.to_owned()),
        (true, _) => None,
        // A program run through a shell is running for as long as it lives.
        (false, front) => Some(front.unwrap_or(program).to_owned()),
    }
}

impl Shell {
    /// The programs among `panes` that closing would stop.
    fn running_programs(&self, panes: &[String], cx: &App) -> Vec<String> {
        panes
            .iter()
            .filter_map(|pane| self.snapshot.session(pane).map(|(_, session)| session))
            .filter(|session| session.state == State::Live)
            .filter_map(|session| self.busy(session, cx))
            .collect()
    }

    fn busy(&self, session: &Session, cx: &App) -> Option<String> {
        let front = session.pid.and_then(workspace::foreground);
        if self.agent(session, cx).is_some() {
            return Some(
                front
                    .or_else(|| session.foreground.clone())
                    .unwrap_or_else(|| session.program.clone()),
            );
        }
        busy_with(session.is_shell(), &session.program, front.as_deref())
    }

    /// The panes `closing` ends sessions in.
    fn closing_panes(&self, closing: &Closing) -> Vec<String> {
        match closing {
            Closing::Pane(pane) => vec![pane.clone()],
            Closing::Tabs(ids) => self
                .tabs
                .iter()
                .filter(|tab| ids.contains(&tab.id))
                .flat_map(|tab| tab.panes().into_iter().map(str::to_owned))
                .collect(),
            Closing::Window => Vec::new(),
        }
    }

    /// Ask first when closing would stop a running program; true when it
    /// asked.
    pub(crate) fn ask_running(
        &mut self,
        closing: Closing,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let running = self.running_programs(&self.closing_panes(&closing), cx);
        if running.is_empty() {
            return false;
        }
        self.show_dialog(Dialog::Running(running, closing), window, cx);
        true
    }

    fn end_running(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Dialog::Running(_, closing)) = self.dialog.clone() else {
            return;
        };
        self.close_dialog(window, cx);
        self.perform_close(closing, window, cx);
    }

    pub(crate) fn running_dialog(
        &self,
        programs: &[String],
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let title = match programs {
            [one] => format!("“{one}” is still running"),
            many => format!("{} programs are still running", many.len()),
        };
        modal_panel("running", DIALOG_WIDTH)
            .track_focus(&self.dialog_focus)
            .on_key_down(cx.listener(Self::running_key))
            .child(self.dialog_header(title, cx))
            .children(programs.iter().map(|name| {
                div()
                    .px(zpx(space::S12))
                    .py(zpx(space::S8))
                    .flex()
                    .items_center()
                    .gap(zpx(space::S10))
                    .rounded(zpx(radius::MD))
                    .bg(token::raised())
                    .border(line())
                    .border_color(token::border())
                    .child(glyph(icon::TERMINAL, size::ICON_SMALL, token::text_muted()))
                    .child(meta(name.clone()).min_w_0().truncate())
            }))
            .child(
                div()
                    .text_size(zpx(size::SMALL))
                    .text_color(token::text_muted())
                    .child("Closing ends the session and stops the program."),
            )
            .child(
                div()
                    .mt(zpx(space::S4))
                    .flex()
                    .justify_end()
                    .gap(zpx(space::S8))
                    .child(
                        modal_button("running-cancel", "Cancel", None).on_click(
                            cx.listener(|this, _, window, cx| this.close_dialog(window, cx)),
                        ),
                    )
                    .child(
                        modal_button(
                            "running-end",
                            "Close and stop",
                            Some(theme::token::Tone::Danger),
                        )
                        .on_click(cx.listener(|this, _, window, cx| this.end_running(window, cx))),
                    ),
            )
    }

    fn running_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event.keystroke.key.as_str() {
            "escape" => self.close_dialog(window, cx),
            "enter" => self.end_running(window, cx),
            _ => return,
        }
        cx.stop_propagation();
    }
}

#[cfg(test)]
mod tests {
    use super::busy_with;

    #[test]
    fn a_shell_at_its_prompt_is_idle_and_a_program_in_front_is_busy() {
        assert_eq!(busy_with(true, "zsh", Some("zsh")), None);
        assert_eq!(busy_with(true, "zsh", None), None);
        assert_eq!(busy_with(true, "zsh", Some("vim")), Some("vim".into()));
    }

    #[test]
    fn a_program_run_through_a_shell_is_busy_while_it_lives() {
        assert_eq!(
            busy_with(false, "sh", Some("claude")),
            Some("claude".into())
        );
        assert_eq!(busy_with(false, "claude", None), Some("claude".into()));
    }
}
