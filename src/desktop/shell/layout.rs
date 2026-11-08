//! The window layout: cards in a row above the status bar.
use super::Shell;
use crate::desktop::{
    components::{icon_button, zpx},
    theme::{self, color, size},
};
use gpui::{
    Context, InteractiveElement, IntoElement, ParentElement, Render, StatefulInteractiveElement,
    Styled, Window, deferred, div, prelude::FluentBuilder,
};

impl Shell {
    /// An [`icon_button`] that runs `action` on the shell when clicked.
    pub(super) fn action_button(
        &self,
        id: &'static str,
        icon: &'static str,
        cx: &mut Context<Self>,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> impl IntoElement {
        icon_button(id, icon)
            .on_click(cx.listener(move |this, _, window, cx| action(this, window, cx)))
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .track_focus(&self.chrome_focus)
            .on_key_down(cx.listener(|this, event, window, cx| this.zoom_key(event, window, cx)))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(color(theme::APP))
            .font_family(theme::SANS)
            .font_weight(theme::UI_WEIGHT)
            .text_size(zpx(size::BODY))
            .line_height(zpx(size::BODY_LINE))
            .text_color(color(theme::TEXT))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .p(zpx(size::GAP))
                    .flex()
                    .gap(zpx(size::GAP))
                    .when(self.sidebar, |cards| cards.child(self.sidebar(cx)))
                    .child(self.terminal_card(window, cx))
                    .when(self.files, |cards| cards.child(self.files_card(cx))),
            )
            .child(self.status_bar())
            // Under any menu, a click elsewhere closes it.
            .when(self.space_menu.is_some(), |shell| {
                shell.child(
                    deferred(
                        div()
                            .id("menu-backdrop")
                            .absolute()
                            .inset_0()
                            .occlude()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.space_menu = None;
                                cx.notify();
                            })),
                    )
                    .with_priority(1),
                )
            })
            .children(
                self.dialog(cx)
                    .map(|dialog| deferred(dialog).with_priority(3)),
            )
    }
}
