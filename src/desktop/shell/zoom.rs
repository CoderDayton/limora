//! Keys outside the terminal: UI zoom, and the pane shortcuts while no tab
//! is open. Inside the terminal the same zoom keys arrive as pane commands.
use super::Shell;
use crate::desktop::{
    settings,
    terminal::{
        PaneCommand,
        input::{close_pane, cycle_pane, pane_command, zoom_command},
    },
    ui::theme::zoom,
};
use gpui::{Context, KeyDownEvent, Window, px};

impl Shell {
    /// Ctrl+= / Ctrl+- / Ctrl+0 outside the terminal, which handles them
    /// itself while focused.
    pub(crate) fn zoom_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let keystroke = &event.keystroke;
        // The terminal can let keys bubble (e.g. during IME composition).
        if !keystroke.modifiers.control
            || keystroke.modifiers.alt
            || self.terminal_focused(window, cx)
        {
            return;
        }
        let shifted = || {
            keystroke
                .modifiers
                .shift
                .then(|| pane_command(&keystroke.key))
                .flatten()
        };
        let command = close_pane(keystroke, cx)
            .or_else(|| cycle_pane(keystroke))
            .or_else(shifted);
        // Ctrl+Shift+= (Ctrl++) still zooms below.
        // Not under a dialog, which would stay open behind a new tab.
        if self.dialog.is_none()
            && let Some(command) = command
        {
            self.command(command, window, cx);
            cx.stop_propagation();
            return;
        }
        let Some(command) = zoom_command(keystroke) else {
            return;
        };
        self.command(command, window, cx);
        cx.stop_propagation();
    }

    /// Zoom the window and every terminal in it.
    pub(crate) fn zoom(
        &mut self,
        command: PaneCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let zoom = match command {
            PaneCommand::ZoomIn => Some(self.settings.ui_zoom() + zoom::STEP),
            PaneCommand::ZoomOut => Some(self.settings.ui_zoom() - zoom::STEP),
            // Back to the screen's default.
            _ => None,
        };
        self.set_zoom(zoom, window, cx);
    }

    /// Zoom only the terminal text, a point at a time, or back to its
    /// default; the chrome stays as it is.
    pub(crate) fn zoom_terminal(
        &mut self,
        step: Option<i8>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let before = self.settings.clone();
        self.settings.step_terminal_font(step.map(f32::from));
        if self.settings != before {
            self.apply_fonts(window, cx);
        }
    }

    fn set_zoom(&mut self, value: Option<f32>, window: &mut Window, cx: &mut Context<Self>) {
        let before = self.settings.clone();
        self.settings.set_ui_zoom(value);
        if self.settings == before {
            return;
        }
        window.set_rem_size(px(zoom::rem(self.settings.ui_zoom())));
        self.apply_fonts(window, cx);
    }

    /// Give every terminal and file tab the new text size, and save it.
    fn apply_fonts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Every pane, shown or not.
        for pane in self.panes.values() {
            pane.view.update(cx, |terminal, cx| {
                terminal.set_font(&self.settings, window, cx)
            });
        }
        self.restyle_files(window, cx);
        if let Err(error) = settings::save(&self.settings) {
            self.error = Some(format!("Zoom not saved: {error:#}"));
        }
        cx.notify();
    }
}
