//! The sidebar's settings and help buttons, and the help menu.
use super::{Dialog, Shell};
use crate::desktop::{
    PaneCommand,
    components::{icon_button, line, menu, menu_item, menu_separator, zpx},
    settings,
    settings_catalog::CATEGORIES,
    theme::{self, color, icon},
};
use gpui::{
    Context, IntoElement, ParentElement, StatefulInteractiveElement, Styled, div,
    prelude::FluentBuilder as _,
};

const MENU_WIDTH: f32 = 236.;
/// The footer row's height, which the help menu sits above.
pub(super) const FOOTER_ROW: f32 = 44.;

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
            .when(self.settings.flag("sidebar.agents_row"), |footer| {
                footer.child(div().flex_1()).child(self.agents_button(cx))
            })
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
}
