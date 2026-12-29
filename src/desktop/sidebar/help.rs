//! The sidebar's settings and help buttons, and the help menu.
use crate::desktop::{
    settings::{self, catalog::CATEGORIES},
    shell::{Dialog, Shell},
    terminal::PaneCommand,
    ui::{
        components::{icon_button, line, menu, menu_item, menu_separator, zpx},
        theme::{icon, space, token},
    },
};
use gpui::{Context, IntoElement, ParentElement, StatefulInteractiveElement, Styled, div};

const MENU_WIDTH: f32 = 236.;
/// The footer row's height, which the help menu sits above.
pub(crate) const FOOTER_ROW: f32 = 44.;

impl Shell {
    /// The row under the spaces: settings and help, and the floating space's
    /// button at the end.
    pub(crate) fn sidebar_footer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .h(zpx(FOOTER_ROW))
            .flex_none()
            .px(zpx(space::S10))
            .flex()
            .items_center()
            .gap(zpx(space::S2))
            .border_t(line())
            .border_color(token::border())
            .child(
                icon_button("open-settings", icon::SETTINGS)
                    .tooltip(self.key_tip("Settings", "keys.settings"))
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
            .child(div().flex_1())
            .child(self.float_button(cx))
    }

    pub(crate) fn help_popup(&self, cx: &mut Context<Self>) -> impl IntoElement {
        menu("help-menu", MENU_WIDTH)
            .child(
                menu_item(
                    "help-shortcuts",
                    icon::KEYBOARD,
                    "Keyboard shortcuts",
                    false,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.show_dialog(Dialog::Settings, window, cx);
                    this.settings_ui.category = CATEGORIES
                        .iter()
                        .position(|category| category.name == "Keyboard")
                        .unwrap_or(0);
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
            Ok(_) => self.leave(cx),
            Err(error) => {
                self.error = Some(format!("Restart failed: {error}"));
                self.help_menu = false;
                cx.notify();
            }
        }
    }

    /// Reveal `settings.json`, writing it first when there is none yet.
    pub(crate) fn open_settings_file(&mut self, cx: &mut Context<Self>) {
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
}
