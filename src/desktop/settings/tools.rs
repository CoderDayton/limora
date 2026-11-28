use super::controls::band;
use crate::desktop::{
    editor::downloads::{self, Overview, State, Tool},
    shell::Shell,
    ui::{
        components::{dot, meta, outlined_button, zpx},
        paths::tilde,
        theme::{
            size, space,
            token::{self, Tone},
        },
    },
};
use gpui::{
    AnyElement, Context, IntoElement, ParentElement, StatefulInteractiveElement, Styled, Window,
    div, prelude::FluentBuilder,
};

impl Shell {
    pub(crate) fn look_for_tools(&mut self, cx: &mut Context<Self>) {
        self.settings_ui.tools_task = Some(cx.spawn(async move |this, cx| {
            let found = cx
                .background_executor()
                .spawn(async { downloads::overview() })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.settings_ui.tools = found;
                cx.notify();
            });
        }));
    }

    fn remove_tool(&mut self, tool: &'static Tool, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            let removed = cx
                .background_executor()
                .spawn(async move { downloads::remove(tool) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                if let Err(error) = removed {
                    this.error = Some(format!("{} not removed: {error:#}", tool.label));
                }
                this.tools_removed(window, cx);
                this.look_for_tools(cx);
            });
        })
        .detach();
    }

    fn reveal_tools(&self, cx: &mut Context<Self>) {
        if let Some(folder) = downloads::folder()
            && std::fs::create_dir_all(&folder).is_ok()
        {
            cx.reveal_path(&folder);
        }
    }

    pub(super) fn language_tools(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let downloads = self.settings.flag("editor.download_servers");
        let rows = &self.settings_ui.tools;
        let total: u64 = rows
            .iter()
            .map(|row| match row.state {
                State::Downloaded(size) => size,
                _ => 0,
            })
            .sum();
        let summary = match downloads::folder() {
            Some(folder) if total > 0 => {
                format!("{} in {}", downloads::megabytes(total), tilde(&folder))
            }
            _ => "Nothing downloaded yet".to_owned(),
        };
        div()
            .flex()
            .flex_col()
            .children(
                rows.iter()
                    .enumerate()
                    .map(|(index, row)| self.tool_row(index, row, downloads, cx)),
            )
            .child(
                band()
                    .py(zpx(space::S12))
                    .flex()
                    .items_center()
                    .gap(zpx(space::S24))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(zpx(size::META))
                            .text_color(token::text_muted())
                            .child(summary),
                    )
                    .child(
                        outlined_button("language-tools-folder")
                            .h(zpx(32.))
                            .px(zpx(space::S14))
                            .child("Show folder")
                            .on_click(cx.listener(|this, _, _, cx| this.reveal_tools(cx))),
                    ),
            )
    }

    fn tool_row(
        &self,
        index: usize,
        row: &Overview,
        downloads: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tool = row.tool;
        let (tint, detail) = describe(row, downloads);
        band()
            .py(zpx(space::S12))
            .flex()
            .items_center()
            .gap(zpx(space::S12))
            .child(dot(tint))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(zpx(space::S2))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(zpx(space::S8))
                            .child(div().text_color(token::text()).child(tool.label))
                            .child(
                                div()
                                    .text_size(zpx(size::META))
                                    .text_color(token::text_muted())
                                    .child(tool.role),
                            ),
                    )
                    .child(meta(detail).truncate()),
            )
            .when(matches!(row.state, State::Downloaded(_)), |line| {
                line.child(
                    outlined_button(("language-tool-remove", index))
                        .h(zpx(32.))
                        .px(zpx(space::S14))
                        .child("Remove")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.remove_tool(tool, window, cx)
                        })),
                )
            })
            .into_any_element()
    }
}

fn describe(row: &Overview, downloads: bool) -> (gpui::Hsla, String) {
    let version = row.tool.version;
    match &row.state {
        State::System(path) => (Tone::Ok.solid(), format!("Using yours · {}", tilde(path))),
        State::Downloaded(size) => (
            Tone::Ok.solid(),
            format!("Downloaded · {version} · {}", downloads::megabytes(*size)),
        ),
        State::Downloading => (Tone::Warm.solid(), format!("Downloading {version}…")),
        State::Missing if downloads => (
            token::text_faint(),
            format!("Downloads when needed · {version}"),
        ),
        State::Missing => (token::text_faint(), "Not installed".to_owned()),
    }
}
