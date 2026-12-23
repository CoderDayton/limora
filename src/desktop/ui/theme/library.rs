//! Every theme there is: the built-in ones, from `assets/themes`, and the
//! user's own, from the themes folder.
use super::{
    file::Entry,
    foreign,
    palette::{Draft, Theme},
};
use anyhow::{Context as _, Result, bail};
use std::{
    collections::HashMap,
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::LazyLock,
};

pub const DARK: &str = "Limora Dark";
pub const LIGHT: &str = "Limora Light";
const MAX_BYTES: u64 = 1 << 20;
const MAX_FILES: usize = 256;
/// Themes a chain of `extends` may pass through.
const MAX_DEPTH: usize = 8;
const EXTENSIONS: [&str; 7] = ["json", "jsonc", "yaml", "yml", "conf", "toml", "theme"];

macro_rules! bundled {
    ($($name:literal),+ $(,)?) => {
        &[$(($name, include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"), "/assets/themes/", $name, ".json"
        )))),+]
    };
}

/// In the order the picker shows them.
const BUNDLED: &[(&str, &str)] = bundled![
    "limora",
    "tokyo-night",
    "catppuccin",
    "gruvbox",
    "rose-pine",
    "kanagawa",
    "nord",
    "solarized",
    "dracula",
    "everforest",
    "one",
    "github",
    "ayu",
    "night-owl",
    "flexoki",
    "iceberg",
    "monokai-pro",
    "vesper",
];

struct BuiltIn {
    entries: Vec<Entry>,
    themes: Vec<Theme>,
}

static BUILT_IN: LazyLock<BuiltIn> = LazyLock::new(|| {
    let mut entries = Vec::new();
    for (name, text) in BUNDLED {
        match foreign::parse(text, name) {
            Ok(found) => entries.extend(found),
            Err(error) => log::error!("bundled theme {name}: {error:#}"),
        }
    }
    let themes = entries
        .iter()
        .filter_map(|entry| resolve(entry, &entries, &[]).ok())
        .map(|draft| draft.build())
        .collect();
    BuiltIn { entries, themes }
});

pub fn built_in() -> &'static [Theme] {
    &BUILT_IN.themes
}

/// Limora Dark, painted until a theme is chosen.
pub fn default_theme() -> Theme {
    built_in()
        .iter()
        .find(|theme| theme.name == DARK)
        .cloned()
        .unwrap_or_else(|| Draft::default().build())
}

/// One of the user's own themes.
#[derive(Clone, Debug, PartialEq)]
pub struct Custom {
    pub theme: Theme,
    /// `None` for a scheme kept in `schemes.json`.
    pub file: Option<PathBuf>,
}

/// A theme file that did not load, and why.
#[derive(Clone, Debug, PartialEq)]
pub struct Problem {
    pub file: PathBuf,
    pub error: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Library {
    pub custom: Vec<Custom>,
    pub problems: Vec<Problem>,
}

impl Library {
    /// The user's themes: those in `folder`, then the schemes of `saved`
    /// whose names no file takes.
    pub fn load(folder: Option<&Path>, saved: Vec<Draft>) -> Self {
        let mut library = Self::default();
        let mut found: Vec<(Option<PathBuf>, Entry)> = Vec::new();
        for file in folder.map(files).unwrap_or_default() {
            match read(&file) {
                Ok(entries) => {
                    found.extend(entries.into_iter().map(|entry| (Some(file.clone()), entry)))
                }
                Err(error) => library.problems.push(Problem {
                    error: format!("{error:#}"),
                    file,
                }),
            }
        }
        for draft in saved {
            if !found
                .iter()
                .any(|(_, entry)| entry.draft.name == draft.name)
            {
                found.push((None, draft.into()));
            }
        }
        let entries: Vec<Entry> = found.iter().map(|(_, entry)| entry.clone()).collect();
        let mut taken: HashMap<String, usize> = built_in()
            .iter()
            .map(|theme| (theme.name.clone(), 1))
            .collect();
        for (file, entry) in found {
            let mut theme = match resolve(&entry, &BUILT_IN.entries, &entries) {
                Ok(draft) => draft.build(),
                Err(error) => {
                    if let Some(file) = file {
                        let error = format!("“{}”: {error:#}", entry.draft.name);
                        library.problems.push(Problem { file, error });
                    }
                    continue;
                }
            };
            // Settings name a theme, so each name is one theme.
            let name = theme.name.clone();
            while taken.contains_key(&theme.name) {
                let count = taken.entry(name.clone()).or_insert(1);
                *count += 1;
                theme.name = format!("{name} ({count})");
            }
            taken.insert(theme.name.clone(), 1);
            library.custom.push(Custom { theme, file });
        }
        library
    }

