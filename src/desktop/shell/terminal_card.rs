//! The terminal card: tabs on top, then the pane.
use super::{Shell, format::state_tint};
use crate::desktop::{
    components::{card, card_header, frame, glyph, line, zpx},
    theme::{self, color, icon, size},
    workspace::Session,
};
use gpui::{
    AnyElement, ClickEvent, Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
};

impl Shell {
    pub(super) fn terminal_card(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let focused = self.terminal.read(cx).focused(window);
        let tabs: Vec<_> = self
            .tab_sessions()
            .into_iter()
            .map(|session| self.tab(session, cx))
            .collect();
        let body = card(focused)
            .child(
                card_header()
                    .px(zpx(10.))
                    .gap(zpx(6.))
                    .when(!self.sidebar, |bar| {
                        bar.child(self.action_button(
                            "show-sidebar",
                            icon::SIDEBAR,
                            cx,
                            |this, _, cx| {
                                this.sidebar = true;
                                cx.notify();
                            },
                        ))
                    })
                    .children(tabs)
                    .child(
                        self.action_button("new-tab", icon::PLUS, cx, |this, window, cx| {
                            this.new_tab(window, cx)
                        }),
                    )
                    .child(div().flex_1())
                    .when(!self.files, |bar| {
                        bar.child(self.action_button(
                            "show-files",
                            icon::FILE,
                            cx,
                            |this, _, cx| {
                                this.files = true;
                                cx.notify();
                            },
                        ))
                    }),
            )
            .child(div().flex_1().min_h_0().child(self.terminal.clone()));
        frame(focused, body).flex_1().min_w_0()
    }

    fn tab(&self, session: Session, cx: &mut Context<Self>) -> AnyElement {
        let active = session.selector == self.focus;
        div()
            .id(SharedString::from(format!("tab-{}", session.selector)))
            .h(zpx(size::ROW))
            .max_w(zpx(240.))
            .px(zpx(12.))
            .flex()
            .items_center()
            .gap(zpx(8.))
            .rounded_full()
            .border(line())
            .border_color(color(if active { theme::BORDER } else { theme::PANE }))
            .cursor_pointer()
            .text_size(zpx(size::SMALL))
            .when(active, |tab| tab.bg(color(theme::RAISED)))
            .hover(|tab| tab.bg(color(theme::RAISED)))
            .child(glyph(icon::TERMINAL, size::ICON, state_tint(session.state)))
            .child(self.tab_name(&session, active, cx))
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                if event.click_count() >= 2 {
                    this.start_rename(&session, window, cx);
                } else {
                    this.open(session.selector.clone(), window, cx);
                }
            }))
            .into_any_element()
    }

    /// Tab label, or the rename field while this tab is being renamed.
    fn tab_name(&self, session: &Session, active: bool, cx: &mut Context<Self>) -> AnyElement {
        let name = div().min_w_0().truncate();
        match &self.renaming {
            Some((selector, draft)) if *selector == session.selector => name
                .track_focus(&self.rename_focus)
                .min_w(zpx(80.))
                .px(zpx(6.))
                .rounded(zpx(5.))
                .bg(color(theme::APP))
                .border(line())
                .border_color(color(theme::ACCENT))
                .on_key_down(
                    cx.listener(|this, event, window, cx| this.rename_key(event, window, cx)),
                )
                .child(format!("{draft}▏"))
                .into_any_element(),
            _ => name
                .text_color(color(if active { theme::TEXT } else { theme::SUBTLE }))
                .child(self.tab_label(session))
                .into_any_element(),
        }
    }
}
