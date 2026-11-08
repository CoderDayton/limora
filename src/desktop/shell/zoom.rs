//! Keys outside the terminal: UI zoom, and the pane shortcuts while no tab
//! is open.
use super::Shell;
use crate::desktop::{PaneCommand, settings, theme::zoom};
use gpui::{Context, KeyDownEvent, Window, px};

impl Shell {
    /// Ctrl+= / Ctrl+- / Ctrl+0 outside the terminal, which owns those keys.
    pub(super) fn zoom_key(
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
        let command = match keystroke.key.to_lowercase().as_str() {
            "t" => Some(PaneCommand::NewTab),
            "b" => Some(PaneCommand::ToggleSidebar),
            "e" => Some(PaneCommand::ToggleFiles),
            _ => None,
        };
        // Ctrl+Shift+= (Ctrl++) still zooms below.
        // Not under the add-space dialog, which would stay open behind a new tab.
        if keystroke.modifiers.shift
            && !self.adding
            && let Some(command) = command
        {
            self.command(command, window, cx);
            cx.stop_propagation();
            return;
        }
        let zoom = match keystroke.key.as_str() {
            "=" | "+" => Some(self.settings.ui_zoom() + zoom::STEP),
            "-" => Some(self.settings.ui_zoom() - zoom::STEP),
            // Back to the screen's default.
            "0" => None,
            _ => return,
        };
        self.set_zoom(zoom, window, cx);
        cx.stop_propagation();
    }

    fn set_zoom(&mut self, value: Option<f32>, window: &mut Window, cx: &mut Context<Self>) {
        let before = self.settings.clone();
        self.settings.set_ui_zoom(value);
        if self.settings == before {
            return;
        }
        window.set_rem_size(px(zoom::rem(self.settings.ui_zoom())));
        if let Err(error) = settings::save(&self.settings) {
            self.error = Some(format!("Zoom not saved: {error:#}"));
        }
        cx.notify();
    }
}
