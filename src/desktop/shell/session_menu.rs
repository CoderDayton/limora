//! A session's right-click menu in the sidebar: open, detach, rename, end.
use super::Shell;
use crate::desktop::{
    components::{Tooltip, menu, menu_item, menu_separator},
    theme::icon,
    workspace::State,
};
use gpui::{
    Context, IntoElement, ParentElement, Pixels, Point, StatefulInteractiveElement, Window,
    prelude::FluentBuilder,
};

const MENU_WIDTH: f32 = 220.;

/// The open session menu: which session, and where the pointer opened it.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct SessionMenu {
    pub session: String,
    pub at: Point<Pixels>,
}

impl Shell {
    pub(super) fn session_menu_popup(
        &self,
        selector: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let state = self.snapshot.session(selector).map(|(_, s)| s.state);
        let in_tab = self.tabs.iter().any(|tab| tab.contains(selector));
        let running = state.is_some_and(|state| state != State::Ended);
        let selector = selector.to_owned();
        let item = |id: &'static str, glyph, label, danger| menu_item(id, glyph, label, danger);
        menu("session-menu", MENU_WIDTH)
            .when(running && !in_tab, |menu| {
                let selector = selector.clone();
                menu.child(
                    item("session-open", icon::TERMINAL, "Open", false).on_click(cx.listener(
                        move |this, _, window: &mut Window, cx| {
                            this.session_menu = None;
                            this.open(selector.clone(), window, cx);
                            cx.notify();
                        },
                    )),
                )
            })
            .when(running && in_tab, |menu| {
                let selector = selector.clone();
                menu.child(
                    item("session-detach", icon::DETACH, "Detach", false)
                        .tooltip(Tooltip::build(
                            "Close this pane and keep the session running in the background."
                                .into(),
                            None,
                        ))
                        .on_click(cx.listener(move |this, _, window: &mut Window, cx| {
                            this.session_menu = None;
                            this.close_pane(&selector, window, cx);
                            cx.notify();
                        })),
                )
            })
            .when(state.is_some(), |menu| {
                let selector = selector.clone();
                menu.child(
                    item("session-rename", icon::PENCIL, "Rename", false).on_click(cx.listener(
                        move |this, _, window: &mut Window, cx| {
                            this.session_menu = None;
                            let session = this
                                .snapshot
                                .session(&selector)
                                .map(|(_, session)| session.clone());
                            if let Some(session) = session {
                                this.start_rename(&session, window, cx);
                            }
                            cx.notify();
                        },
                    )),
                )
            })
            .child(menu_separator())
            .child(
                item("session-end", icon::TRASH, "End session", true).on_click(cx.listener(
                    move |this, _, window: &mut Window, cx| {
                        this.session_menu = None;
                        this.end_session(selector.clone(), window, cx);
                        cx.notify();
                    },
                )),
            )
    }
}
