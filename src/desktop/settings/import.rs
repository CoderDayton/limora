//! Terminal colour schemes imported from Ghostty configs and Warp (YAML)
//! themes, kept in `schemes.json` beside `settings.json`.
use super::{Settings, catalog};
use crate::desktop::{shell::Shell, ui::theme};
use crate::terminal::surface::Colors;
use anyhow::{Context as _, Result, bail};
use ghostty_vt::style::RgbColor;
use gpui::{Context, PathPromptOptions, Window};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
};

const MAX_BYTES: u64 = 1 << 20;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Scheme {
    pub name: String,
    pub background: u32,
    pub foreground: u32,
    pub cursor: u32,
    pub selection: Option<u32>,
    pub ansi: [u32; 16],
}

#[derive(Clone, Copy)]
pub(crate) enum Format {
    Ghostty,
    Yaml,
}

impl Scheme {
    /// Name, background, foreground and accent, as a built-in scheme card has.
    pub fn card(&self) -> (&str, u32, u32, u32) {
        (&self.name, self.background, self.foreground, self.ansi[4])
    }

    fn colors(&self) -> Colors {
        let rgb8 = |value: u32| RgbColor {
            r: (value >> 16) as u8,
            g: (value >> 8) as u8,
            b: value as u8,
        };
        Colors {
            foreground: rgb8(self.foreground),
            background: rgb8(self.background),
            cursor: rgb8(self.cursor),
            ansi: self.ansi.map(rgb8),
        }
    }
}

fn unpack(color: RgbColor) -> u32 {
    (u32::from(color.r) << 16) | (u32::from(color.g) << 8) | u32::from(color.b)
}

/// `#rrggbb`, `rrggbb` or `#rgb`, quoted or not.
fn hex(value: &str) -> Option<u32> {
    let value = value.trim().trim_matches(['"', '\'']);
    let digits = value.strip_prefix('#').unwrap_or(value);
    if !digits.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    match digits.len() {
        6 => u32::from_str_radix(digits, 16).ok(),
        3 => {
            let short = u32::from_str_radix(digits, 16).ok()?;
            let (r, g, b) = ((short >> 8) & 0xf, (short >> 4) & 0xf, short & 0xf);
            Some(((r * 17) << 16) | ((g * 17) << 8) | (b * 17))
        }
        _ => None,
    }
}

/// Start from the default palette so a partial file still makes a full scheme.
fn base(name: String) -> Scheme {
    let colors = theme::default_terminal_colors();
    Scheme {
        name,
        background: unpack(colors.background),
        foreground: unpack(colors.foreground),
        cursor: unpack(colors.cursor),
        selection: None,
        ansi: colors.ansi.map(unpack),
    }
}

/// Ghostty's `key = value` lines: `background`, `foreground`, `cursor-color`,
/// `selection-background` and `palette = N=#rrggbb`.
pub(crate) fn parse_ghostty(text: &str, name: String) -> Result<Scheme> {
    let mut scheme = base(name);
    let mut found = false;
    for line in text.lines().map(str::trim) {
        let Some((key, value)) = line.split_once('=').filter(|_| !line.starts_with('#')) else {
            continue;
        };
        let (key, value) = (key.trim(), value.trim());
        if key == "palette" {
            if let Some((index, color)) = value.split_once('=')
                && let (Ok(index @ 0..16), Some(color)) =
                    (index.trim().parse::<usize>(), hex(color))
            {
                scheme.ansi[index] = color;
                found = true;
            }
            continue;
        }
        let Some(color) = hex(value) else {
            continue;
        };
        match key {
            "background" => scheme.background = color,
            "foreground" => scheme.foreground = color,
            "cursor-color" => scheme.cursor = color,
            "selection-background" => scheme.selection = Some(color),
            _ => continue,
        }
        found = true;
    }
    if !found {
        bail!("no colours found");
    }
    Ok(scheme)
}

