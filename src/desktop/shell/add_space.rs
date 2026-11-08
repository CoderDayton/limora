//! The "Add a space" dialog: pick a folder and it becomes a space.
use super::Shell;
use crate::desktop::{
    components::{glyph, icon_button, label, line, meta, zpx},
    spaces,
    theme::{self, color, icon, size},
};
use gpui::{
    Context, FontWeight, InteractiveElement, IntoElement, KeyDownEvent, ParentElement,
    PathPromptOptions, SharedString, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder,
};
use std::path::PathBuf;

const WIDTH: f32 = 520.;

impl Shell {
    pub(super) fn show_add_space(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.adding = true;
        self.launcher = false;
        window.focus(&self.add_focus);
        cx.notify();
    }

    fn hide_add_space(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.adding = false;
        match &self.terminal {
            Some(terminal) => terminal.read(cx).focus(window),
            None => window.focus(&self.chrome_focus),
        }
        cx.notify();
    }

    /// The system folder picker; the chosen folder becomes the focused space.
    fn browse_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.hide_add_space(window, cx);
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Add space".into()),
        });
        let root = self.root.clone();
        cx.spawn_in(window, async move |this, cx| {
            let folder = match picked.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                Ok(Ok(None)) | Err(_) => None,
                Ok(Err(error)) => {
                    let _ = this.update(cx, |this, cx| {
                        this.error = Some(format!("Folder picker unavailable: {error:#}"));
                        cx.notify();
                    });
                    None
                }
            };
            let Some(folder) = folder else {
                return;
            };
            let added = cx
                .background_executor()
                .spawn(async move { spaces::add(&root, &folder) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| match added {
                Ok(path) => this.enter_space(path, window, cx),
                Err(error) => {
                    this.error = Some(format!("Add space failed: {error:#}"));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn add_space_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event.keystroke.key.as_str() {
            "escape" => self.hide_add_space(window, cx),
            "enter" => self.browse_folder(window, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    /// A dimmed backdrop over the window with the dialog centred on it.
    pub(super) fn add_space_dialog(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("add-space-backdrop")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(color(0x000000).opacity(0.55))
            .occlude()
            .on_click(cx.listener(|this, _, window, cx| this.hide_add_space(window, cx)))
            .child(
                div()
                    .id("add-space")
                    .track_focus(&self.add_focus)
                    .on_key_down(cx.listener(Self::add_space_key))
                    // Clicks inside the dialog do not reach the backdrop.
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .w(zpx(WIDTH))
                    .p(zpx(24.))
                    .flex()
                    .flex_col()
                    .gap(zpx(14.))
                    .rounded(zpx(size::RADIUS + 4.))
                    .bg(color(theme::PANE))
                    .border(line())
                    .border_color(color(theme::BORDER))
                    .shadow_lg()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(zpx(22.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Add a space"),
                            )
                            .child(icon_button("add-space-close", icon::CLOSE).on_click(
                                cx.listener(|this, _, window, cx| this.hide_add_space(window, cx)),
                            )),
                    )
                    .child(
                        div()
                            .text_size(zpx(size::SMALL))
                            .text_color(color(theme::MUTED))
                            .child("A space is a folder. New tabs in it start there."),
                    )
                    .child(
                        option(
                            "add-browse",
                            icon::FOLDER,
                            "Browse folder",
                            "A project, a git repo, or any folder",
                            true,
                        )
                        .bg(color(theme::RAISED))
                        .border_color(color(theme::BORDER))
                        .child(
                            div()
                                .px(zpx(8.))
                                .py(zpx(2.))
                                .rounded(zpx(6.))
                                .border(line())
                                .border_color(color(theme::BORDER))
                                .child(meta("Enter")),
                        )
                        .on_click(
                            cx.listener(|this, _, window, cx| this.browse_folder(window, cx)),
                        ),
                    )
                    .child(label("OTHER WAYS TO ADD").mt(zpx(4.)))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(zpx(4.))
                            .child(option(
                                "add-clone",
                                icon::BRANCH,
                                "Clone from URL",
                                "Coming soon",
                                false,
                            ))
                            .child(option(
                                "add-new",
                                icon::PLUS,
                                "Create new project",
                                "Coming soon",
                                false,
                            )),
                    ),
            )
    }

    /// Focus a space: its live tab, or its empty pane when nothing runs there.
    pub(super) fn enter_space(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pick = self
            .snapshot
            .spaces
            .iter()
            .find(|space| space.path == path)
            .and_then(|space| {
                space
                    .sessions
                    .iter()
                    .rev()
                    .find(|s| s.state != crate::desktop::workspace::State::Ended)
            })
            .map(|s| s.selector.clone());
        self.space_path = Some(path);
        match pick {
            Some(selector) => self.open(selector, window, cx),
            None => {
                self.show_empty(window);
                self.refresh(cx);
                cx.notify();
            }
        }
    }
}

/// A row in the dialog: an icon tile, a name, and a line under it.
fn option(
    id: &'static str,
    glyph_icon: &'static str,
    name: &'static str,
    hint: &'static str,
    enabled: bool,
) -> gpui::Stateful<gpui::Div> {
    let tint = if enabled { theme::TEXT } else { theme::FAINT };
    div()
        .id(id)
        .px(zpx(14.))
        .py(zpx(12.))
        .flex()
        .items_center()
        .gap(zpx(14.))
        .rounded(zpx(size::CONTROL_RADIUS + 2.))
        .border(line())
        .border_color(color(theme::BORDER).opacity(0.))
        .when(enabled, |row| {
            row.cursor_pointer()
                .hover(|row| row.bg(color(theme::TEXT).opacity(0.06)))
        })
        .child(
            div()
                .size(zpx(40.))
                .flex_none()
                .rounded(zpx(size::CONTROL_RADIUS))
                .bg(color(theme::APP))
                .flex()
                .items_center()
                .justify_center()
                .child(glyph(glyph_icon, size::ICON, color(tint))),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(
                    div()
                        .text_color(color(tint))
                        .child(SharedString::from(name)),
                )
                .child(meta(hint)),
        )
}
