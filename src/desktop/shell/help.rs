//! The sidebar's settings and help buttons, the help menu, and the settings
//! and keyboard-shortcut dialogs they open.
use super::{Dialog, Shell};
use crate::desktop::{
    PaneCommand,
    components::{icon_button, key_hint, line, menu, menu_item, menu_separator, modal_panel, zpx},
    settings,
    theme::{self, color, icon, size},
};
use gpui::{
    Context, InteractiveElement, IntoElement, KeyDownEvent, ParentElement,
    StatefulInteractiveElement, Styled, Window, div,
};

const MENU_WIDTH: f32 = 236.;
const DIALOG_WIDTH: f32 = 520.;
/// The footer row's height, which the help menu sits above.
pub(super) const FOOTER_ROW: f32 = 44.;

/// Shortcut, then what it does.
const SHORTCUTS: &[(&str, &str)] = &[
    ("Ctrl+Shift+T", "New tab"),
    ("Ctrl+Shift+D", "Split to the right"),
    ("Ctrl+Shift+S", "Split below"),
    ("Ctrl+Shift+[  ]", "Focus the previous or next pane"),
    ("Ctrl+Shift+Tab", "Previous tab"),
    ("Ctrl+Shift+L", "Tiled or scrolling layout"),
    ("Ctrl+Shift+B", "Show or hide the sidebar"),
    ("Ctrl+Shift+E", "Show or hide the files panel"),
    ("Ctrl+=  Ctrl+-", "Zoom in or out"),
    ("Ctrl+0", "Reset the zoom"),
    ("Ctrl+Shift+=  Ctrl+Shift+-", "Terminal text size"),
    ("Ctrl+Shift+0", "Terminal text back to its size"),
];

impl Shell {
    /// The row of settings and help buttons under the spaces.
    pub(super) fn sidebar_footer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .h(zpx(FOOTER_ROW))
            .flex_none()
            .px(zpx(10.))
            .flex()
            .items_center()
            .gap(zpx(2.))
            .border_t(line())
            .border_color(color(theme::BORDER))
            .child(
                icon_button("open-settings", icon::SETTINGS)
                    .tooltip("Settings")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.show_dialog(Dialog::Settings, window, cx)
                    })),
            )
            .child(
                icon_button("open-help", icon::HELP)
                    .tooltip("Help")
                    .toggled(self.help_menu)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.help_menu = !this.help_menu;
                        this.space_menu = None;
                        this.launcher = false;
                        cx.notify();
                    })),
            )
    }

    pub(super) fn help_popup(&self, cx: &mut Context<Self>) -> impl IntoElement {
        menu("help-menu", MENU_WIDTH)
            .child(
                menu_item(
                    "help-shortcuts",
                    icon::KEYBOARD,
                    "Keyboard shortcuts",
                    false,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.show_dialog(Dialog::Shortcuts, window, cx)
                })),
            )
            .child(
                menu_item(
                    "help-settings-file",
                    icon::FILE,
                    "Open settings file",
                    false,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.open_settings_file(cx);
                    this.help_menu = false;
                    cx.notify();
                })),
            )
            .child(
                menu_item(
                    "help-config-folder",
                    icon::FOLDER,
                    "Open config folder",
                    false,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(folder) =
                        settings::path().and_then(|p| p.parent().map(std::path::Path::to_path_buf))
                    {
                        let _ = std::fs::create_dir_all(&folder);
                        cx.open_with_system(&folder);
                    }
                    this.help_menu = false;
                    cx.notify();
                })),
            )
            .child(menu_separator())
            .child(
                menu_item("help-zoom-reset", icon::SEARCH, "Reset zoom", false).on_click(
                    cx.listener(|this, _, window, cx| {
                        this.zoom(PaneCommand::ZoomReset, window, cx);
                        this.help_menu = false;
                        cx.notify();
                    }),
                ),
            )
            .child(
                menu_item("help-restart", icon::REFRESH, "Restart Limora", false)
                    .on_click(cx.listener(|this, _, _, cx| this.restart(cx))),
            )
    }

    /// Start a new copy of the app and quit this one; sessions live in the
    /// core process, which stays up.
    fn restart(&mut self, cx: &mut Context<Self>) {
        let started = std::env::current_exe().and_then(|exe| {
            std::process::Command::new(exe)
                .args(std::env::args_os().skip(1))
                .spawn()
        });
        match started {
            Ok(_) => cx.quit(),
            Err(error) => {
                self.error = Some(format!("Restart failed: {error}"));
                self.help_menu = false;
                cx.notify();
            }
        }
    }

    /// Reveal `settings.json`, writing it first when there is none yet.
    pub(super) fn open_settings_file(&mut self, cx: &mut Context<Self>) {
        let Some(path) = settings::path() else {
            self.error = Some("No config directory for the settings file".into());
            return;
        };
        if !path.exists()
            && let Err(error) = settings::save(&self.settings)
        {
            self.error = Some(format!("Settings file not written: {error:#}"));
            return;
        }
        cx.open_with_system(&path);
    }
    pub(super) fn shortcuts_dialog(&self, cx: &mut Context<Self>) -> impl IntoElement {
        modal_panel("shortcuts", DIALOG_WIDTH)
            .track_focus(&self.dialog_focus)
            .on_key_down(cx.listener(Self::dialog_key))
            .child(self.dialog_header("Keyboard shortcuts", cx))
            .children(SHORTCUTS.iter().map(|(keys, what)| {
                div()
                    .h(zpx(size::ROW))
                    .flex()
                    .items_center()
                    .gap(zpx(12.))
                    .child(
                        div()
                            .flex_1()
                            .text_size(zpx(size::SMALL))
                            .text_color(color(theme::SUBTLE))
                            .child(*what),
                    )
                    .child(key_hint(keys))
            }))
    }

    /// Escape closes the dialogs that have nothing else to take keys.
    fn dialog_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key == "escape" {
            self.close_dialog(window, cx);
            cx.stop_propagation();
        }
    }
}