    /// This library, read after `before`: a file that stopped loading keeps
    /// the themes it had until it loads again.
    pub fn after(mut self, before: &Self) -> Self {
        for custom in &before.custom {
            let broken = (self.problems.iter())
                .any(|problem| custom.file.as_deref() == Some(problem.file.as_path()));
            if broken && self.find(&custom.theme.name).is_none() {
                self.custom.push(custom.clone());
            }
        }
        self.custom
            .sort_by(|a, b| (a.file.is_none(), &a.file).cmp(&(b.file.is_none(), &b.file)));
        self
    }

    /// What the theme called `name` is called in `newer`, when its file now
    /// gives it another name.
    pub fn renamed(&self, name: &str, newer: &Self) -> Option<String> {
        if newer.find(name).is_some() {
            return None;
        }
        let custom = self
            .custom
            .iter()
            .find(|custom| custom.theme.name == name)?;
        let file = custom.file.as_deref()?;
        let names = |library: &Self| -> Vec<String> {
            (library.custom.iter())
                .filter(|custom| custom.file.as_deref() == Some(file))
                .map(|custom| custom.theme.name.clone())
                .collect()
        };
        let (old, mut new) = (names(self), names(newer));
        let at = old.iter().position(|old| old == name)?;
        (old.len() == new.len()).then(|| new.swap_remove(at))
    }

    pub fn find(&self, name: &str) -> Option<&Theme> {
        self.custom
            .iter()
            .map(|custom| &custom.theme)
            .chain(built_in())
            .find(|theme| theme.name == name)
    }

    /// The theme called `name`, or the default for the mode.
    pub fn chosen(&self, name: &str, light: bool) -> Theme {
        self.find(name)
            .or_else(|| self.find(if light { LIGHT } else { DARK }))
            .cloned()
            .unwrap_or_else(default_theme)
    }
}

/// A folder's theme files, by name.
fn files(folder: &Path) -> Vec<PathBuf> {
    let Ok(listed) = fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = listed
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            let hidden = path
                .file_name()
                .is_none_or(|name| name.to_string_lossy().starts_with('.'));
            // Ghostty's own themes have no extension.
            let known = path.extension().is_none_or(|extension| {
                EXTENSIONS
                    .iter()
                    .any(|known| extension.eq_ignore_ascii_case(known))
            });
            !hidden && known && path.is_file()
        })
        .collect();
    files.sort();
    files.truncate(MAX_FILES);
    files
}

