//! Desktop preferences in `$XDG_CONFIG_HOME/limora/settings.json`
//! (or `~/.config/limora/settings.json`). Missing or bad values use defaults.
//! Unset sizes follow the screen, so the default suits each display.
pub(crate) mod catalog;
pub(crate) mod controls;
mod core;
mod gallery;
mod licenses;
mod restore;
pub(crate) mod themes;
mod tools;
pub(crate) mod view;

use crate::desktop::ui::theme::{size, zoom};
use anyhow::{Context, Result};
use catalog::Item;
use serde::{Deserialize, Serialize};
use serde_json::Value;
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

/// How terminal text is drawn and how the terminal takes the mouse, from
/// the Terminal settings.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct TerminalFont {
    pub family: String,
    pub size: f32,
    pub weight: f32,
    pub bold: f32,
    pub line_height: f32,
    /// Extra pixels between cells.
    pub spacing: f32,
    pub ligatures: bool,
    /// Space between a pane's edge and its text.
    pub padding: f32,
    /// The cursor shape used until a program asks for another.
    pub cursor: String,
    /// An unfocused pane's block cursor is an outline; a focused one is solid.
    pub hollow: bool,
    pub blink: bool,
    /// Times the 3 rows GPUI reports per wheel notch, and with Alt held.
    pub scroll_speed: f32,
    pub scroll_fast: f32,
    /// Scrollback moves by pixels rather than whole rows.
    pub smooth_scroll: bool,
    /// The wheel sends arrow keys to full-screen programs without the mouse.
    pub alternate_scroll: bool,
    pub copy_on_select: bool,
    pub right_click_paste: bool,
    pub mouse_capture: bool,
    /// Programs may write the clipboard with OSC 52.
    pub osc52: bool,
    /// Copying drops the indent every selected line shares.
    pub trim_gutter: bool,
    pub bold_bright: bool,
    /// Web addresses and paths in the text are links.
    pub links: bool,
    /// Kitty graphics images are drawn.
    pub images: bool,
    /// Rows of scrollback each pane keeps.
    pub scrollback: usize,
    /// Lift text too close to its background: 0 is off.
    pub contrast: f32,
    /// Characters that end a double-clicked word.
    pub word_separators: String,
    /// `auto`, `always` or `never`.
    pub scrollbar: String,
    pub focus_follows_mouse: bool,
}

/// How the built-in editor draws text, from the Editor settings. Each
/// part follows the terminal until it is set on its own.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct EditorFont {
    pub family: String,
    pub size: f32,
    pub line_height: f32,
    /// Columns a tab takes, and spaces the Tab key inserts.
    pub tab_size: usize,
    pub blink: bool,
    /// Indent with tabs rather than spaces.
    pub hard_tabs: bool,
    pub show_whitespace: bool,
    pub word_wrap: bool,
}

/// How much of the Round radii a corner setting keeps.
fn corner_scale(choice: &str) -> f32 {
    match choice {
        "sharp" => 0.,
        "round" => 1.,
        _ => 0.5,
    }
}

impl TerminalFont {
    /// The regular face, ready to shape with.
    pub fn font(&self) -> gpui::Font {
        let mut font = gpui::font(self.family.clone());
        font.weight = gpui::FontWeight(self.weight);
        if !self.ligatures {
            font.features = gpui::FontFeatures::disable_ligatures();
        }
        font
    }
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
    /// Every other preference, by its catalogue key; only values that differ
    /// from the default are kept.
    #[serde(flatten)]
    prefs: BTreeMap<String, Value>,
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
            prefs: BTreeMap::new(),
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
            prefs: self.prefs,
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

    /// A preference's value, or its default.
    pub fn pref(&self, item: &Item) -> Value {
        match item.key {
            catalog::ZOOM_KEY => (self.ui_zoom() * 100.).round().into(),
            catalog::TERMINAL_SIZE_KEY => self.terminal_font_size().into(),
            key => self
                .prefs
                .get(key)
                .cloned()
                .unwrap_or_else(|| item.default.value()),
        }
    }

