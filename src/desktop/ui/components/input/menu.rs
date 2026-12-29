//! The input's right-click menu: Cut, Copy, Paste and Select All.
use super::state::{Copy as CopyText, Cut, InputState, Paste, SelectAll};
use crate::desktop::{
    platform::keys::keys,
    ui::{
        components::{menu, menu_command, menu_separator},
        theme,
    },
};
use gpui::{prelude::*, *};

type Command = fn(&mut InputState, &mut Window, &mut Context<InputState>);

const WIDTH: f32 = 200.;
/// Above the dialogs, which are layers of their own.
const LAYER: usize = 11;

pub(super) fn overlay(state: &Entity<InputState>, window: &Window, cx: &App) -> Option<AnyElement> {
    let input = state.read(cx);
    let at = input.menu?;
    let selected = !input.selection().range().is_empty();
    let filled = !input.is_empty();
    let clipboard = cx
        .read_from_clipboard()
        .and_then(|item| item.text())
        .is_some_and(|text| !text.is_empty());
    let command = |id: &'static str, text, shortcut, enabled, run: Command| {
        menu_command(id, text, shortcut, enabled).when(enabled, |command| {
            command.on_click(window.listener_for(state, move |input, _, window, cx| {
                input.close_menu(cx);
                run(input, window, cx);
            }))
        })
    };
    let panel = menu("input-menu", WIDTH)
        .font_family(theme::look::font())
        .cursor_default()
        .on_mouse_down_out(window.listener_for(state, |input, _, _, cx| input.close_menu(cx)))
        .child(command(
            "cut",
            "Cut",
            keys("Cmd+X", "Ctrl+X"),
            selected,
            |input, window, cx| input.cut(&Cut, window, cx),
        ))
        .child(command(
            "copy",
            "Copy",
            keys("Cmd+C", "Ctrl+C"),
            selected,
            |input, window, cx| input.copy(&CopyText, window, cx),
        ))
        .child(command(
            "paste",
            "Paste",
            keys("Cmd+V", "Ctrl+V"),
            clipboard,
            |input, window, cx| input.paste(&Paste, window, cx),
        ))
        .child(menu_separator())
        .child(command(
            "select-all",
            "Select All",
            keys("Cmd+A", "Ctrl+A"),
            filled,
            |input, window, cx| input.select_all(&SelectAll, window, cx),
        ));
    Some(
        deferred(
            anchored()
                .position(at)
                .snap_to_window_with_margin(px(8.))
                .child(panel),
        )
        .with_priority(LAYER)
        .into_any_element(),
    )
}
