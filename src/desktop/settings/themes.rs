//! The app's themes: painting the chosen ones, and the folder of the user's
//! own beside `settings.json`, which is read again whenever it changes.
use super::{Settings, catalog, catalog::Item};
use crate::desktop::{
    shell::Shell,
    ui::theme::{
        self, Theme, file,
        library::{self, DARK, LIGHT, Library},
        palette::Draft,
    },
};
use anyhow::{Context as _, Result, bail};
use gpui::{Context, PathPromptOptions, Task, Window};
use limora_core::storage;
use limora_git::watch::Watch;
use serde::Deserialize;
use std::{
    fs,
    io::Write as _,
    path::{Path, PathBuf},
    time::SystemTime,
};

/// The themes there are, and what listens for changes to them.
pub(crate) struct Themes {
    pub(crate) library: Library,
    watch: Option<Watch>,
    /// When the watched folder was made: one made again needs a new watch.
    made: Option<SystemTime>,
    changed: async_channel::Sender<()>,
    heard: Option<async_channel::Receiver<()>>,
    reading: Task<()>,
}

impl Themes {
    pub(crate) fn load() -> Self {
        let (changed, heard) = async_channel::bounded(1);
        Self {
            library: read_all(),
            watch: None,
            made: None,
            changed,
            heard: Some(heard),
            reading: Task::ready(()),
        }
    }
}

/// Where the user's theme files are.
pub(crate) fn folder() -> Option<PathBuf> {
    Some(super::path()?.with_file_name("themes"))
}

fn made(folder: &Path) -> Option<SystemTime> {
    fs::metadata(folder).ok()?.created().ok()
}

fn read_all() -> Library {
    let saved = super::path()
        .and_then(|path| fs::read(path.with_file_name("schemes.json")).ok())
        .map(|bytes| schemes(&bytes))
        .unwrap_or_default();
    Library::load(folder().as_deref(), saved)
}

/// The terminal schemes `schemes.json` holds; a bad file has none.
fn schemes(bytes: &[u8]) -> Vec<Draft> {
    #[derive(Deserialize)]
    struct Scheme {
        name: String,
        background: u32,
        foreground: u32,
        cursor: u32,
        selection: Option<u32>,
        ansi: [u32; 16],
    }
    serde_json::from_slice::<Vec<Scheme>>(bytes)
        .unwrap_or_default()
        .into_iter()
        .map(|scheme| Draft {
            name: scheme.name,
            background: Some(scheme.background),
            foreground: Some(scheme.foreground),
            cursor: Some(scheme.cursor),
            selection: scheme.selection,
            ansi: scheme.ansi.map(Some),
            ..Draft::default()
        })
        .collect()
}

/// The setting that names a mode's theme.
pub(crate) fn slot(light: bool) -> &'static Item {
    if light {
        &catalog::SCHEME_LIGHT
    } else {
        &catalog::SCHEME
    }
}

/// The theme chosen for a mode; one that is gone shows the mode's own.
pub(crate) fn chosen(settings: &Settings, library: &Library, light: bool) -> Theme {
    let name = settings.pref(slot(light));
    library.chosen(name.as_str().unwrap_or_default(), light)
}

/// Paint with the chosen theme; whether that changed anything.
pub(crate) fn paint(settings: &Settings, library: &Library, system_light: bool) -> bool {
    let light = settings.light(system_light);
    let terminal = chosen(settings, library, light);
    let accent = settings.accent();
    if settings.text("colors.apply_to") == "terminal" {
        let interface = library.chosen(if light { LIGHT } else { DARK }, light);
        return theme::show(&interface, &terminal, accent);
    }
    theme::show(&terminal, &terminal, accent)
}

/// Leave the terminal's colours where new sessions read them, for programs
/// that ask before a window attaches.
pub(crate) fn save_ground(root: &Path) {
    let path = root.join(crate::worker::GROUND);
    let Ok(bytes) = serde_json::to_vec(&theme::ground()) else {
        return;
    };
    if fs::read(&path).is_ok_and(|saved| saved == bytes) {
        return;
    }
    if let Err(error) = crate::desktop::replace_file(&path, &bytes, "terminal colours") {
        log::warn!("{error:#}");
    }
}