/// Nested `key: value` lines as dotted paths, enough for Warp themes.
fn flat_yaml(text: &str) -> HashMap<String, String> {
    let mut path: Vec<(usize, String)> = Vec::new();
    let mut values = HashMap::new();
    for raw in text.lines() {
        let line = match raw.find(" #") {
            Some(at) => &raw[..at],
            None => raw,
        };
        let content = line.trim();
        if content.is_empty() || content.starts_with('#') || content == "---" {
            continue;
        }
        let indent = line.len() - line.trim_start().len();
        let Some((key, value)) = content.split_once(':') else {
            continue;
        };
        while path.last().is_some_and(|(depth, _)| *depth >= indent) {
            path.pop();
        }
        let key = key.trim().trim_matches(['"', '\'']).to_owned();
        let value = value.trim();
        if value.is_empty() {
            path.push((indent, key));
            continue;
        }
        let full = path
            .iter()
            .map(|(_, part)| part.as_str())
            .chain([key.as_str()])
            .collect::<Vec<_>>()
            .join(".");
        values.insert(full, value.trim_matches(['"', '\'']).to_owned());
    }
    values
}

const ANSI_NAMES: [&str; 8] = [
    "black", "red", "green", "yellow", "blue", "magenta", "cyan", "white",
];

/// A Warp theme: `background`, `foreground`, `accent` and
/// `terminal_colors: {normal: {black..white}, bright: {...}}`.
pub(crate) fn parse_yaml(text: &str, name: String) -> Result<Scheme> {
    let values = flat_yaml(text);
    let color = |key: &str| values.get(key).and_then(|value| hex(value));
    let name = values
        .get("name")
        .filter(|name| !name.is_empty())
        .cloned()
        .unwrap_or(name);
    let mut scheme = base(name);
    let mut found = false;
    let mut set = |slot: &mut u32, value: Option<u32>| {
        if let Some(value) = value {
            *slot = value;
            found = true;
        }
    };
    set(&mut scheme.background, color("background"));
    set(&mut scheme.foreground, color("foreground"));
    set(&mut scheme.cursor, color("cursor").or(color("accent")));
    for (index, ansi) in ANSI_NAMES.iter().enumerate() {
        set(
            &mut scheme.ansi[index],
            color(&format!("terminal_colors.normal.{ansi}")),
        );
        set(
            &mut scheme.ansi[index + 8],
            color(&format!("terminal_colors.bright.{ansi}")),
        );
    }
    if !found {
        bail!("no colours found");
    }
    scheme.selection = color("selection");
    Ok(scheme)
}

fn read(path: &Path, format: Format) -> Result<Scheme> {
    let size = fs::metadata(path).context("unreadable file")?.len();
    if size > MAX_BYTES {
        bail!("file is too large");
    }
    let text = fs::read_to_string(path).context("unreadable file")?;
    let stem = path
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .filter(|stem| stem != "config" && !stem.is_empty());
    match format {
        Format::Ghostty => parse_ghostty(&text, stem.unwrap_or_else(|| "Ghostty".into())),
        Format::Yaml => parse_yaml(&text, stem.unwrap_or_else(|| "Imported".into())),
    }
}

fn path() -> Option<PathBuf> {
    Some(super::path()?.with_file_name("schemes.json"))
}

/// Imported schemes; a missing or bad file is none.
pub(crate) fn load() -> Vec<Scheme> {
    path()
        .and_then(|path| fs::read(path).ok())
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn save(schemes: &[Scheme]) -> Result<()> {
    let path = path().context("no config directory")?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).context("create settings directory")?;
    }
    crate::desktop::replace_file(&path, &serde_json::to_vec_pretty(schemes)?, "schemes")
}

/// Add `scheme`, replacing one of the same name; a built-in's name gets a suffix.
fn add(schemes: &mut Vec<Scheme>, mut scheme: Scheme) -> String {
    if catalog::SCHEMES
        .iter()
        .any(|(name, ..)| *name == scheme.name)
    {
        scheme.name.push_str(" (imported)");
    }
    schemes.retain(|kept| kept.name != scheme.name);
    let name = scheme.name.clone();
    schemes.push(scheme);
    name
}

/// Paint terminals with the chosen scheme when it is an imported one.
pub(crate) fn activate(settings: &Settings, schemes: &[Scheme]) {
    let slot = if theme::look::light() {
        catalog::SCHEME_LIGHT.key
    } else {
        catalog::SCHEME.key
    };
    let chosen = settings.text(slot);
    theme::set_terminal_scheme(
        schemes
            .iter()
            .find(|scheme| scheme.name == chosen)
            .map(|scheme| (scheme.colors(), scheme.selection)),
    );
}

