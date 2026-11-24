//! Which monitor the window is on, and following it as the window moves.
use super::Shell;
use crate::desktop::{platform::monitors::Probe, settings, ui::theme::zoom};
use gpui::{App, Context, Task, Window, px};
use std::time::Duration;

/// Wait for a move or resize to settle before asking the display server which
/// monitor the window is on.
const SETTLE: Duration = Duration::from_millis(150);

/// The monitor the window is on: its default size factor and a stable id for
/// remembering zoom there. Physical density decides when the monitor reports a
/// believable size; otherwise Wayland falls back to logical height, and X11
/// (where GPUI joins all monitors into one screen) to 100%.
pub(crate) fn screen(monitors: &mut Probe, window: &Window, cx: &App) -> (f32, Option<String>) {
    let scale = window.scale_factor();
    if let Some(monitor) = monitors.monitor(window, cx) {
        let internal = ["eDP", "LVDS", "DSI"]
            .iter()
            .any(|prefix| monitor.name.starts_with(prefix));
        if let Some(factor) =
            settings::density_factor(monitor.pixels, monitor.millimetres, scale, internal)
        {
            return (factor, Some(monitor.name));
        }
    }
    let Some(display) = window.display(cx) else {
        return (1., None);
    };
    let id = display.uuid().ok().map(|uuid| uuid.to_string());
    // `guess_compositor` exists only on Linux and FreeBSD.
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    let wayland = gpui::guess_compositor() == "Wayland";
    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    let wayland = false;
    if !wayland {
        return (1., id);
    }
    let height = display.bounds().size.height.into();
    (settings::screen_factor(height, scale), id)
}

impl Shell {
    /// Bounds events stream in during a drag or resize; check once they stop.
    /// A new GPUI display (such as Wayland's first one after showing) applies
    /// at once so the window does not open at the wrong size.
    pub(crate) fn settle_screen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if window.display(cx).map(|display| display.id()) != self.display_seen {
            self.screen_check = Task::ready(());
            self.follow_screen(window, cx);
            return;
        }
        self.screen_check = cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(SETTLE).await;
            // Fails only when the window has closed.
            let _ = this.update_in(cx, |this, window, cx| this.follow_screen(window, cx));
        });
    }

    /// Wayland names the window's monitor only after it is shown, and the window
    /// can move between monitors; unset sizes follow.
    pub(crate) fn follow_screen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.display_seen = window.display(cx).map(|display| display.id());
        let (factor, display) = screen(&mut self.monitors, window, cx);
        let settings = self.settings.clone().on_screen(factor, display);
        if settings == self.settings {
            return;
        }
        window.set_rem_size(px(zoom::rem(settings.ui_zoom())));
        for pane in self.panes.values() {
            pane.view
                .update(cx, |terminal, cx| terminal.set_font(&settings, window, cx));
        }
        self.settings = settings;
        self.restyle_files(window, cx);
        cx.notify();
    }
}
