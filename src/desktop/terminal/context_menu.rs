//! The pane's right-click menu. With Right-click pastes on, Ctrl+right-click
//! opens it; over a link, the link's actions open instead.
use super::*;
use crate::desktop::ui::{
    components::{menu, menu_item, menu_separator},
    theme::icon,
};
use gpui::{AnyElement, anchored, deferred};

impl TerminalView {
    /// A right press not taken by a program in the pane.
    pub(super) fn right_click(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) {
        if self.text.right_click_paste && !crate::desktop::platform::keys::held(event.modifiers) {
            self.paste(cx);
        } else if let Some(link) = self.link_at(event.position) {
            self.link_menu = Some((link, event.position));
            self.menu_opens += 1;
        } else {
            self.context_menu = Some(event.position);
            self.menu_opens += 1;
        }
        cx.notify();
    }

    pub(super) fn context_menu_overlay(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let position = self.context_menu?;
        let item = |id: &'static str,
                    glyph,
                    text: &'static str,
                    run: fn(&mut Self, &mut Window, &mut Context<Self>)| {
            menu_item(id, glyph, text, false).on_click(cx.listener(move |this, _, window, cx| {
                this.context_menu = None;
                run(this, window, cx);
                cx.notify();
            }))
        };
        let panel = menu(("terminal-menu", self.menu_opens), 200.)
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.context_menu = None;
                cx.notify();
            }))
            .when(self.selected_text().is_some(), |panel| {
                panel.child(item("term-copy", icon::COPY, "Copy", |this, _, cx| {
                    this.copy(cx)
                }))
            })
            .child(item(
                "term-paste",
                icon::DUPLICATE,
                "Paste",
                |this, _, cx| this.paste(cx),
            ))
            .child(item(
                "term-find",
                icon::SEARCH,
                "Find",
                |this, window, cx| this.open_find(window, cx),
            ))
            .child(menu_separator())
            .child(item(
                "term-split-right",
                icon::SPLIT_RIGHT,
                "Split right",
                |_, _, cx| cx.emit(PaneCommand::Split { stacked: false }),
            ))
            .child(item(
                "term-split-down",
                icon::SPLIT_DOWN,
                "Split down",
                |_, _, cx| cx.emit(PaneCommand::Split { stacked: true }),
            ))
            .child(menu_separator())
            .child(item("term-close", icon::CLOSE, "Close pane", |_, _, cx| {
                cx.emit(PaneCommand::ClosePane)
            }));
        Some(
            deferred(anchored().position(position).child(panel))
                .with_priority(3)
                .into_any_element(),
        )
    }
}
