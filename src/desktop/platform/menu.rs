//! The macOS menu bar. Cmd+Q, Cmd+H and Cmd+M exist only as menu items.
use crate::desktop::shell::Shell;
use gpui::{App, KeyBinding, Menu, MenuItem, actions};

actions!(limora, [Hide, HideOthers, ShowAll, Minimize, Quit]);

pub(crate) fn install(cx: &mut App) {
    cx.on_action(|_: &Hide, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
    cx.on_action(|_: &Minimize, cx| {
        if let Some(window) = cx.active_window() {
            let _ = window.update(cx, |_, window, _| window.minimize_window());
        }
    });
    // The window's own close asks about unsaved files first.
    cx.on_action(|_: &Quit, cx| {
        let shell = cx
            .windows()
            .into_iter()
            .find_map(|window| window.downcast::<Shell>());
        match shell {
            // Deferred: the window is borrowed while its key is handled.
            Some(shell) => cx.defer(move |cx| {
                let _ = shell.update(cx, |shell, window, cx| shell.close_window(window, cx));
            }),
            None => cx.quit(),
        }
    });
    cx.bind_keys([
        KeyBinding::new("cmd-h", Hide, None),
        KeyBinding::new("cmd-alt-h", HideOthers, None),
        KeyBinding::new("cmd-m", Minimize, None),
        KeyBinding::new("cmd-q", Quit, None),
    ]);
    let menu = |name: &'static str, items| Menu {
        name: name.into(),
        items,
        disabled: false,
    };
    cx.set_menus([
        menu(
            "Limora",
            vec![
                MenuItem::action("Hide Limora", Hide),
                MenuItem::action("Hide Others", HideOthers),
                MenuItem::action("Show All", ShowAll),
                MenuItem::separator(),
                MenuItem::action("Quit Limora", Quit),
            ],
        ),
        menu("Window", vec![MenuItem::action("Minimize", Minimize)]),
    ]);
}
