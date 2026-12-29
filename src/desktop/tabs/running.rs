//! Asking before closing a pane or tab ends a program that is still going:
//! an agent, or anything in front of the shell. A shell waiting at its
//! prompt closes without asking.
use crate::desktop::{
    files::tabs::Closing,
    shell::{Dialog, Shell},
    ui::{
        components::{modal_row, zpx},
        theme::{icon, space, token::Tone},
    },
    workspace::{self, Session, State},
};
use gpui::{App, Context, IntoElement, ParentElement, Styled, Window};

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
            Closing::Float(tabs) => tabs.clone(),
            Closing::Window => Vec::new(),
        }
    }

    /// The live sessions quitting leaves, each named by what it runs.
    fn live_sessions(&self, cx: &App) -> Vec<String> {
        self.snapshot
            .spaces
            .iter()
            .chain([&self.snapshot.floating])
            .flat_map(|space| &space.sessions)
            .filter(|session| session.state == State::Live)
            .map(|session| {
                self.busy(session, cx)
                    .unwrap_or_else(|| session.program.clone())
            })
            .collect()
    }

    /// Ask first when closing would stop a running program, or quitting
    /// would end live sessions, as Safety says; true when it asked.
    pub(crate) fn ask_running(
        &mut self,
        closing: Closing,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let running = match &closing {
            // Kept sessions outlive the window; quitting loses nothing.
            Closing::Window
                if self.settings.flag("general.confirm_quit")
                    && !self.settings.flag("advanced.keep_sessions") =>
            {
                self.live_sessions(cx)
            }
            Closing::Pane(_) | Closing::Tabs(_) | Closing::Float(_)
                if self.settings.flag("general.confirm_close") =>
            {
                self.running_programs(&self.closing_panes(&closing), cx)
            }
            _ => Vec::new(),
        };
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
        let quitting = matches!(self.dialog, Some(Dialog::Running(_, Closing::Window)));
        let title = match programs {
            [one] => format!("“{one}” is still running"),
            many if quitting => format!("{} sessions are still running", many.len()),
            many => format!("{} programs are still running", many.len()),
        };
        let (note, end) = match quitting {
            false => (
                "Closing ends the session and stops the program.",
                "Close and stop",
            ),
            true => ("Quitting ends them and stops their programs.", "Quit"),
        };
        self.modal("running", DIALOG_WIDTH, cx)
            .title(title)
            .children(
                programs
                    .iter()
                    .map(|name| modal_row(icon::TERMINAL, name.clone()).py(zpx(space::S8))),
            )
            .note(note)
            .cancel()
            .submit(end, Tone::Danger, true, Self::end_running)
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