/// The themes in one file.
pub fn read(path: &Path) -> Result<Vec<Entry>> {
    if !fs::metadata(path).context("unreadable file")?.is_file() {
        bail!("not a file");
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .context("unreadable file")?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .context("unreadable file")?;
    if bytes.len() as u64 > MAX_BYTES {
        bail!("larger than 1 MB");
    }
    let text = String::from_utf8(bytes).ok().context("not a text file")?;
    let stem = path
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default();
    foreign::parse(&text, &stem)
}

/// What `entry` says over what it extends. A theme may extend a built-in of
/// its own name; otherwise the user's come first.
fn resolve(entry: &Entry, built_in: &[Entry], custom: &[Entry]) -> Result<Draft> {
    let mut chain = vec![entry];
    while let Some(base) = &chain[chain.len() - 1].extends {
        if chain.len() > MAX_DEPTH {
            bail!("extends more than {MAX_DEPTH} themes in a row");
        }
        let named = |entry: &&Entry| entry.draft.name == *base;
        let own = chain[chain.len() - 1].draft.name == *base;
        let found = custom
            .iter()
            .filter(|_| !own)
            .find(named)
            .or_else(|| built_in.iter().find(named))
            .with_context(|| format!("extends “{base}”, which does not exist"))?;
        if chain
            .iter()
            .any(|seen| std::ptr::eq(*seen, found) || *seen == found)
        {
            bail!("extends itself through “{base}”");
        }
        chain.push(found);
    }
    let mut chain = chain.into_iter().rev();
    let root = chain.next().map(|entry| entry.draft.clone());
    Ok(chain.fold(root.unwrap_or_default(), |base, entry| {
        entry.draft.clone().over(&base)
    }))
}

#[cfg(test)]
mod tests {
    use super::{
        super::{
            READS, contrast,
            file::{starter, write},
            palette::Slot,
            rgb8,
        },
        *,
    };
    use crate::terminal::{DEFAULT_BACKGROUND, DEFAULT_FOREGROUND};

    fn ratio(theme: &Theme, text: Slot, on: Slot) -> f32 {
        contrast(rgb8(theme.get(text)), rgb8(theme.get(on)))
    }

    #[test]
    fn every_bundled_theme_loads_under_its_own_name() {
        let mut names: Vec<&str> = Vec::new();
        for (name, text) in BUNDLED {
            let entries = foreign::parse(text, name).unwrap_or_else(|e| panic!("{name}: {e:#}"));
            for entry in &entries {
                assert!(!entry.draft.author.is_empty(), "{}", entry.draft.name);
                assert!(
                    entry.extends.is_some() || entry.draft.ansi.iter().all(Option::is_some),
                    "{} leaves out terminal colors",
                    entry.draft.name
                );
            }
        }
        for theme in built_in() {
            assert!(!names.contains(&theme.name.as_str()), "{}", theme.name);
            names.push(&theme.name);
        }
        assert_eq!(names.len(), BUILT_IN.entries.len());
        // Names settings files may already hold.
        for name in [
            DARK,
            LIGHT,
            "Tokyo Night",
            "Gruvbox",
            "Catppuccin Mocha",
            "Solarized Dark",
            "Nord",
            "Dracula",
        ] {
            assert!(names.contains(&name), "{name}");
        }
    }

    #[test]
    fn limora_dark_paints_the_terminal_defaults() {
        let terminal = default_theme().terminal;
        assert_eq!(terminal.background, DEFAULT_BACKGROUND);
        assert_eq!(terminal.foreground, DEFAULT_FOREGROUND);
    }

    #[test]
    fn limoras_own_themes_are_exact() {
        use Slot::*;
        #[rustfmt::skip]
        let colors = [
            (Chrome, 0x111215, 0xeceef2), (App, 0x131417, 0xf0f1f5),
            (Pane, 0x18191c, 0xf6f7f9), (Backdrop, 0x1d1e22, 0xfbfbfd),
            (Raised, 0x232429, 0xe5e7ee), (MenuGround, 0x0e0f12, 0xeceef2),
            (MenuCard, 0x17181c, 0xfdfdfe), (MenuHover, 0x25262d, 0xebedf3),
            (MenuPress, 0x2d2e36, 0xdfe2ea), (Border, 0x34353c, 0xd3d6df),
            (Text, 0xeaeaec, 0x16171c), (Subtle, 0xc0c1c8, 0x383a45),
            (Muted, 0x8a8b93, 0x5f626e), (Faint, 0x5a5b63, 0x81848f),
            (Accent, 0xb3a4f7, 0x654ee2), (Warm, 0xe8c15a, 0x806307),
            (Slot::Ok, 0x9fd7a0, 0x24763e), (Warn, 0xe0b070, 0x945810),
            (Recovered, 0x7fa8d9, 0x2b67a5), (Danger, 0xf28fad, 0xb92e59),
            (Selection, 0x3b3760, 0xd9d2fb), (Function, 0x8fb4f2, 0x2f63b8),
            (Str, 0xa6dba0, 0x2f7d3a), (Number, 0xf2d48f, 0x8a6a00),
            (Keyword, 0xc6a5f2, 0x7a3fc2), (TypeName, 0x8fd9d0, 0x1f7f75),
            (Constant, 0xf7a8c0, 0xb3305a),
        ];
        let library = Library::default();
        let (dark, light) = (library.chosen(DARK, false), library.chosen(LIGHT, true));
        for (slot, on_dark, on_light) in colors {
            assert_eq!(dark.get(slot), on_dark, "{slot:?} {:06x}", dark.get(slot));
            assert_eq!(
                light.get(slot),
                on_light,
                "{slot:?} {:06x}",
                light.get(slot)
            );
        }
    }

    #[test]
    fn every_built_in_theme_reads_on_every_surface() {
        use Slot::*;
        let mut poor = Vec::new();
        for theme in built_in() {
            // Limora Dark is a touch softer.
            let (least, faint) = if theme.name == DARK {
                (4.4, 2.2)
            } else {
                (READS - 0.01, 2.95)
            };
            let mut check = |text: Slot, on: Slot, least: f32| {
                let ratio = ratio(theme, text, on);
                if ratio < least {
                    poor.push(format!("{}: {text:?} on {on:?} {ratio:.2}", theme.name));
                }
            };
            for on in [Chrome, App, Pane, Backdrop, MenuGround, MenuCard, MenuHover] {
                for text in [
                    Text, Subtle, Muted, Accent, Warm, Ok, Warn, Recovered, Danger,
                ] {
                    check(text, on, least);
                }
                check(Faint, on, faint);
            }
            for on in [Raised, MenuPress, Selection] {
                check(Text, on, READS);
            }
            for syntax in [Comment, Str, Number, Keyword, Function, TypeName, Constant] {
                check(syntax, Pane, 3.);
            }
        }
        assert!(poor.is_empty(), "{poor:#?}");
    }

    #[test]
    fn a_theme_written_out_reads_back_the_same() {
        for theme in built_in() {
            let entries = foreign::parse(&starter(theme, &theme.name), "x").unwrap();
            let mut again = entries[0].draft.build();
            again.author.clone_from(&theme.author);
            assert_eq!(again, *theme);
        }
        let draft = Draft {
            name: "Partial".into(),
            background: Some(0x101010),
            ..Draft::default()
        };
        let entry = Entry::from(draft);
        assert_eq!(foreign::parse(&write(&entry), "x").unwrap(), [entry]);
    }

    fn folder(files: &[(&str, &str)]) -> tempfile::TempDir {
        let folder = tempfile::tempdir().unwrap();
        for (name, text) in files {
            fs::write(folder.path().join(name), text).unwrap();
        }
        folder
    }

    #[test]
    fn a_folder_of_themes_loads_and_reports_the_bad_ones() {
        let folder = folder(&[
            ("a.json", r##"{"name": "Mine", "background": "#101418"}"##),
            (
                "b.json",
                r##"{"name": "Bad", "ui": {"sidbar": "#101418"}}"##,
            ),
            ("c.json", "{\n  oops\n}"),
            ("d.json", r##"{"name": "Nord", "background": "#000000"}"##),
            ("e", "background = #fafafa\n"),
            ("notes.md", "background = #000000"),
            (".hidden.json", "{"),
        ]);
        let library = Library::load(Some(folder.path()), Vec::new());
        let names: Vec<&str> = library
            .custom
            .iter()
            .map(|custom| custom.theme.name.as_str())
            .collect();
        // A built-in's name stays the built-in's.
        assert_eq!(names, ["Mine", "Nord (2)", "e"]);
        assert!(library.find("e").unwrap().light);
        assert!(!library.find("Mine").unwrap().light);
        let errors: Vec<&str> = library.problems.iter().map(|p| p.error.as_str()).collect();
        assert_eq!(errors.len(), 2);
        assert!(errors[0].contains("ui.sidbar"), "{errors:?}");
        assert!(errors[1].contains("line 2"), "{errors:?}");
        // A chosen theme that is gone falls back to the mode's own.
        assert_eq!(library.chosen("Gone", true).name, LIGHT);
        assert_eq!(library.chosen("Gone", false).name, DARK);
    }

    #[test]
    fn an_edited_file_keeps_its_theme_through_errors_and_renames() {
        let folder = folder(&[
            ("a.json", r##"{"name": "Mine", "background": "#101418"}"##),
            ("b.json", r##"{"name": "Other", "background": "#000000"}"##),
        ]);
        let load = || Library::load(Some(folder.path()), Vec::new());
        let write = |text: &str| fs::write(folder.path().join("a.json"), text).unwrap();
        let first = load();
        write("{\"name\": ");
        let broken = load().after(&first);
        assert_eq!(broken.custom, first.custom);
        assert_eq!(broken.problems.len(), 1);
        write(r##"{"name": "Ours", "background": "#101418"}"##);
        let renamed = load().after(&broken);
        assert!(renamed.problems.is_empty() && renamed.find("Mine").is_none());
        assert_eq!(broken.renamed("Mine", &renamed).as_deref(), Some("Ours"));
        assert_eq!(broken.renamed("Other", &renamed), None);
        fs::remove_file(folder.path().join("a.json")).unwrap();
        let gone = load().after(&renamed);
        assert!(gone.find("Ours").is_none());
        assert_eq!(renamed.renamed("Ours", &gone), None);
    }

    #[test]
    fn extending_keeps_the_base_and_works_surfaces_out_again() {
        let folder = folder(&[
            (
                "a.json",
                r##"{"name": "Loud", "extends": "Nord", "accent": "#ffcc00"}"##,
            ),
            (
                "b.json",
                r##"{"name": "Deep", "extends": "Limora Dark", "background": "#000814"}"##,
            ),
            ("c.json", r#"{"name": "Loop", "extends": "Pool"}"#),
            ("d.json", r#"{"name": "Pool", "extends": "Loop"}"#),
            ("e.json", r#"{"name": "Lost", "extends": "Nowhere"}"#),
            (
                "f.json",
                r##"{"name": "Dracula", "extends": "Dracula", "cursor": "#ff0000"}"##,
            ),
        ]);
        let library = Library::load(Some(folder.path()), Vec::new());
        let nord = library.find("Nord").unwrap();
        let loud = library.find("Loud").unwrap();
        assert_eq!(loud.get(Slot::Accent), 0xffcc00);
        assert_eq!(loud.terminal.ansi, nord.terminal.ansi);
        let (deep, dark) = (library.find("Deep").unwrap(), default_theme());
        assert_eq!(deep.get(Slot::Backdrop), 0x000814);
        assert_ne!(deep.get(Slot::Chrome), dark.get(Slot::Chrome));
        assert_eq!(
            library.find("Dracula (2)").unwrap().terminal.cursor,
            0xff0000
        );
        assert_eq!(library.problems.len(), 3, "{:?}", library.problems);
    }

    #[test]
    fn saved_schemes_stay_unless_a_file_takes_the_name() {
        let saved = |name: &str| Draft {
            name: name.into(),
            background: Some(0x123456),
            ..Draft::default()
        };
        let folder = folder(&[("a.json", r##"{"name": "Mine", "background": "#101418"}"##)]);
        let library = Library::load(
            Some(folder.path()),
            vec![saved("Mine"), saved("Nord (imported)")],
        );
        assert_eq!(library.custom.len(), 2);
        assert_eq!(library.find("Mine").unwrap().terminal.background, 0x101418);
        let kept = library.find("Nord (imported)").unwrap();
        assert_eq!(kept.terminal.background, 0x123456);
    }
}