    /// Whether a preference differs from its default.
    pub fn pref_changed(&self, item: &Item) -> bool {
        match item.key {
            catalog::ZOOM_KEY => self.zoom_chosen(),
            catalog::TERMINAL_SIZE_KEY => self.terminal_font_size.is_some(),
            // Where the scheme picker looks, not a preference.
            "colors.editing" => false,
            key => self.prefs.contains_key(key),
        }
    }

    /// Set a preference; `None` or its default returns it to the default.
    pub fn set_pref(&mut self, item: &Item, value: Option<Value>) {
        match item.key {
            catalog::ZOOM_KEY => {
                self.set_ui_zoom(value.and_then(|v| v.as_f64()).map(|v| v as f32 / 100.))
            }
            catalog::TERMINAL_SIZE_KEY => {
                self.terminal_font_size = value.and_then(|v| v.as_f64()).map(|v| {
                    (v as f32)
                        .clamp(TERMINAL_FONT_MIN, TERMINAL_FONT_MAX)
                        .round()
                });
            }
            key => match value.filter(|value| *value != item.default.value()) {
                Some(value) => {
                    self.prefs.insert(key.to_owned(), value);
                }
                None => {
                    self.prefs.remove(key);
                }
            },
        }
    }

    /// A number preference by key, or `fallback` for an unknown key. A
    /// hand-edited value outside the control's range is held to it.
    pub fn number(&self, key: &str, fallback: f32) -> f32 {
        let Some(item) = catalog::item(key) else {
            return fallback;
        };
        let Some(value) = self.pref(item).as_f64().map(|value| value as f32) else {
            return fallback;
        };
        match item.control {
            catalog::Control::Slider(range) | catalog::Control::Stepper(range)
                if value.is_finite() =>
            {
                value.clamp(range.min, range.max)
            }
            catalog::Control::Slider(_) | catalog::Control::Stepper(_) => fallback,
            _ => value,
        }
    }

    /// A text or choice preference by key.
    pub fn text(&self, key: &str) -> String {
        catalog::item(key)
            .and_then(|item| self.pref(item).as_str().map(str::to_owned))
            .unwrap_or_default()
    }

    pub fn folder(&self, key: &str) -> std::path::PathBuf {
        use crate::desktop::ui::paths::expand;
        let set = expand(self.text(key).trim());
        if set.is_absolute() {
            return set;
        }
        let default = catalog::item(key).map(|item| item.default.value());
        expand(
            default
                .as_ref()
                .and_then(|v| v.as_str())
                .unwrap_or_default(),
        )
    }

    /// A switch preference by key.
    pub fn flag(&self, key: &str) -> bool {
        catalog::item(key)
            .and_then(|item| self.pref(item).as_bool())
            .unwrap_or(false)
    }

    /// Whether light mode is on. `system_light` is the desktop's own mode.
    pub fn light(&self, system_light: bool) -> bool {
        match self.text("appearance.theme").as_str() {
            "light" => true,
            "system" => system_light,
            _ => false,
        }
    }

    /// The accent picked over the theme's own.
    pub fn accent(&self) -> Option<u32> {
        crate::desktop::ui::theme::foreign::hex(&self.text("appearance.accent"))
    }

    /// The interface's font, sizes and shapes, for `theme::look`.
    pub fn look(&self) -> crate::desktop::ui::theme::look::Look {
        let font = match self.text("appearance.font").as_str() {
            "" | "System" => crate::desktop::ui::theme::SANS.to_owned(),
            font => font.to_owned(),
        };
        crate::desktop::ui::theme::look::Look {
            font,
            weight: self.number("appearance.font_weight", 500.),
            corners: corner_scale(&self.text("appearance.radius")),
            pane_corners: corner_scale(&self.text("appearance.pane_radius")),
            body: self.number("appearance.font_size", size::BODY),
            row: match self.text("appearance.density").as_str() {
                "compact" => size::ROW - 4.,
                "spacious" => size::ROW + 4.,
                _ => size::ROW,
            },
            motion: match self.text("appearance.motion").as_str() {
                "on" => Some(true),
                "off" => Some(false),
                _ => None,
            },
            opacity: self.number("colors.opacity", 100.) / 100.,
            match_interface: self.text("colors.background") == "Match interface",
            dim: if self.flag("colors.dim_inactive") {
                self.number("colors.dim_amount", 20.) / 100.
            } else {
                0.
            },
            tabular: self.text("appearance.numerals") == "tabular",
        }
    }