/// `name` as a file name: letters and digits, the rest one dash.
fn file_stem(name: &str) -> String {
    let mut stem = String::new();
    for char in name.chars().flat_map(char::to_lowercase) {
        if char.is_alphanumeric() {
            stem.push(char);
        } else if !stem.is_empty() && !stem.ends_with('-') {
            stem.push('-');
        }
    }
    match stem.trim_end_matches('-') {
        "" => "theme".into(),
        stem => stem.into(),
    }
}

/// Write a theme file under a free name, or find the one that already says
/// the same. A file that says something else is never replaced.
fn keep(folder: &Path, name: &str, extension: &str, text: &str) -> Result<PathBuf> {
    storage::create_folders(folder).context("create the themes folder")?;
    let stem = file_stem(name);
    for count in 1..1000 {
        let path = folder.join(match count {
            1 => format!("{stem}.{extension}"),
            count => format!("{stem}-{count}.{extension}"),
        });
        match fs::File::create_new(&path) {
            Ok(mut file) => {
                file.write_all(text.as_bytes())
                    .and_then(|()| file.sync_all())
                    .and_then(|()| storage::sync_folder(folder))
                    .context("write the theme")?;
                return Ok(path);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                if fs::read(&path).is_ok_and(|kept| kept == text.as_bytes()) {
                    return Ok(path);
                }
            }
            Err(error) => return Err(error).context("write the theme"),
        }
    }
    bail!("too many files named {stem}")
}

/// Copy every theme of `source` into `folder` as Limora files.
fn import(source: &Path, folder: &Path) -> Result<Vec<PathBuf>> {
    library::read(source)?
        .into_iter()
        .map(|mut entry| {
            if entry.draft.name == "config" {
                entry.draft.name = "Ghostty".into();
            }
            keep(folder, &entry.draft.name, "json", &file::write(&entry))
        })
        .collect()
}

/// A new theme's name: “My theme”, numbered past the ones there are.
fn free_name(library: &Library) -> String {
    let mut name = "My theme".to_owned();
    let mut count = 1;
    while library.find(&name).is_some() {
        count += 1;
        name = format!("My theme {count}");
    }
    name
}

