//! The pane with no tab open: an empty state and a start button. The button's
//! menu picks what to run; only the default shell exists so far.
use super::Shell;
use crate::desktop::{
    components::{dismiss_layer, empty, glyph, keep_focus, line, meta, zpx},
    paths,
    theme::{self, color, icon, size},
    workspace,
};
use gpui::{
    Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, deferred, div, prelude::FluentBuilder,
};

/// The menu's width, and the gap between it and the button.
const MENU_WIDTH: f32 = 280.;
const MENU_GAP: f32 = 6.;

impl Shell {
    pub(super) fn empty_pane(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let shell = workspace::login_shell().unwrap_or("shell");
        let Some(space) = self.current_space() else {
            return self.no_space(cx).into_any_element();
        };
        let hint = format!("Start a session in {}.", paths::tilde(&space.path));
        div()
            .id("empty-pane")
            .relative()
            .flex_1()
            .min_h_0()
            .bg(self.center_fill())
            // Under everything: with the menu open, a click elsewhere closes it.
            .when(self.launcher, |pane| {
                let shell = cx.entity().downgrade();
                pane.child(dismiss_layer("launcher-backdrop", move |_, cx| {
                    let _ = shell.update(cx, |this, cx| {
                        this.launcher = false;
                        cx.notify();
                    });
                }))
            })
            .child(
                empty(icon::TERMINAL, "No open tabs", hint)
                    .child(
                        div()
                            .relative()
                            .mt(zpx(16.))
                            .child(self.start_button(shell, cx))
                            .when(self.launcher, |anchor| {
                                // Deferred, so it paints over the hint below it.
                                anchor.child(deferred(self.start_menu(shell, cx)).with_priority(1))
                            }),
                    )
                    .child(meta("or press Ctrl+Shift+T").mt(zpx(6.))),
            )
            .into_any_element()
    }

    /// No space is focused, so there is no folder to start in yet.
    fn no_space(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let button = keep_focus(div())
            .id("empty-add-space")
            .mt(zpx(16.))
            .h(zpx(size::ROW + 4.))
            .px(zpx(14.))
            .flex()
            .items_center()
            .gap(zpx(8.))
            .rounded(zpx(size::CONTROL_RADIUS))
            .bg(color(theme::RAISED))
            .border(line())
            .border_color(color(theme::BORDER))
            .cursor_pointer()
            .hover(|button| button.bg(color(theme::TEXT).opacity(0.08)))
            .child(glyph(icon::PLUS, size::ICON_SMALL, color(theme::TEXT)))
            .child("Add space")
            .on_click(cx.listener(|this, _, window, cx| this.show_add_space(window, cx)));
        let hint = "Add a folder to start working in it.";
        div()
            .flex_1()
            .min_h_0()
            .bg(self.center_fill())
            .child(empty(icon::FOLDER, "No space open", hint).child(button))
    }

    /// "New shell" with a chevron that opens the menu of what to start.
    fn start_button(&self, shell: &str, cx: &mut Context<Self>) -> impl IntoElement {
        let half = |id: &'static str| {
            div()
                .id(id)
                .h_full()
                .flex()
                .items_center()
                .cursor_pointer()
                .hover(|half| half.bg(color(theme::TEXT).opacity(0.05)))
        };
        keep_focus(div())
            .occlude()
            .h(zpx(size::ROW + 4.))
            .flex()
            .rounded(zpx(size::CONTROL_RADIUS))
            .overflow_hidden()
            .bg(color(theme::RAISED))
            .border(line())
            .border_color(color(theme::BORDER))
            .child(
                half("start-default")
                    .pl(zpx(12.))
                    .pr(zpx(14.))
                    .gap(zpx(8.))
                    .child(glyph(icon::PLUS, size::ICON_SMALL, color(theme::TEXT)))
                    .child(format!("New {shell}"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.launcher = false;
                        this.new_tab(window, cx);
                    })),
            )
            .child(div().w(line()).my(zpx(7.)).bg(color(theme::BORDER)))
            .child(
                half("start-menu")
                    .px(zpx(9.))
                    .child(glyph(
                        icon::CHEVRON_DOWN,
                        size::ICON_SMALL,
                        color(theme::MUTED),
                    ))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.launcher = !this.launcher;
                        cx.notify();
                    })),
            )
    }

    fn start_menu(&self, shell: &str, cx: &mut Context<Self>) -> impl IntoElement {
        keep_focus(div())
            .occlude()
            .absolute()
            .top(zpx(size::ROW + 4. + MENU_GAP))
            .left_0()
            .w(zpx(MENU_WIDTH))
            .p(zpx(6.))
            .flex()
            .flex_col()
            .gap(zpx(2.))
            .rounded(zpx(size::CONTROL_RADIUS + 2.))
            .bg(color(theme::RAISED))
            .border(line())
            .border_color(color(theme::BORDER))
            .shadow_lg()
            .child(
                choice(
                    "start-shell",
                    icon::TERMINAL,
                    color(theme::OK),
                    SharedString::from(shell.to_owned()),
                    "Your default shell",
                )
                .cursor_pointer()
                .hover(|row| row.bg(color(theme::TEXT).opacity(0.05)))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.launcher = false;
                    this.new_tab(window, cx);
                })),
            )
            .child(
                choice(
                    "start-agent",
                    icon::AGENT,
                    color(theme::FAINT),
                    "Coding agent".into(),
                    "Coming soon",
                )
                .text_color(color(theme::FAINT)),
            )
    }
}

/// One menu row: an icon, a name, and a line under it.
fn choice(
    id: &'static str,
    icon: &'static str,
    tint: gpui::Hsla,
    name: SharedString,
    hint: &'static str,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .px(zpx(10.))
        .py(zpx(7.))
        .flex()
        .items_center()
        .gap(zpx(12.))
        .rounded(zpx(size::CONTROL_RADIUS - 2.))
        .child(glyph(icon, size::ICON, tint))
        .child(
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .child(name)
                .child(meta(hint)),
        )
}