    /// Everything that decides how terminal text is drawn.
    pub fn terminal_font(&self) -> TerminalFont {
        let family = match self.text("terminal.font").as_str() {
            "" | "System monospace" => crate::desktop::ui::theme::TERMINAL.to_owned(),
            family => family.to_owned(),
        };
        TerminalFont {
            family,
            size: self.terminal_font_size(),
            weight: self.number("terminal.font_weight", 400.),
            bold: self.number("terminal.bold_weight", 700.),
            line_height: self.line_height(),
            spacing: self.number("terminal.letter_spacing", 0.),
            ligatures: self.text("terminal.ligatures") != "off",
            padding: self.number("terminal.padding", 8.),
            cursor: self.text("terminal.cursor"),
            hollow: self.flag("terminal.cursor_hollow"),
            blink: self.flag("terminal.cursor_blink"),
            scroll_speed: self.number("terminal.scroll_speed", 1.),
            scroll_fast: self.number("terminal.scroll_fast", 5.),
            smooth_scroll: self.flag("terminal.smooth_scroll"),
            alternate_scroll: self.flag("terminal.alternate_scroll"),
            copy_on_select: self.flag("terminal.copy_on_select"),
            right_click_paste: self.flag("terminal.right_click_paste"),
            mouse_capture: self.flag("terminal.mouse_capture"),
            osc52: self.flag("terminal.osc52"),
            trim_gutter: self.flag("terminal.trim_gutter"),
            bold_bright: self.flag("terminal.bold_bright"),
            links: self.flag("terminal.ctrl_click_links"),
            images: self.flag("terminal.images"),
            scrollback: self.text("terminal.scrollback").parse().unwrap_or(10_000),
            contrast: match self.text("terminal.contrast").as_str() {
                "off" => 0.,
                "strong" => 4.5,
                _ => 3.,
            },
            word_separators: self.text("terminal.word_separators"),
            scrollbar: self.text("terminal.scrollbar"),
            focus_follows_mouse: self.flag("terminal.focus_follows_mouse"),
        }
    }

    /// Everything that decides how the editor draws text.
    pub fn editor_font(&self) -> EditorFont {
        let terminal = self.terminal_font();
        let family = match self.text("editor.font").as_str() {
            "" | catalog::SAME_AS_TERMINAL => terminal.family.clone(),
            "System monospace" => crate::desktop::ui::theme::TERMINAL.to_owned(),
            family => family.to_owned(),
        };
        // A size the user set counts at the screen's default zoom, as the
        // terminal's does.
        let size = match self.text("editor.font_size").parse::<f32>() {
            Ok(size) => (size * self.ui_zoom() / zoom::clamp(self.screen))
                .round()
                .clamp(TERMINAL_FONT_MIN, TERMINAL_FONT_MAX),
            Err(_) => terminal.size,
        };
        EditorFont {
            family,
            size,
            line_height: (size * self.number("terminal.line_height", 1.3)).round(),
            tab_size: self.text("editor.tab_size").parse().unwrap_or(4),
            blink: match self.text("editor.blink").as_str() {
                "on" => true,
                "off" => false,
                _ => terminal.blink,
            },
            hard_tabs: self.text("editor.indent") == "tabs",
            show_whitespace: self.flag("editor.show_whitespace"),
            word_wrap: self.flag("editor.word_wrap"),
        }
    }

    pub fn editor_assist(&self) -> crate::desktop::editor::Assist {
        crate::desktop::editor::Assist {
            hover: self.flag("editor.hover"),
            hover_delay: std::time::Duration::from_millis(
                self.number("editor.hover_delay", 300.) as u64
            ),
            ctrl_click: self.flag("editor.ctrl_click"),
        }
    }

