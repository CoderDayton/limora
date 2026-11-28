//! The focused file's language server in the status bar, and its menu:
//! what is running and for which project, with restart and stop.
use super::{measure, status_button};
use crate::desktop::{
    editor::{ServerInfo, ServerStatus, downloads, servers::uri_path},
    shell::Shell,
    ui::{
        components::{dot, menu, menu_item, menu_separator, meta, status_item, zpx},
        paths::tilde,
        theme::{
            self, icon, radius, size, space,
            token::{self, Tone},
        },
    },
    views::file::FileView,
};
use gpui::{
    Context, Entity, Hsla, IntoElement, ParentElement, StatefulInteractiveElement, Styled, div,
    prelude::FluentBuilder,
};

const MENU_WIDTH: f32 = 320.;
/// Lines of the server's output the menu shows.
const LOG_LINES: usize = 4;

/// The dot's tint and the word after the name.
fn look(status: &ServerStatus) -> (Hsla, Option<&'static str>) {
    match status {
        ServerStatus::Ready => (Tone::Ok.solid(), None),
        ServerStatus::Installing => (Tone::Warm.solid(), Some("installing")),
        ServerStatus::Starting => (Tone::Warm.solid(), Some("starting")),
        ServerStatus::Failed(_) => (Tone::Danger.solid(), Some("failed")),
        ServerStatus::Stopped => (token::text_muted(), Some("stopped")),
        ServerStatus::Disabled => (token::text_muted(), Some("off")),
    }
}

impl Shell {
    /// The focused file and its language server, when it has one.
    fn focused_server(&self, cx: &gpui::App) -> Option<(Entity<FileView>, ServerInfo)> {
        let view = self.editors.get(&self.focus)?.view.file()?.clone();
        let info = view.read(cx).server_info(cx)?;
        Some((view, info))
    }

    /// The status bar's entry for the focused file's server.
    pub(crate) fn server_item(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (_, info) = self.focused_server(cx)?;
        let (tint, word) = look(&info.status);
        Some(
            status_button("language-server", self.server_open)
                .relative()
                .flex_none()
                .child(measure(&self.server_at))
                .child(
                    status_item(token::text_muted())
                        .gap(zpx(space::S6))
                        .child(dot(tint))
                        .child(info.name)
                        .children(word.map(|word| div().text_color(tint).child(word))),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    let open = !this.server_open;
                    this.close_status_menus();
                    this.server_open = open;
                    cx.notify();
                })),
        )
    }

    /// Restart or stop the server for every open file that shares it.
    fn control_server(&mut self, restart: bool, cx: &mut Context<Self>) {
        self.server_open = false;
        let Some((_, info)) = self.focused_server(cx) else {
            return;
        };
        let views: Vec<_> = self
            .editors
            .values()
            .filter_map(|tab| tab.view.file().cloned())
            .filter(|view| {
                view.read(cx)
                    .server_info(cx)
                    .is_some_and(|other| other.same_server(&info))
            })
            .collect();
        // The first ends the shared process; the rest join the new one.
        for view in views {
            view.update(cx, |view, cx| view.control_server(restart, cx));
        }
        cx.notify();
    }

    /// The menu over the status bar's server entry.
    pub(crate) fn server_menu_popup(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (_, info) = self.focused_server(cx)?;
        let (tint, _) = look(&info.status);
        let state = match &info.status {
            ServerStatus::Ready => "Running".to_owned(),
            ServerStatus::Installing => "Downloading".to_owned(),
            ServerStatus::Starting => "Starting".to_owned(),
            ServerStatus::Failed(error) => format!("Failed: {error}"),
            ServerStatus::Stopped => "Stopped".to_owned(),
            ServerStatus::Disabled => "Off".to_owned(),
        };
        let running = matches!(
            info.status,
            ServerStatus::Ready | ServerStatus::Starting | ServerStatus::Installing
        );
        let command = std::iter::once(tilde(std::path::Path::new(&info.program)))
            .chain(info.args.iter().cloned())
            .collect::<Vec<_>>()
            .join(" ");
        let row = |label: &'static str, value: String| {
            div()
                .px(zpx(9.))
                .flex()
                .flex_col()
                .gap(zpx(space::S2))
                .child(
                    div()
                        .text_size(zpx(size::LABEL))
                        .text_color(token::text_faint())
                        .child(label),
                )
                .child(meta(value))
        };
        Some(
            menu("server-menu", MENU_WIDTH)
                .font_family(theme::SANS)
                .child(
                    div()
                        .px(zpx(9.))
                        .pt(zpx(space::S4))
                        .pb(zpx(space::S2))
                        .flex()
                        .items_center()
                        .gap(zpx(space::S8))
                        .child(dot(tint))
                        .child(
                            div()
                                .text_size(zpx(size::BODY))
                                .text_color(token::text())
                                .child(info.name.clone()),
                        ),
                )
                .child(
                    div()
                        .px(zpx(9.))
                        .pb(zpx(space::S4))
                        .text_size(zpx(size::SMALL))
                        .text_color(tint)
                        .child(state),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(zpx(space::S6))
                        .pb(zpx(space::S4))
                        .child(row("Project", tilde(&uri_path(&info.root_uri))))
                        .child(row("Language", info.language_id.clone()))
                        .child(row(
                            "Source",
                            downloads::source(std::path::Path::new(&info.program)),
                        ))
                        .child(row("Command", command)),
                )
                .when(!info.log.is_empty(), |menu| {
                    // The newest few lines; Copy log takes them all.
                    let lines = info.log.iter().rev().take(LOG_LINES).rev().cloned();
                    menu.child(
                        div()
                            .mx(zpx(9.))
                            .mb(zpx(space::S4))
                            .p(zpx(space::S6))
                            .rounded(zpx(radius::SM))
                            .bg(token::pane())
                            .flex()
                            .flex_col()
                            .font_family(theme::MONO)
                            .text_size(zpx(size::LABEL))
                            .text_color(token::text_secondary())
                            .children(lines.map(|line| div().truncate().child(line))),
                    )
                })
                .child(menu_separator())
                .child(
                    menu_item(
                        "server-restart",
                        icon::REFRESH,
                        if running { "Restart" } else { "Start" },
                        false,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.control_server(true, cx))),
                )
                .when(!info.log.is_empty(), |menu| {
                    let log = info.log.join("\n");
                    menu.child(
                        menu_item("server-log", icon::COPY, "Copy log", false).on_click(
                            cx.listener(move |this, _, _, cx| {
                                cx.write_to_clipboard(gpui::ClipboardItem::new_string(log.clone()));
                                this.server_open = false;
                                cx.notify();
                            }),
                        ),
                    )
                })
                .when(running, |menu| {
                    menu.child(
                        menu_item("server-stop", icon::CLOSE, "Stop", true)
                            .on_click(cx.listener(|this, _, _, cx| this.control_server(false, cx))),
                    )
                }),
        )
    }
}
