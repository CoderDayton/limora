use super::{
    CodeEditor,
    core::buffer::Selection,
    input::{Copy as CopyText, Cut, Paste, SelectAll},
};
use crate::desktop::ui::components::{menu, menu_command, menu_separator};
use gpui::{prelude::*, *};

type Command = fn(&mut CodeEditor, &mut Window, &mut Context<CodeEditor>);

impl CodeEditor {
    pub(crate) fn open_context_menu(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus(window, cx);
        let byte = self.point_to_byte(event.position);
        let inside = self
            .selections()
            .iter()
            .any(|s| !s.range().is_empty() && s.range().contains(&byte));
        if !inside {
            let _ = self.buffer.set_selections(vec![Selection::caret(byte)]);
            self.notify_selection(window, cx);
        }
        self.hover.hide();
        self.completions.clear();
        self.locations = None;
        self.context_menu = Some(event.position);
        cx.stop_propagation();
        cx.notify();
    }

    pub(crate) fn context_menu_overlay(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let at = self.context_menu?;
        Some(
            deferred(
                anchored()
                    .position(at)
                    .snap_to_window_with_margin(px(8.))
                    .child(self.context_menu_panel(cx)),
            )
            .with_priority(11)
            .into_any_element(),
        )
    }

    fn context_menu_panel(&self, cx: &Context<Self>) -> impl IntoElement {
        let navigate = self.can_navigate();
        let editable = !self.options.read_only;
        let format = editable && self.can_format();
        let command = |id: &'static str, text, shortcut, enabled, run: Command| {
            menu_command(id, text, shortcut, enabled).when(enabled, |command| {
                command.on_click(cx.listener(move |this, _, window, cx| {
                    this.context_menu = None;
                    run(this, window, cx);
                    cx.notify();
                }))
            })
        };
        menu("editor-context-menu", 248.)
            .font_family(self.options.theme.popup_font.clone())
            .on_mouse_down_out(cx.listener(|this, event: &MouseDownEvent, _, cx| {
                let reopening = event.button == MouseButton::Right
                    && this.bounds.is_some_and(|b| b.contains(&event.position));
                if !reopening {
                    this.context_menu = None;
                    cx.notify();
                }
            }))
            .child(command(
                "definition",
                "Go to Definition",
                "F12",
                navigate,
                |this, _, cx| this.request_definition(cx),
            ))
            .child(command(
                "references",
                "Find References",
                "Shift+F12",
                navigate,
                |this, _, cx| this.request_references(cx),
            ))
            .child(command(
                "format",
                "Format Document",
                "Ctrl+Shift+I",
                format,
                |this, window, cx| this.format(window, cx).detach(),
            ))
            .child(menu_separator())
            .child(command(
                "cut",
                "Cut",
                "Ctrl+X",
                editable,
                |this, window, cx| this.cut(&Cut, window, cx),
            ))
            .child(command(
                "copy",
                "Copy",
                "Ctrl+C",
                true,
                |this, window, cx| this.copy(&CopyText, window, cx),
            ))
            .child(command(
                "paste",
                "Paste",
                "Ctrl+V",
                editable,
                |this, window, cx| this.paste(&Paste, window, cx),
            ))
            .child(menu_separator())
            .child(command(
                "select-all",
                "Select All",
                "Ctrl+A",
                true,
                |this, window, cx| this.select_all(&SelectAll, window, cx),
            ))
    }
}