    /// Every preference back to its default, zoom and font size included.
    pub fn reset_prefs(&mut self) {
        self.prefs.clear();
        self.ui_zoom = None;
        self.display_zoom.clear();
        self.terminal_font_size = None;
    }

    /// The display whose own zoom applies, unless zoom is shared by all.
    fn zoom_display(&self) -> Option<&String> {
        self.display
            .as_ref()
            .filter(|_| self.flag("appearance.zoom_per_display"))
    }

    pub fn ui_zoom(&self) -> f32 {
        self.zoom_display()
            .and_then(|display| self.display_zoom.get(display))
            .copied()
            .or(self.ui_zoom)
            .unwrap_or_else(|| zoom::clamp(self.screen))
    }

    /// Whether the zoom here is one the user picked, not the screen default.
    pub fn zoom_chosen(&self) -> bool {
        self.ui_zoom.is_some()
            || self
                .zoom_display()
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
        match (self.zoom_display().cloned(), value) {
            (Some(display), Some(value)) => {
                self.display_zoom.insert(display, value);
            }
            // A global zoom would still win over the screen default here.
            (Some(display), None) => {
                self.display_zoom.remove(&display);
                self.ui_zoom = None;
            }
            (None, value) => self.ui_zoom = value,
        }
    }

    /// Terminal text size. It follows the UI zoom, so zooming resizes the
    /// terminals with the chrome, unless pinned; a size the user set counts
    /// at the screen's default zoom.
    pub fn terminal_font_size(&self) -> f32 {
        let zoom = if self.flag("terminal.pin_size") {
            zoom::clamp(self.screen)
        } else {
            self.ui_zoom()
        };
        let size = match self.terminal_font_size {
            Some(size) => size * zoom / zoom::clamp(self.screen),
            None => TERMINAL_FONT * zoom,
        };
        size.round().clamp(TERMINAL_FONT_MIN, TERMINAL_FONT_MAX)
    }

    /// Make terminal text `step` points bigger or smaller as it shows now,
    /// or the default size again for `None`; the window zoom stays.
    pub fn step_terminal_font(&mut self, step: Option<f32>) {
        let Some(step) = step else {
            self.terminal_font_size = None;
            return;
        };
        let shown = self.terminal_font_size();
        let kept = self.terminal_font_size;
        let mut size = self
            .terminal_font_size
            .unwrap_or(TERMINAL_FONT * zoom::clamp(self.screen))
            .round();
        // A stored point can round away at some zooms: step until it shows.
        while (TERMINAL_FONT_MIN..=TERMINAL_FONT_MAX).contains(&(size + step)) {
            size += step;
            self.terminal_font_size = Some(size);
            if self.terminal_font_size() != shown {
                return;
            }
        }
        // Already at the shown limit: keep the stored size as it was.
        self.terminal_font_size = kept;
    }

    /// Terminal row height: the font size times the line height setting,
    /// 1.3 by default, about JetBrains Mono's own (1.32em).
    pub fn line_height(&self) -> f32 {
        (self.terminal_font_size() * self.number("terminal.line_height", 1.3)).round()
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
        limora_core::storage::create_folders(parent).context("create settings directory")?;
    }
    super::replace_file(path, &serde_json::to_vec_pretty(settings)?, "settings")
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
    fn terminal_zoom_moves_the_text_a_point_at_a_time_and_resets() {
        // At a zoom that rounds, each step still shows.
        for zoom in [1., 0.85, 1.25] {
            let mut settings = Settings::default();
            settings.set_ui_zoom(Some(zoom));
            let start = settings.terminal_font_size();
            settings.step_terminal_font(Some(1.));
            assert!(settings.terminal_font_size() > start, "zoom {zoom}");
            settings.step_terminal_font(Some(-1.));
            settings.step_terminal_font(Some(-1.));
            assert!(settings.terminal_font_size() < start, "zoom {zoom}");
            assert_eq!(settings.ui_zoom(), zoom::clamp(zoom));
            settings.step_terminal_font(None);
            assert_eq!(settings.terminal_font_size(), start);
        }
        // It stops at the smallest size.
        let mut settings = Settings::default();
        for _ in 0..100 {
            settings.step_terminal_font(Some(-1.));
        }
        assert_eq!(settings.terminal_font_size(), TERMINAL_FONT_MIN);
        // A step that cannot show changes nothing kept.
        let mut settings = Settings::default();
        settings.set_ui_zoom(Some(2.5));
        let before = settings.clone();
        settings.step_terminal_font(Some(1.));
        assert!(settings == before);
    }

