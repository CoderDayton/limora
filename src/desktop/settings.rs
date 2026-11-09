//! Desktop preferences in `$XDG_CONFIG_HOME/limora/settings.json`
//! (or `~/.config/limora/settings.json`). Missing or bad values use defaults.
//! Unset sizes follow the screen, so the default suits each display.
use super::theme::zoom;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

pub(super) const TERMINAL_FONT_MIN: f32 = 8.;
pub(super) const TERMINAL_FONT_MAX: f32 = 40.;
/// Terminal text size at screen factor 1.
const TERMINAL_FONT: f32 = 17.;
/// Logical screen height that gets factor 1 (a 1440p desktop monitor).
const REFERENCE_HEIGHT: f32 = 1440.;
const SCREEN_MIN: f32 = 0.85;
const SCREEN_MAX: f32 = 1.6;

/// Default size factor for a screen of this logical height, in 5% steps.
/// HiDPI scaling is already in logical pixels, so a 4K laptop at 200% counts as 1080.
/// A heavily scaled small logical screen is a TV or a dense laptop that the OS
/// has already sized, so it keeps 100% rather than shrinking further.
pub(super) fn screen_factor(logical_height: f32, os_scale: f32) -> f32 {
    if !logical_height.is_finite() || logical_height <= 0. {
        return 1.;
    }
    if os_scale >= 1.75 && logical_height < 1080. {
        return 1.;
    }
    ((logical_height / REFERENCE_HEIGHT * 20.).round() / 20.).clamp(SCREEN_MIN, SCREEN_MAX)
}

/// Logical pixels per inch that get factor 1, as in GNOME's mutter: a desktop
/// monitor, a laptop panel (held closer), and a TV (far away).
const TARGET_DESKTOP: f32 = 110.;
const TARGET_LAPTOP: f32 = 135.;
const TARGET_TV: f32 = 30.5;
const DENSITY_MIN: f32 = 0.8;

/// Default size factor from the monitor's physical density, so text keeps the
/// same visual angle on any screen. `None` when the reported size is missing
/// or implausible (many EDIDs report an aspect ratio, or nothing, as the size).
pub(super) fn density_factor(
    pixels: (u32, u32),
    millimetres: (u32, u32),
    os_scale: f32,
    internal: bool,
) -> Option<f32> {
    let (w, h) = (pixels.0 as f32, pixels.1 as f32);
    let (wm, hm) = (millimetres.0 as f32, millimetres.1 as f32);
    let aspect_as_size = matches!(
        millimetres,
        (16, 9) | (16, 10) | (160, 90) | (160, 100) | (1600, 900) | (1600, 1000)
    );
    if w < 1. || h < 1. || wm < 3. || hm < 3. || aspect_as_size {
        return None;
    }
    // Rotated outputs may swap one pair but not the other.
    let (pixel_aspect, mm_aspect) = (w.max(h) / w.min(h), wm.max(hm) / wm.min(hm));
    if (pixel_aspect / mm_aspect - 1.).abs() > 0.1 {
        return None;
    }
    let ppi = w.hypot(h) / (wm.hypot(hm) / 25.4);
    if !(50. ..=600.).contains(&ppi) || !os_scale.is_finite() || os_scale <= 0. {
        return None;
    }
    let target = if internal {
        TARGET_LAPTOP
    } else if wm.min(hm) > 500. {
        TARGET_TV
    } else {
        TARGET_DESKTOP
    };
    let factor = (ppi / os_scale / target * 20.).round() / 20.;
    Some(if (factor - 1.).abs() <= 0.05 {
        1.
    } else {
        factor.clamp(DENSITY_MIN, SCREEN_MAX)
    })
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Settings {
    /// Scales all chrome; 1.0 is 100%. Unset follows the screen.
    #[serde(skip_serializing_if = "Option::is_none")]
    ui_zoom: Option<f32>,
    /// Zoom chosen on a monitor, by display id; wins over `ui_zoom` there.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    display_zoom: BTreeMap<String, f32>,
    /// Terminal text size in pixels, independent of the zoom. Unset follows the screen.
    #[serde(skip_serializing_if = "Option::is_none")]
    terminal_font_size: Option<f32>,
    /// Whether the area behind the terminals is a lighter gray than the side
    /// panels. Unset is on; off matches the panels.
    #[serde(skip_serializing_if = "Option::is_none")]
    lighter_center: Option<bool>,
    /// Factor for unset sizes; comes from the display, never saved.
    #[serde(skip)]
    screen: f32,
    /// The display the window is on, when known.
    #[serde(skip)]
    display: Option<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            ui_zoom: None,
            display_zoom: BTreeMap::new(),
            terminal_font_size: None,
            lighter_center: None,
            screen: 1.,
            display: None,
        }
    }
}

