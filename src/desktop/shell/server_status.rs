//! The focused file's language server in the status bar, and its menu:
//! what is running and for which project, with restart and stop.
use super::Shell;
use crate::desktop::{
    components::{dot, menu, menu_item, menu_separator, meta, status_item, zpx},
    editor::{ServerInfo, ServerStatus},
    file_view::FileView,
    language_servers::uri_path,
    paths::tilde,
    theme::{self, color, icon, size},
};
use gpui::{
    ClickEvent, Context, Entity, InteractiveElement, IntoElement, ParentElement, Pixels, Point,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder,
};

const MENU_WIDTH: f32 = 320.;
/// Lines of the server's output the menu shows.
const LOG_LINES: usize = 4;

/// The dot's tint and the word after the name.
fn look(status: &ServerStatus) -> (u32, Option<&'static str>) {
    match status {
        ServerStatus::Ready => (theme::OK, None),
        ServerStatus::Starting => (theme::WARM, Some("starting")),
        ServerStatus::Failed(_) => (theme::DANGER, Some("failed")),
        ServerStatus::Stopped => (theme::MUTED, Some("stopped")),
        ServerStatus::Disabled => (theme::MUTED, Some("off")),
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
    pub(super) fn server_item(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (_, info) = self.focused_server(cx)?;
        let (tint, word) = look(&info.status);
        Some(
            div()
                .id("language-server")
                .h(zpx(26.))
                .px(zpx(8.))
                .flex()
                .flex_none()
                .items_center()
                .rounded(zpx(size::CONTROL_RADIUS - 2.))
                .cursor_pointer()
                .when(self.server_menu.is_some(), |item| {
                    item.bg(color(theme::RAISED))
                })
                .hover(|item| item.bg(color(theme::RAISED)))
                .child(
                    status_item(theme::MUTED)
                        .gap(zpx(6.))
                        .child(dot(color(tint)))
                        .child(info.name)
                        .children(word.map(|word| div().text_color(color(tint)).child(word))),
                )
                .on_click(cx.listener(|this, event: &ClickEvent, _, cx| {
                    this.server_menu = match this.server_menu {
                        Some(_) => None,
                        None => Some(event.position()),
                    };
                    cx.notify();
                })),
        )
    }

    /// Restart or stop the server for every open file that shares it.
    fn control_server(&mut self, restart: bool, cx: &mut Context<Self>) {
        self.server_menu = None;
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

    /// Where the server's menu opens.
    pub(super) fn server_menu_at(&self) -> Option<Point<Pixels>> {
        self.server_menu
    }

    /// The menu over the status bar's server entry.
    pub(super) fn server_menu_popup(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (_, info) = self.focused_server(cx)?;
        let (tint, _) = look(&info.status);
        let state = match &info.status {
            ServerStatus::Ready => "Running".to_owned(),
            ServerStatus::Starting => "Starting".to_owned(),
            ServerStatus::Failed(error) => format!("Failed: {error}"),
            ServerStatus::Stopped => "Stopped".to_owned(),
            ServerStatus::Disabled => "Off".to_owned(),
        };
        let running = matches!(info.status, ServerStatus::Ready | ServerStatus::Starting);
        let command = std::iter::once(tilde(std::path::Path::new(&info.program)))
            .chain(info.args.iter().cloned())
            .collect::<Vec<_>>()
            .join(" ");
        let row = |label: &'static str, value: String| {
            div()
                .px(zpx(9.))
                .flex()
                .flex_col()
                .gap(zpx(2.))
                .child(
                    div()
                        .text_size(zpx(size::LABEL))
                        .text_color(color(theme::FAINT))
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
                        .pt(zpx(4.))
                        .pb(zpx(2.))
                        .flex()
                        .items_center()
                        .gap(zpx(8.))
                        .child(dot(color(tint)))
                        .child(
                            div()
                                .text_size(zpx(size::BODY))
                                .text_color(color(theme::TEXT))
                                .child(info.name.clone()),
                        ),
                )
                .child(
                    div()
                        .px(zpx(9.))
                        .pb(zpx(4.))
                        .text_size(zpx(size::SMALL))
                        .text_color(color(tint))
                        .child(state),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(zpx(6.))
                        .pb(zpx(4.))
                        .child(row("Project", tilde(&uri_path(&info.root_uri))))
                        .child(row("Language", info.language_id.clone()))
                        .child(row("Command", command)),
                )
                .when(!info.log.is_empty(), |menu| {
                    // The newest few lines; Copy log takes them all.
                    let lines = info.log.iter().rev().take(LOG_LINES).rev().cloned();
                    menu.child(
                        div()
                            .mx(zpx(9.))
                            .mb(zpx(4.))
                            .p(zpx(6.))
                            .rounded(zpx(size::CONTROL_RADIUS - 2.))
                            .bg(color(theme::PANE))
                            .flex()
                            .flex_col()
                            .font_family(theme::MONO)
                            .text_size(zpx(size::LABEL))
                            .text_color(color(theme::SUBTLE))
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
                                this.server_menu = None;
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