    #[test]
    fn a_pinned_terminal_size_ignores_the_zoom() {
        let mut settings = Settings::default();
        settings.set_pref(
            catalog::item("terminal.pin_size").unwrap(),
            Some(true.into()),
        );
        let start = settings.terminal_font_size();
        settings.set_ui_zoom(Some(1.5));
        assert_eq!(settings.terminal_font_size(), start);
        settings.step_terminal_font(Some(1.));
        assert_eq!(settings.terminal_font_size(), start + 1.);
    }

    #[test]
    fn the_editor_follows_the_terminal_until_set_apart() {
        let set = |settings: &mut Settings, key: &str, value: Value| {
            settings.set_pref(catalog::item(key).expect(key), Some(value));
        };
        let mut settings = Settings::default();
        settings.set_ui_zoom(Some(1.25));
        let (terminal, editor) = (settings.terminal_font(), settings.editor_font());
        assert_eq!(editor.family, terminal.family);
        assert_eq!(editor.size, terminal.size);
        assert_eq!(editor.line_height, terminal.line_height);
        assert_eq!(editor.tab_size, 4);
        assert!(!editor.blink);
        set(&mut settings, "terminal.cursor_blink", true.into());
        assert!(settings.editor_font().blink, "blink follows the terminal");

        set(&mut settings, "editor.font", "Fira Code".into());
        set(&mut settings, "editor.font_size", "14".into());
        set(&mut settings, "editor.tab_size", "2".into());
        set(&mut settings, "editor.blink", "on".into());
        let editor = settings.editor_font();
        assert_eq!(editor.family, "Fira Code");
        // A chosen size counts at the screen's default zoom, as the terminal's does.
        assert_eq!(editor.size, (14. * 1.25_f32).round());
        assert_eq!(editor.line_height, (editor.size * 1.3).round());
        assert_eq!(editor.tab_size, 2);
        assert!(editor.blink);
    }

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
    fn zoom_can_be_shared_by_every_display() {
        let mut wide = Settings::default().on_screen(1., Some("wide".into()));
        wide.set_ui_zoom(Some(1.2));
        let shared = catalog::item("appearance.zoom_per_display").unwrap();
        wide.set_pref(shared, Some(false.into()));
        // A shared zoom ignores each display's saved level.
        assert_eq!(wide.ui_zoom(), 1.);
        wide.set_ui_zoom(Some(1.4));
        let small = wide.clone().on_screen(0.85, Some("small".into()));
        assert_eq!(small.ui_zoom(), 1.4);
        let mut wide = wide;
        wide.set_pref(shared, Some(true.into()));
        assert_eq!(wide.ui_zoom(), 1.2);
    }

    #[test]
    fn appearance_defaults_match_the_fixed_sizes() {
        let look = Settings::default().look();
        assert_eq!(look.body, size::BODY);
        assert_eq!(look.row, size::ROW);
        assert_eq!(look.opacity, 1.);
        assert_eq!(look.dim, 0.);
        assert_eq!(look.motion, None);
        assert!(!look.match_interface);
        assert!(!look.tabular);
    }

    #[test]
    fn the_accent_is_the_themes_until_one_is_picked() {
        let accent = catalog::item("appearance.accent").unwrap();
        let mut settings = Settings::default();
        assert_eq!(settings.accent(), None);
        settings.set_pref(accent, Some("#b3a4f7".into()));
        assert_eq!(settings.accent(), Some(0xb3a4f7));
        settings.set_pref(accent, Some(catalog::THEME_ACCENT.into()));
        assert!(!settings.pref_changed(accent));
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