impl Settings {
    fn sanitized(self) -> Self {
        Self {
            ui_zoom: self.ui_zoom.map(zoom::clamp),
            display_zoom: self
                .display_zoom
                .into_iter()
                .filter(|(_, zoom)| zoom.is_finite())
                .map(|(display, value)| (display, zoom::clamp(value)))
                .collect(),
            terminal_font_size: self
                .terminal_font_size
                .filter(|font| font.is_finite())
                .map(|font| font.clamp(TERMINAL_FONT_MIN, TERMINAL_FONT_MAX).round()),
            lighter_center: self.lighter_center,
            screen: self.screen,
            display: self.display,
        }
    }

    /// The window's display and its factor for sizes the user has not set.
    pub fn on_screen(self, factor: f32, display: Option<String>) -> Self {
        Self {
            screen: factor,
            display,
            ..self
        }
    }

    pub fn lighter_center(&self) -> bool {
        self.lighter_center.unwrap_or(true)
    }

    pub fn ui_zoom(&self) -> f32 {
        self.display
            .as_ref()
            .and_then(|display| self.display_zoom.get(display))
            .copied()
            .or(self.ui_zoom)
            .unwrap_or_else(|| zoom::clamp(self.screen))
    }

    /// Whether the zoom here is one the user picked, not the screen default.
    pub fn zoom_chosen(&self) -> bool {
        self.ui_zoom.is_some()
            || self
                .display
                .as_ref()
                .is_some_and(|display| self.display_zoom.contains_key(display))
    }

    /// Set the zoom for the current display (or everywhere when it is unknown).
    /// `None` returns that display to its default. A step that the limits
    /// clamp back to the current zoom changes nothing, so a default stays unset.
    pub fn set_ui_zoom(&mut self, value: Option<f32>) {
        let value = value.map(zoom::clamp);
        if value == Some(self.ui_zoom()) {
            return;
        }
        match (&self.display, value) {
            (Some(display), Some(value)) => {
                self.display_zoom.insert(display.clone(), value);
            }
            // A global zoom would still win over the screen default here.
            (Some(display), None) => {
                self.display_zoom.remove(display);
                self.ui_zoom = None;
            }
            (None, value) => self.ui_zoom = value,
        }
    }

    /// Terminal text size. It follows the UI zoom, so zooming resizes the
    /// terminals with the chrome; a size the user set counts at the screen's
    /// default zoom.
    pub fn terminal_font_size(&self) -> f32 {
        let zoom = self.ui_zoom();
        let size = match self.terminal_font_size {
            Some(size) => size * zoom / zoom::clamp(self.screen),
            None => TERMINAL_FONT * zoom,
        };
        size.round().clamp(TERMINAL_FONT_MIN, TERMINAL_FONT_MAX)
    }

    /// Terminal row height: 1.3× the font size, about JetBrains Mono's own
    /// line height (1.32em), as most terminals use.
    pub fn line_height(&self) -> f32 {
        (self.terminal_font_size() * 1.3).round()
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
    fn density_matches_the_sizing_report() {
        // (pixels, millimetres, OS scale, laptop panel) → factor
        let cases = [
            // 34" 3440×1440 desktop, the calibration monitor; also rotated
            // with millimetres not swapped.
            ((3440, 1440), (800, 335), 1., false, 1.),
            ((1440, 3440), (800, 335), 1., false, 1.),
            // 24" 1080p desktop.
            ((1920, 1080), (531, 299), 1., false, 0.85),
            // 32" 1440p desktop, which logical height alone left at 100%.
            ((2560, 1440), (708, 398), 1., false, 0.85),
            // 13.3" 1080p laptop panel.
            ((1920, 1080), (294, 165), 1., true, 1.25),
            // 55" 4K TV at 265% (KWin), and at 100% (capped).
            ((3840, 2160), (1210, 680), 2.65, false, 1.),
            ((3840, 2160), (1210, 680), 1., false, 1.6),
            // 27" 4K at 200% hits the floor.
            ((3840, 2160), (597, 336), 2., false, 0.8),
        ];
        for (pixels, mm, scale, internal, factor) in cases {
            let got = density_factor(pixels, mm, scale, internal);
            assert_eq!(got, Some(factor), "{pixels:?} {mm:?} @{scale}");
        }
    }

    #[test]
    fn implausible_sizes_are_rejected() {
        let hd = (1920, 1080);
        for (mm, scale) in [
            ((0, 0), 1.),
            ((160, 90), 1.),
            ((16, 10), 1.),
            ((500, 500), 1.),
            ((5000, 2812), 1.),
            ((531, 299), 0.),
        ] {
            assert_eq!(density_factor(hd, mm, scale, false), None, "{mm:?}");
        }
    }

    #[test]
    fn missing_partial_and_bad_files_use_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        assert_eq!(load_from(&file), Settings::default());
        fs::write(&file, br#"{"ui_zoom": 1.31}"#).unwrap();
        assert_eq!(load_from(&file).ui_zoom(), 1.31);
        // Terminal text follows the zoom: 17 at 100%.
        assert_eq!(load_from(&file).terminal_font_size(), 22.);
        fs::write(&file, b"not json").unwrap();
        assert_eq!(load_from(&file), Settings::default());
    }

    #[test]
    fn values_are_clamped() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        fs::write(&file, br#"{"ui_zoom": 9, "terminal_font_size": 2}"#).unwrap();
        let settings = load_from(&file);
        assert_eq!(settings.ui_zoom(), zoom::MAX);
        // The stored size clamps to the minimum, then scales with the zoom.
        assert_eq!(settings.terminal_font_size(), TERMINAL_FONT_MIN * zoom::MAX);
        assert_eq!(zoom::clamp(f32::NAN), 1.);
        assert_eq!(zoom::rem(1.25), 20.);
    }

    #[test]
    fn saves_and_reloads() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("nested/settings.json");
        let mut settings = Settings::default();
        settings.set_ui_zoom(Some(1.2));
        settings.terminal_font_size = Some(18.);
        save_to(&file, &settings).unwrap();
        assert_eq!(load_from(&file), settings);
        // 18 at the screen's default zoom, scaled by the chosen 1.2.
        assert_eq!(settings.terminal_font_size(), 22.);
        assert_eq!(settings.line_height(), 29.);
    }