impl Shell {
    /// Apply the chosen scheme to every pane.
    pub(crate) fn apply_scheme(&self, window: &mut Window, cx: &mut Context<Self>) {
        activate(&self.settings, &self.imported);
        for pane in self.panes.values() {
            pane.view.read(cx).apply_screen_settings();
        }
        window.refresh();
    }

    /// Pick a file, import its colours and make them the scheme.
    pub(crate) fn import_scheme(
        &mut self,
        key: &'static str,
        format: Format,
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
                    Ok(Some(path)) => this.finish_import(&path, format, window, cx),
                    Ok(None) => return,
                    Err(error) => error,
                };
                this.settings_ui.note = Some((key, note, None));
                cx.notify();
            });
        })
        .detach();
    }

    /// Import `path` and choose it; returns what to tell the user.
    fn finish_import(
        &mut self,
        path: &Path,
        format: Format,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> String {
        let scheme = match read(path, format) {
            Ok(scheme) => scheme,
            Err(error) => return format!("Could not import {}: {error:#}", path.display()),
        };
        let name = add(&mut self.imported, scheme);
        let saved = save(&self.imported);
        // The slot the picker shows, per Editing.
        let slot = match self.settings.text("colors.editing").as_str() {
            "light" => &catalog::SCHEME_LIGHT,
            _ => &catalog::SCHEME,
        };
        self.change_pref(slot, Some(name.clone().into()), window, cx);
        // Re-importing the chosen scheme leaves the pref unchanged.
        self.apply_scheme(window, cx);
        match saved {
            Ok(()) => format!("Imported {name}"),
            Err(error) => format!("Imported {name}, not saved: {error:#}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_ghostty_config() {
        let text = "# theme\nfont-size = 13\nbackground = #1d1f21\nforeground=c5c8c6\n\
                    cursor-color = #fff\nselection-background = #373b41\n\
                    palette = 0=#282a2e\npalette = 15 = #eaeaea\npalette = 16=#000000\n";
        let scheme = parse_ghostty(text, "Tomorrow".into()).unwrap();
        assert_eq!(scheme.name, "Tomorrow");
        assert_eq!(scheme.background, 0x1d1f21);
        assert_eq!(scheme.foreground, 0xc5c8c6);
        assert_eq!(scheme.cursor, 0xffffff);
        assert_eq!(scheme.selection, Some(0x373b41));
        assert_eq!(scheme.ansi[0], 0x282a2e);
        assert_eq!(scheme.ansi[15], 0xeaeaea);
        assert!(parse_ghostty("font-size = 13\n", "x".into()).is_err());
    }

    #[test]
    fn reads_a_warp_theme() {
        let text = "\
name: Solarized   # a comment
accent: '#268bd2'
background: \"#002b36\"
foreground: '#839496'
details: darker
terminal_colors:
  bright:
    black: '#073642'
    white: '#fdf6e3'
  normal:
    black: '#002b36'
    red: '#dc322f'
    white: '#eee8d5'
";
        let scheme = parse_yaml(text, "file".into()).unwrap();
        assert_eq!(scheme.name, "Solarized");
        assert_eq!(scheme.background, 0x002b36);
        assert_eq!(scheme.foreground, 0x839496);
        assert_eq!(scheme.cursor, 0x268bd2);
        assert_eq!(scheme.ansi[0], 0x002b36);
        assert_eq!(scheme.ansi[1], 0xdc322f);
        assert_eq!(scheme.ansi[7], 0xeee8d5);
        assert_eq!(scheme.ansi[8], 0x073642);
        assert_eq!(scheme.ansi[15], 0xfdf6e3);
        assert!(parse_yaml("details: darker\n", "x".into()).is_err());
    }

    #[test]
    fn a_built_in_name_is_not_shadowed() {
        let mut schemes = Vec::new();
        let scheme = parse_ghostty("background = #000000", "Nord".into()).unwrap();
        assert_eq!(add(&mut schemes, scheme.clone()), "Nord (imported)");
        assert_eq!(add(&mut schemes, scheme), "Nord (imported)");
        assert_eq!(schemes.len(), 1);
    }
}