impl Shell {
    /// Follow the themes folder: every change reads it again.
    pub(crate) fn listen_for_themes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(heard) = self.themes.heard.take() else {
            return;
        };
        cx.spawn_in(window, async move |this, cx| {
            while heard.recv().await.is_ok() {
                let read = this.update_in(cx, |this, window, cx| this.read_themes(window, cx));
                if read.is_err() {
                    break;
                }
            }
        })
        .detach();
        self.watch_themes(cx);
    }

    fn watch_themes(&mut self, cx: &mut Context<Self>) {
        let Some(folder) = folder() else {
            return;
        };
        if self.themes.watch.is_some() {
            return;
        }
        let changed = self.themes.changed.clone();
        cx.spawn(async move |this, cx| {
            let (made, watch) = cx
                .background_executor()
                .spawn(async move {
                    let made = made(&folder);
                    let watch = Watch::folder(&folder, move || {
                        let _ = changed.try_send(());
                    });
                    (made, watch.ok())
                })
                .await;
            let _ = this.update(cx, |this, _| {
                if this.themes.watch.is_none() {
                    this.themes.watch = watch;
                    this.themes.made = made;
                }
            });
        })
        .detach();
    }

    /// Without a watch, coming back to the window is when themes may have
    /// changed: the folder can be made at any time.
    pub(crate) fn check_themes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if window.is_window_active() && self.themes.watch.is_none() {
            self.read_themes(window, cx);
        }
    }

    fn read_themes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.themes.reading = cx.spawn_in(window, async move |this, cx| {
            let (library, there, made) = cx
                .background_executor()
                .spawn(async {
                    let folder = folder().filter(|folder| folder.is_dir());
                    let made = folder.as_deref().and_then(made);
                    (read_all(), folder.is_some(), made)
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                if !there || this.themes.made != made {
                    this.themes.watch = None;
                }
                if there {
                    this.watch_themes(cx);
                }
                this.use_library(library, window, cx);
            });
        });
    }

    fn use_library(&mut self, library: Library, window: &mut Window, cx: &mut Context<Self>) {
        let library = library.after(&self.themes.library);
        if self.themes.library == library {
            return;
        }
        let before = std::mem::replace(&mut self.themes.library, library);
        // A chosen theme stays chosen when its file renames it.
        let mut renamed = false;
        for slot in [slot(false), slot(true)] {
            let name = self.settings.pref(slot);
            let name = name.as_str().unwrap_or_default();
            if let Some(name) = before.renamed(name, &self.themes.library) {
                self.settings.set_pref(slot, Some(name.into()));
                renamed = true;
            }
        }
        if renamed {
            self.save_settings();
        }
        if self.apply_look(window, cx) {
            self.restyle_files(window, cx);
        }
        cx.notify();
    }

    /// Whether the theme settings are on light mode's theme.
    pub(crate) fn editing_light(&self) -> bool {
        self.settings.text("colors.editing") == "light"
    }

    /// Read the folder again and choose the theme `file` holds, for the mode
    /// being edited; the name it goes by.
    fn choose_file(
        &mut self,
        file: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        // A read already under way may have missed `file`.
        self.themes.reading = Task::ready(());
        self.use_library(read_all(), window, cx);
        self.watch_themes(cx);
        let library = &self.themes.library;
        let name = library
            .custom
            .iter()
            .find(|custom| custom.file.as_deref() == Some(file))
            .map(|custom| custom.theme.name.clone())?;
        let slot = slot(self.editing_light());
        self.change_pref(slot, Some(name.clone().into()), window, cx);
        Some(name)
    }

    /// Pick a theme file of any known kind, keep it and choose it.
    pub(crate) fn import_theme(
        &mut self,
        key: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Import".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let picked = match picked.await {
                Ok(Ok(paths)) => Ok(paths.and_then(|paths| paths.into_iter().next())),
                Ok(Err(error)) => Err(format!("File picker unavailable: {error:#}")),
                Err(_) => Ok(None),
            };
            let _ = this.update_in(cx, |this, window, cx| {
                let note = match picked {
                    Ok(Some(path)) => this.finish_import(&path, window, cx),
                    Ok(None) => return,
                    Err(error) => error,
                };
                this.settings_ui.note = Some((key, note, None));
                cx.notify();
            });
        })
        .detach();
    }

    /// Import `path`; returns what to tell the user.
    fn finish_import(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> String {
        let kept = folder()
            .context("no config directory")
            .and_then(|folder| import(path, &folder));
        let files = match kept {
            Ok(files) => files,
            Err(error) => return format!("Could not import {}: {error:#}", path.display()),
        };
        let name = files
            .first()
            .and_then(|file| self.choose_file(file, window, cx));
        match (name, files.len()) {
            (Some(name), 0 | 1) => format!("Imported {name}"),
            (Some(name), count) => format!("Imported {count} themes, using {name}"),
            (None, _) => "Imported, but it did not load".into(),
        }
    }

    /// Start a theme from the one in use and open its file.
    pub(crate) fn new_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        let folder = folder().context("no config directory")?;
        let from = chosen(&self.settings, &self.themes.library, self.editing_light());
        let name = free_name(&self.themes.library);
        let file = keep(&folder, &name, "jsonc", &file::starter(&from, &name))?;
        self.choose_file(&file, window, cx);
        self.open_theme(&file, window, cx);
        Ok(())
    }

    /// A theme's file in an editor tab, the settings closed over it.
    pub(crate) fn open_theme(&mut self, file: &Path, window: &mut Window, cx: &mut Context<Self>) {
        self.close_dialog(window, cx);
        self.open_file(file, None, None, None, window, cx);
    }

    pub(crate) fn show_themes_folder(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let folder = folder().context("no config directory")?;
        fs::create_dir_all(&folder).context("create the themes folder")?;
        self.watch_themes(cx);
        cx.open_with_system(&folder);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::ui::theme::{contrast, rgb8};
    use core::prelude::v1::test;

    #[test]
    fn schemes_kept_before_theme_files_still_load() {
        let ansi: Vec<u32> = (0..16).collect();
        let text = serde_json::json!([{
            "name": "Mine", "background": 0x101418, "foreground": 0xffffff,
            "cursor": 0xff0000, "selection": null, "ansi": ansi,
        }]);
        let library = Library::load(None, schemes(text.to_string().as_bytes()));
        let terminal = library.find("Mine").unwrap().terminal;
        assert_eq!(terminal.background, 0x101418);
        assert_eq!(terminal.cursor, 0xff0000);
        assert_eq!(terminal.ansi[15], 15);
        assert!(schemes(b"nonsense").is_empty());
    }

    #[test]
    fn each_mode_has_its_theme_and_a_lost_one_falls_back() {
        let mut settings = Settings::default();
        let library = Library::default();
        assert_eq!(chosen(&settings, &library, false).name, DARK);
        let light = chosen(&settings, &library, true);
        assert_eq!(light.name, LIGHT);
        // Bright white is the palest; programs draw it as an accent.
        let ground = rgb8(light.terminal.background);
        for (index, ansi) in light.terminal.ansi.into_iter().enumerate() {
            let ratio = contrast(rgb8(ansi), ground);
            assert!(
                ratio >= if index == 15 { 3. } else { 4.5 },
                "{index}: {ratio:.2}"
            );
        }
        settings.set_pref(slot(false), Some("Nord".into()));
        assert_eq!(chosen(&settings, &library, false).name, "Nord");
        assert_eq!(chosen(&settings, &library, true).name, LIGHT);
        settings.set_pref(slot(false), Some("Deleted".into()));
        assert_eq!(chosen(&settings, &library, false).name, DARK);
    }

    #[test]
    fn an_import_never_replaces_another_theme() {
        let dir = tempfile::tempdir().unwrap();
        let (source, themes) = (dir.path().join("My Colors!"), dir.path().join("themes"));
        fs::write(&source, "background = #101418\n").unwrap();
        let first = import(&source, &themes).unwrap();
        assert_eq!(first, [themes.join("my-colors.json")]);
        assert_eq!(import(&source, &themes).unwrap(), first, "the same again");
        fs::write(&source, "background = #000000\n").unwrap();
        assert_eq!(
            import(&source, &themes).unwrap(),
            [themes.join("my-colors-2.json")]
        );
        let library = Library::load(Some(&themes), Vec::new());
        assert_eq!(library.custom.len(), 2);
        assert!(library.problems.is_empty());
        fs::write(&source, "font-size = 13\n").unwrap();
        assert!(import(&source, &themes).is_err());
    }

    #[test]
    fn an_imported_family_keeps_what_each_theme_extends() {
        let dir = tempfile::tempdir().unwrap();
        let (source, themes) = (dir.path().join("pair.json"), dir.path().join("themes"));
        let text = r##"{"themes": [
            {"name": "One", "extends": "Nord", "accent": "#ffcc00"},
            {"name": "Two", "extends": "One", "cursor": "#ff0000"}
        ]}"##;
        fs::write(&source, text).unwrap();
        assert_eq!(import(&source, &themes).unwrap().len(), 2);
        let library = Library::load(Some(&themes), Vec::new());
        let nord = library.find("Nord").unwrap();
        let two = library.find("Two").unwrap();
        assert_eq!(two.terminal.background, nord.terminal.background);
        assert_eq!(two.terminal.cursor, 0xff0000);
    }

    #[test]
    fn a_new_theme_gets_a_free_name_and_file() {
        let taken = Draft {
            name: "My theme".into(),
            background: Some(0),
            ..Draft::default()
        };
        let library = Library::load(None, vec![taken]);
        assert_eq!(free_name(&Library::default()), "My theme");
        assert_eq!(free_name(&library), "My theme 2");
        assert_eq!(file_stem("Rosé Pine / Moon"), "rosé-pine-moon");
        assert_eq!(file_stem("../../etc"), "etc");
        assert_eq!(file_stem("★"), "theme");
    }
}