    #[test]
    fn unset_sizes_follow_the_screen() {
        assert_eq!(screen_factor(1440., 1.), 1.);
        assert_eq!(screen_factor(1080., 1.), SCREEN_MIN);
        assert_eq!(screen_factor(1600., 1.), 1.1);
        assert_eq!(screen_factor(2160., 1.), 1.5);
        assert_eq!(screen_factor(5000., 1.), SCREEN_MAX);
        assert_eq!(screen_factor(0., 1.), 1.);
        // A 55" 4K TV at KWin's 2.65 scale is 815 logical px tall.
        assert_eq!(screen_factor(815., 2.65), 1.);
        // 27" 4K at 2x is exactly 1080 tall and still shrinks.
        assert_eq!(screen_factor(1080., 2.), SCREEN_MIN);

        let mut settings = Settings::default().on_screen(1.5, None);
        assert_eq!(settings.ui_zoom(), 1.5);
        assert_eq!(settings.terminal_font_size(), 26.);
        // Zooming resizes the terminal text too.
        settings.set_ui_zoom(Some(1.1));
        assert_eq!(settings.ui_zoom(), 1.1);
        assert_eq!(settings.terminal_font_size(), 19.);
        settings.set_ui_zoom(None);
        assert_eq!(settings.ui_zoom(), 1.5);
        assert_eq!(settings.terminal_font_size(), 26.);
    }

    #[test]
    fn unset_sizes_are_not_saved() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        save_to(&file, &Settings::default().on_screen(1.5, None)).unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap().trim(), "{}");
    }

    #[test]
    fn zoom_is_remembered_per_display() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        let mut wide = Settings::default().on_screen(1., Some("wide".into()));
        wide.set_ui_zoom(Some(1.2));
        save_to(&file, &wide).unwrap();

        let loaded = load_from(&file);
        assert_eq!(
            loaded.clone().on_screen(1., Some("wide".into())).ui_zoom(),
            1.2
        );
        let mut small = loaded.on_screen(0.85, Some("small".into()));
        assert_eq!(small.ui_zoom(), 0.85);
        small.set_ui_zoom(Some(0.9));
        small.set_ui_zoom(None);
        assert_eq!(small.ui_zoom(), 0.85);
        assert_eq!(small.on_screen(1., Some("wide".into())).ui_zoom(), 1.2);
    }

    #[test]
    fn reset_on_a_display_clears_a_global_zoom() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        fs::write(&file, br#"{"ui_zoom": 1.3}"#).unwrap();
        let mut settings = load_from(&file).on_screen(0.85, Some("small".into()));
        assert_eq!(settings.ui_zoom(), 1.3);
        settings.set_ui_zoom(None);
        assert_eq!(settings.ui_zoom(), 0.85);
    }

    #[test]
    fn only_a_chosen_zoom_counts_as_set() {
        let mut settings = Settings::default().on_screen(0.85, Some("small".into()));
        assert!(!settings.zoom_chosen());
        settings.set_ui_zoom(Some(0.9));
        assert!(settings.zoom_chosen());
        settings.set_ui_zoom(None);
        assert!(!settings.zoom_chosen());
    }

    #[test]
    fn zooming_past_a_limit_keeps_following_the_screen() {
        let mut settings = Settings::default().on_screen(9., Some("tv".into()));
        assert_eq!(settings.ui_zoom(), zoom::MAX);
        settings.set_ui_zoom(Some(zoom::MAX + zoom::STEP));
        assert!(!settings.zoom_chosen());
        assert_eq!(
            settings,
            Settings::default().on_screen(9., Some("tv".into()))
        );
    }
}
