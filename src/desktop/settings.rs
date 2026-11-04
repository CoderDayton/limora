//! Desktop preferences in `$XDG_CONFIG_HOME/limora/settings.json`
//! (or `~/.config/limora/settings.json`). Missing or bad values use defaults.
use super::theme::zoom;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
};

pub(super) const TERMINAL_FONT_MIN: f32 = 8.;
pub(super) const TERMINAL_FONT_MAX: f32 = 40.;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Settings {
    /// Scales all chrome; 1.0 is 100%.
    pub ui_zoom: f32,
    /// Terminal text size in pixels, independent of `ui_zoom`.
    pub terminal_font_size: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            ui_zoom: 1.,
            terminal_font_size: 16.,
        }
    }
}

impl Settings {
    fn sanitized(self) -> Self {
        let font = self.terminal_font_size;
        Self {
            ui_zoom: zoom::clamp(self.ui_zoom),
            terminal_font_size: if font.is_finite() {
                font.clamp(TERMINAL_FONT_MIN, TERMINAL_FONT_MAX).round()
            } else {
                Self::default().terminal_font_size
            },
        }
    }

    /// Terminal row height for the font size.
    pub fn line_height(&self) -> f32 {
        (self.terminal_font_size * 1.5).round()
    }
}

pub(super) fn path() -> Option<PathBuf> {
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?;
    Some(config.join("limora").join("settings.json"))
}

pub(super) fn load_from(path: &Path) -> Settings {
    fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Settings>(&bytes).ok())
        .unwrap_or_default()
        .sanitized()
}

pub(super) fn save_to(path: &Path, settings: &Settings) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).context("create settings directory")?;
    }
    let temporary = path.with_extension("json.tmp");
    fs::write(&temporary, serde_json::to_vec_pretty(settings)?).context("write settings")?;
    fs::rename(&temporary, path).context("replace settings")
}

pub(super) fn load() -> Settings {
    path().map(|path| load_from(&path)).unwrap_or_default()
}

pub(super) fn save(settings: &Settings) -> Result<()> {
    save_to(&path().context("no config directory")?, settings)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_partial_and_bad_files_use_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        assert_eq!(load_from(&file), Settings::default());
        fs::write(&file, br#"{"ui_zoom": 1.31}"#).unwrap();
        assert_eq!(load_from(&file).ui_zoom, 1.31);
        assert_eq!(load_from(&file).terminal_font_size, 16.);
        fs::write(&file, b"not json").unwrap();
        assert_eq!(load_from(&file), Settings::default());
    }

    #[test]
    fn values_are_clamped() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        fs::write(&file, br#"{"ui_zoom": 9, "terminal_font_size": 2}"#).unwrap();
        let settings = load_from(&file);
        assert_eq!(settings.ui_zoom, zoom::MAX);
        assert_eq!(settings.terminal_font_size, TERMINAL_FONT_MIN);
        assert_eq!(zoom::clamp(f32::NAN), 1.);
        assert_eq!(zoom::rem(1.25), 20.);
    }

    #[test]
    fn saves_and_reloads() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("nested/settings.json");
        let settings = Settings {
            ui_zoom: 1.2,
            terminal_font_size: 18.,
        };
        save_to(&file, &settings).unwrap();
        assert_eq!(load_from(&file), settings);
        assert_eq!(settings.line_height(), 27.);
    }
}
