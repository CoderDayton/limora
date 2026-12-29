//! Optional native GPUI desktop, attached to the independent core.
mod agents;
mod bench;
pub mod editor;
mod files;
mod float;
mod git;
mod github;
mod logger;
mod platform;
#[cfg(target_os = "macos")]
pub(crate) use platform::finder;
mod sessions;
mod settings;
mod shell;
mod sidebar;
mod spaces;
mod status_bar;
mod tabs;
mod terminal;
mod ui;
mod updates;
mod usage;
mod views;
mod workspace;

use anyhow::{Context as _, Result};
use gpui::{Bounds, TitlebarOptions, WindowBounds, WindowOptions, prelude::*, px, size};
use std::io::Write as _;
use std::path::{Path, PathBuf};

/// Replace `path` with `bytes`, on disk when this returns. A power cut leaves
/// the old file or the new one, whole.
fn replace_file(path: &Path, bytes: &[u8], what: &str) -> Result<()> {
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(".tmp");
    let temporary = PathBuf::from(temporary);
    std::fs::File::create(&temporary)
        .and_then(|mut file| {
            file.write_all(bytes)?;
            file.sync_all()
        })
        .with_context(|| format!("write {what}"))?;
    std::fs::rename(&temporary, path)
        .and_then(|()| match path.parent() {
            Some(folder) => limora_core::storage::sync_folder(folder),
            None => Ok(()),
        })
        .with_context(|| format!("replace {what}"))
}

/// Save the space a launch for `folder` opens and return its canonical
/// path. `home` is the launcher's folder: it reopens the last open space.
pub fn launch_space(root: &Path, folder: &Path, home: Option<&Path>) -> Result<std::path::PathBuf> {
    shell::launch_space(root, folder, home)
}

/// Show the space `folder` in the root's open window. False when no window
/// answers.
pub fn show_folder(root: &Path, folder: &Path) -> bool {
    shell::hand_off(root, &shell::Message::Folder(folder.to_owned()))
}

/// Bring back the saved layout's sessions whose workers died, such as with
/// a reboot, in their own panes. Only while no window is open.
pub fn revive_saved(root: &Path) {
    sessions::revive::saved_sessions(root)
}

/// Apply On launch and Reconnect running sessions to the saved layout for a
/// launch opening `folder`. Only while no window is open.
pub fn apply_startup(root: &Path, folder: &Path) {
    sessions::startup::apply(root, folder)
}

/// The command a new pane runs, as New terminals says; empty for `$SHELL`.
pub fn new_pane_command() -> Vec<String> {
    sessions::new_pane_command(&settings::load())
}

/// Keep the agents' session hooks as the setting says, off the caller's
/// thread.
pub fn sync_agent_hooks() {
    agents::hooks::apply(settings::load().flag("agents.resume"));
}

/// The live session a new window should open for `folder`; `None` when a
/// shell has to start there.
pub fn folder_session(root: &Path, folder: &Path) -> Option<String> {
    shell::folder_session(root, folder)
}

/// Open the window on `selector`, a session of the space `folder`.
pub fn run(root: &Path, selector: &str, folder: &Path) -> Result<()> {
    let root = root.canonicalize()?;
    let folder = folder.to_owned();
    // One window per root: an open one shows the session instead.
    if shell::hand_off(&root, &shell::Message::Session(selector.to_owned())) {
        return Ok(());
    }
    logger::init(&settings::load().text("advanced.log_level"));
    #[cfg(target_os = "macos")]
    platform::raise_open_files();
    let selector = selector.to_owned();
    let failure = std::rc::Rc::new(std::cell::RefCell::new(None));
    let failed = failure.clone();
    gpui_platform::application()
        .with_assets(ui::icons::Assets)
        .run(move |cx| {
            if let Err(error) = cx.text_system().add_fonts(ui::fonts::all()) {
                eprintln!("limora: bundled fonts not loaded: {error:#}");
            }
            #[cfg(target_os = "macos")]
            platform::menu::install(cx);
            #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
            cx.on_system_notification_response(|clicked, cx| {
                let shell = cx
                    .windows()
                    .into_iter()
                    .find_map(|window| window.downcast::<shell::Shell>());
                if let Some(shell) = shell {
                    let _ = shell.update(cx, |shell, window, cx| {
                        shell.open_from_notice(clicked.tag.to_string(), None, window, cx)
                    });
                }
            });
            let saved = shell::Saved::load(&root).opening(&folder);
            let bounds = saved.bounds(cx).unwrap_or_else(|| {
                WindowBounds::Windowed(Bounds::centered(None, size(px(1440.), px(880.)), cx))
            });
            let opening = cx.open_window(
                WindowOptions {
                    window_bounds: Some(bounds),
                    titlebar: Some(TitlebarOptions {
                        title: Some("Limora".into()),
                        // Only a Mac reads these: its buttons sit in the app's top row.
                        appears_transparent: platform::keys::MAC,
                        traffic_light_position: platform::keys::MAC
                            .then(|| gpui::point(px(16.), px(17.))),
                    }),
                    app_owns_titlebar_drag: platform::keys::MAC,
                    // The app draws its own title bar and window controls. Asked for
                    // at open: turning the system's off later can shrink the window.
                    window_decorations: Some(gpui::WindowDecorations::Client),
                    // Matches `assets/limora.desktop`, so docks show the app icon.
                    app_id: Some("limora".into()),
                    ..Default::default()
                },
                move |window, cx| cx.new(|cx| shell::Shell::new(root, selector, saved, window, cx)),
            );
            cx.spawn(async move |cx| match opening.await {
                Ok(_) => cx.update(|cx| cx.activate(true)),
                Err(error) => {
                    *failed.borrow_mut() = Some(error);
                    cx.update(|cx| cx.quit());
                }
            })
            .detach();
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    // X11 runs close callbacks while its client state is borrowed;
                    // quitting inline re-borrows it and panics. Quit on the next turn.
                    cx.spawn(async |cx| {
                        cx.update(|cx| cx.quit());
                    })
                    .detach();
                }
            })
            .detach();
        });
    if let Some(error) = failure.borrow_mut().take() {
        return Err(error);
    }
    Ok(())
}
