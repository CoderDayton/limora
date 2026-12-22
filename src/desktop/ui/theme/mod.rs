//! Design tokens for the desktop. See `docs/plans/06-design-direction.md`:
//! Herdr's blue-gray and lavender base, the teaching session's type and one warm
//! accent, and Orca's file-panel badges.
use crate::terminal::surface::Colors;
use crate::terminal::{DEFAULT_BACKGROUND, DEFAULT_FOREGROUND, Ground};
use ghostty_vt::style::RgbColor;
use gpui::{Hsla, rgb};

/// Interface text.
pub const SANS: &str = "Geist";
/// Labels, metadata, and paths.
pub const MONO: &str = "JetBrains Mono";
/// Terminal cells. Nerd Font icons in them come from [`ICONS`], fitted to
/// the cell (`paint::icon`).
pub const TERMINAL: &str = "JetBrains Mono";
/// Interface and terminal icons. All fonts here are bundled (`fonts.rs`).
pub const ICONS: &str = "Symbols Nerd Font";

// Neutral charcoal surfaces with a trace of Herdr's blue, darkest to lightest:
// CHROME (left sidebar) < APP (window) < PANE (Files, bars) < BACKDROP
// (behind the terminals) < RAISED (cards, menus, hover).
pub const CHROME: u32 = 0x111215;
pub const APP: u32 = 0x131417;
pub const PANE: u32 = 0x18191c;
pub const BACKDROP: u32 = DEFAULT_BACKGROUND;
pub const RAISED: u32 = 0x232429;
pub const MENU_GROUND: u32 = 0x0e0f12;
pub const MENU_CARD: u32 = 0x17181c;
pub const MENU_HOVER: u32 = 0x25262d;
pub const MENU_PRESS: u32 = 0x2d2e36;
/// A notch brighter than it would be at 1.5px, since borders are now 1px.
pub const BORDER: u32 = 0x34353c;
pub const TEXT: u32 = 0xeaeaec;
pub const SUBTLE: u32 = 0xc0c1c8;
pub const MUTED: u32 = 0x8a8b93;
pub const FAINT: u32 = 0x5a5b63;
/// Herdr's lavender, kept for focus.
pub const ACCENT: u32 = 0xb3a4f7;
/// What light mode shows for it; the lavender is too pale on white.
const LIGHT_ACCENT: u32 = 0x654ee2;
/// The teaching session's yellow, used sparingly for emphasis.
pub const WARM: u32 = 0xe8c15a;
pub const OK: u32 = 0x9fd7a0;
pub const WARN: u32 = 0xe0b070;
/// A session whose worker is gone but whose recording survives; blue so
/// amber stays "needs you".
pub const RECOVERED: u32 = 0x7fa8d9;
pub const DANGER: u32 = 0xf28fad;
pub const SELECTION: u32 = 0x3b3760;

pub mod token;

/// Corner radii at the Round setting, in design pixels. Their own type, so
/// `zpx` can scale them by Appearance's corner radius.
pub mod radius {
    #[derive(Clone, Copy, PartialEq)]
    pub struct Radius(pub f32);

    impl std::ops::Sub<f32> for Radius {
        type Output = Radius;
        fn sub(self, inset: f32) -> Radius {
            Radius(self.0 - inset)
        }
    }

    pub const XS: Radius = Radius(4.);
    pub const SM: Radius = Radius(6.);
    pub const MD: Radius = Radius(8.);
    pub const LG: Radius = Radius(10.);
    pub const XL: Radius = Radius(12.);
    pub const XXL: Radius = Radius(16.);
}

pub mod space {
    pub const S2: f32 = 2.;
    pub const S4: f32 = 4.;
    pub const S6: f32 = 6.;
    pub const S8: f32 = 8.;
    pub const S10: f32 = 10.;
    pub const S12: f32 = 12.;
    pub const S14: f32 = 14.;
    pub const S16: f32 = 16.;
    pub const S24: f32 = 24.;
}

/// UI zoom: chrome sizes are rems of `BASE` design pixels.
pub mod zoom {
    pub const BASE: f32 = 16.;
    pub const MIN: f32 = 0.5;
    pub const MAX: f32 = 2.5;
    pub const STEP: f32 = 0.1;

    /// Clamped and rounded to whole percents.
    pub fn clamp(zoom: f32) -> f32 {
        let zoom = if zoom.is_finite() { zoom } else { 1. };
        (zoom.clamp(MIN, MAX) * 100.).round() / 100.
    }

    pub fn rem(zoom: f32) -> f32 {
        BASE * clamp(zoom)
    }
}

/// Type and spacing scale, in design pixels at 100% zoom. Heights sit on a
/// 24/32/40/48 ladder: a 24px text line plus 0/4/8/12 padding each side.
/// See `docs/plans/reports/Desktop UI sizing system.md`.
pub mod size {
    pub const BODY: f32 = 17.5;
    pub const BODY_LINE: f32 = 24.;
    pub const SMALL: f32 = 16.5;
    pub const META: f32 = 14.5;
    pub const META_LINE: f32 = 20.;
    pub const LABEL: f32 = 13.;
    pub const LABEL_LINE: f32 = 16.;
    /// Icon box beside body and small text (1.14× body).
    pub const ICON: f32 = 20.;
    /// Icon box beside meta and label text.
    pub const ICON_SMALL: f32 = 16.;
    /// Rows, tabs, and icon buttons.
    pub const ROW: f32 = 32.;
    /// The widest a tab grows to fit its name, and the least it shrinks to
    /// before the strip scrolls.
    pub const TAB: f32 = 220.;
    pub const TAB_MIN: f32 = 80.;
    /// A closed space's row.
    pub const SPACE_ROW: f32 = 40.;
    /// The open space card's header: name over branch.
    pub const SPACE_HEADER: f32 = 52.;
    /// Card headers: a 32px control with 8px above and below.
    pub const HEADER: f32 = 48.;
    /// The window-wide status bar along the bottom edge.
    pub const FOOTER: f32 = 34.;
    pub const INDENT: f32 = 16.;
    pub const SIDEBAR: f32 = 272.;
    pub const FILES: f32 = 312.;
    /// Controls inset 4px inside a card: 12 − 4.
    pub const CONTROL_RADIUS: super::radius::Radius = super::radius::MD;
    /// Window padding and the gap between cards.
    pub const GAP: f32 = 8.;
    /// Hairline width in logical pixels; not zoomed.
    pub const BORDER: f32 = 1.;
}

/// Badge colours for space initials, picked by name so they stay stable.
const BADGES: [u32; 7] = [
    0x5fbf8f, 0x3fb6a8, 0xe8834f, 0x5b8def, 0x9b7bf2, 0xe0679b, 0xd9a441,
];

/// A token as it shows now: the accent and light mode from Appearance swap
/// tokens here, so every caller follows without knowing about either.
pub fn color(value: u32) -> Hsla {
    rgb(look::shade(value)).into()
}

/// A picked tint (a tab's, a space's, an accent) as it shows now: light mode
/// darkens a pale one until it reads.
pub fn hue(value: u32) -> Hsla {
    rgb(if look::light() { deepen(value) } else { value }).into()
}

/// The contrast body text needs, per WCAG.
const READS: f32 = 4.5;

/// `value`, its hue kept, dark enough to read on light mode's panels.
pub(crate) fn deepen(value: u32) -> u32 {
    if value == ACCENT {
        return LIGHT_ACCENT;
    }
    let ground = rgb8(look::on_light(CHROME));
    let mut tint: Hsla = rgb(value).into();
    let mut deep = value;
    while tint.l > 0. && contrast(rgb8(deep), ground) < READS {
        tint.l -= 0.01;
        deep = u32::from(gpui::Rgba::from(tint)) >> 8;
    }
    deep
}

/// Relative luminance, per WCAG.
pub fn luminance(color: RgbColor) -> f32 {
    let channel = |value: u8| {
        let value = f32::from(value) / 255.;
        if value <= 0.03928 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * channel(color.r) + 0.7152 * channel(color.g) + 0.0722 * channel(color.b)
}

pub fn contrast(a: RgbColor, b: RgbColor) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// The interface's look from the Appearance settings, read while painting.
pub mod look {
    use super::*;
    use gpui::{App, FontWeight, SharedString, Window, WindowBackgroundAppearance};
    use std::sync::{
        OnceLock, RwLock,
        atomic::{AtomicBool, AtomicU32, Ordering::Relaxed},
    };

    static LIGHT: AtomicBool = AtomicBool::new(false);
    static ACCENT_RGB: AtomicU32 = AtomicU32::new(ACCENT);
    static WEIGHT: AtomicU32 = AtomicU32::new(500);
    /// Percent of the Round radii.
    static CORNERS: AtomicU32 = AtomicU32::new(50);
    /// The same, for session panes.
    static PANE_CORNERS: AtomicU32 = AtomicU32::new(50);
    static FONT: RwLock<Option<SharedString>> = RwLock::new(None);
    /// Sizes and fractions as `f32` bits.
    static BODY: AtomicU32 = AtomicU32::new(size::BODY.to_bits());
    static ROW: AtomicU32 = AtomicU32::new(size::ROW.to_bits());
    static OPACITY: AtomicU32 = AtomicU32::new(1f32.to_bits());
    static DIM: AtomicU32 = AtomicU32::new(0f32.to_bits());
    static MOTION: AtomicBool = AtomicBool::new(true);
    static MATCH_INTERFACE: AtomicBool = AtomicBool::new(false);
    static TABULAR: AtomicBool = AtomicBool::new(false);

    /// Dark tokens and what light mode shows for each. The surfaces keep the
    /// dark theme's order, darkest to lightest, up to the terminals.
    const LIGHT_TOKENS: &[(u32, u32)] = &[
        (CHROME, 0xeceef2),
        (APP, 0xf0f1f5),
        (PANE, 0xf6f7f9),
        (BACKDROP, 0xfbfbfd),
        (RAISED, 0xe5e7ee),
        (MENU_GROUND, 0xeceef2),
        (MENU_CARD, 0xfdfdfe),
        (MENU_HOVER, 0xebedf3),
        (MENU_PRESS, 0xdfe2ea),
        (BORDER, 0xd3d6df),
        (TEXT, 0x16171c),
        (SUBTLE, 0x383a45),
        (MUTED, 0x5f626e),
        (FAINT, 0x81848f),
        (WARM, 0x806307),
        (OK, 0x24763e),
        (WARN, 0x945810),
        (RECOVERED, 0x2b67a5),
        (DANGER, 0xb92e59),
        (SELECTION, 0xd9d2fb),
    ];

    pub struct Look {
        pub light: bool,
        pub accent: u32,
        pub font: String,
        pub weight: f32,
        /// 0 is square, 1 the full radius scale.
        pub corners: f32,
        /// The same, for session panes.
        pub pane_corners: f32,
        /// Interface body text, in design pixels.
        pub body: f32,
        /// List and menu row height, in design pixels.
        pub row: f32,
        /// `None` follows the desktop's animation setting.
        pub motion: Option<bool>,
        /// Pane fill opacity, 0..=1; below 1 the window is transparent.
        pub opacity: f32,
        /// Panes take the interface's surface rather than the scheme's.
        pub match_interface: bool,
        /// How far unfocused panes fade toward their background; 0 is off.
        pub dim: f32,
        /// Fixed-width digits (OpenType `tnum`).
        pub tabular: bool,
    }

    /// Whether the light theme is showing.
    pub fn light() -> bool {
        LIGHT.load(Relaxed)
    }

    pub fn set(look: Look) {
        LIGHT.store(look.light, Relaxed);
        let accent = if look.light {
            deepen(look.accent)
        } else {
            look.accent
        };
        ACCENT_RGB.store(accent, Relaxed);
        WEIGHT.store(look.weight.round() as u32, Relaxed);
        CORNERS.store((look.corners * 100.).round() as u32, Relaxed);
        PANE_CORNERS.store((look.pane_corners * 100.).round() as u32, Relaxed);
        if let Ok(mut font) = FONT.write() {
            *font = Some(look.font.into());
        }
        BODY.store(look.body.to_bits(), Relaxed);
        ROW.store(look.row.to_bits(), Relaxed);
        OPACITY.store(look.opacity.clamp(0., 1.).to_bits(), Relaxed);
        DIM.store(look.dim.clamp(0., 1.).to_bits(), Relaxed);
        MOTION.store(look.motion.unwrap_or_else(desktop_animates), Relaxed);
        MATCH_INTERFACE.store(look.match_interface, Relaxed);
        TABULAR.store(look.tabular, Relaxed);
    }

    /// What the look needs from the window and app: a transparent window
    /// under translucent panes, and GPUI's own reduced motion, which settles
    /// every spring and animation at once.
    pub fn apply(window: &Window, cx: &mut App) {
        window.set_background_appearance(if opacity() < 1. {
            WindowBackgroundAppearance::Transparent
        } else {
            WindowBackgroundAppearance::Opaque
        });
        cx.set_reduce_motion(!motion());
    }

    pub fn body() -> f32 {
        f32::from_bits(BODY.load(Relaxed))
    }

    pub fn row() -> f32 {
        f32::from_bits(ROW.load(Relaxed))
    }

    pub fn opacity() -> f32 {
        f32::from_bits(OPACITY.load(Relaxed))
    }

    pub fn dim() -> f32 {
        f32::from_bits(DIM.load(Relaxed))
    }

    pub fn motion() -> bool {
        MOTION.load(Relaxed)
    }

    pub fn match_interface() -> bool {
        MATCH_INTERFACE.load(Relaxed)
    }

    /// The interface's OpenType features; Geist's default digits are
    /// proportional.
    pub fn features() -> Option<gpui::FontFeatures> {
        TABULAR
            .load(Relaxed)
            .then(|| gpui::FontFeatures(std::sync::Arc::new(vec![("tnum".into(), 1)])))
    }

    /// Whether the desktop allows animations: KDE's animation speed, else
    /// GNOME's switch. Read once; on when neither says.
    fn desktop_animates() -> bool {
        static ANIMATES: OnceLock<bool> = OnceLock::new();
        *ANIMATES.get_or_init(|| kde_animates().or_else(gnome_animates).unwrap_or(true))
    }

    fn kde_animates() -> Option<bool> {
        let config = std::env::var_os("XDG_CONFIG_HOME")
            .map(std::path::PathBuf::from)
            .filter(|path| path.is_absolute())
            .or_else(|| {
                std::env::var_os("HOME").map(|home| std::path::PathBuf::from(home).join(".config"))
            })?;
        let text = std::fs::read_to_string(config.join("kdeglobals")).ok()?;
        kde_factor(&text).map(|factor| factor > 0.)
    }

    /// `AnimationDurationFactor` in kdeglobals' `[KDE]` group; 0 turns
    /// animations off.
    pub(super) fn kde_factor(text: &str) -> Option<f32> {
        let mut in_kde = false;
        for line in text.lines().map(str::trim) {
            if line.starts_with('[') {
                in_kde = line == "[KDE]";
            } else if in_kde
                && let Some((key, value)) = line.split_once('=')
                && key.trim() == "AnimationDurationFactor"
            {
                return value.trim().parse().ok();
            }
        }
        None
    }

    fn gnome_animates() -> Option<bool> {
        let output = std::process::Command::new("gsettings")
            .args(["get", "org.gnome.desktop.interface", "enable-animations"])
            .output()
            .ok()
            .filter(|output| output.status.success())?;
        match String::from_utf8_lossy(&output.stdout).trim() {
            "true" => Some(true),
            "false" => Some(false),
            _ => None,
        }
    }

    pub(in crate::desktop) fn shade(value: u32) -> u32 {
        if value == ACCENT {
            return ACCENT_RGB.load(Relaxed);
        }
        if light() { on_light(value) } else { value }
    }

    /// What light mode shows for a token.
    pub(super) fn on_light(value: u32) -> u32 {
        LIGHT_TOKENS
            .iter()
            .find(|(dark, _)| *dark == value)
            .map_or(value, |(_, light)| *light)
    }

    /// The interface font family.
    pub fn font() -> SharedString {
        FONT.read()
            .ok()
            .and_then(|font| font.clone())
            .unwrap_or_else(|| SANS.into())
    }

    /// What a corner radius is multiplied by.
    pub fn corners() -> f32 {
        CORNERS.load(Relaxed) as f32 / 100.
    }

    /// What a session pane's corner radius is multiplied by.
    pub fn pane_corners() -> f32 {
        PANE_CORNERS.load(Relaxed) as f32 / 100.
    }

    /// The interface text weight.
    pub fn weight() -> FontWeight {
        FontWeight(WEIGHT.load(Relaxed) as f32)
    }
}

/// The icons a space can show instead of its initial: name saved, then path.
/// Saved names never change, whatever the file is called.
pub const SPACE_ICONS: &[(&str, &str)] = &[
    ("home-01", "lucide/house.svg"),
    ("rocket-01", "lucide/rocket.svg"),
    ("source-code", "lucide/code.svg"),
    ("code-folder", "lucide/folder-code.svg"),
    ("laptop-programming", "lucide/laptop.svg"),
    ("bug-01", "lucide/bug.svg"),
    ("flash", "lucide/zap.svg"),
    ("globe", "lucide/globe.svg"),
    ("cloud", "lucide/cloud.svg"),
    ("database", "lucide/database.svg"),
    ("server-stack-01", "lucide/server.svg"),
    ("shield-01", "lucide/shield.svg"),
    ("book-open-01", "lucide/book-open.svg"),
    ("paint-board", "lucide/palette.svg"),
    ("camera-01", "lucide/camera.svg"),
    ("music-note-01", "lucide/music.svg"),
    ("game-controller-01", "lucide/gamepad-2.svg"),
    ("star", "lucide/star.svg"),
    ("favourite", "lucide/heart.svg"),
];

/// The path of the space icon saved as `name`, if it is one.
pub fn space_icon(name: &str) -> Option<&'static str> {
    SPACE_ICONS
        .iter()
        .find(|(key, _)| *key == name)
        .map(|(_, path)| *path)
}

pub fn badge(name: &str) -> Hsla {
    let hash = name.bytes().fold(0u32, |hash, byte| {
        hash.wrapping_mul(31).wrapping_add(byte.into())
    });
    hue(BADGES[hash as usize % BADGES.len()])
}

pub(crate) const fn rgb8(value: u32) -> RgbColor {
    RgbColor {
        r: (value >> 16) as u8,
        g: (value >> 8) as u8,
        b: value as u8,
    }
}

/// The chosen scheme's colours and selection; `None` paints the defaults.
static SCHEME: std::sync::RwLock<Option<(Colors, Option<u32>)>> = std::sync::RwLock::new(None);

/// Use these terminal colours, or the defaults again for `None`.
pub fn set_terminal_scheme(scheme: Option<(Colors, Option<u32>)>) {
    if let Ok(mut current) = SCHEME.write() {
        *current = scheme;
    }
}

/// The fill behind selected terminal text, the scheme's if it has one, and
/// the text on it.
pub fn terminal_selection() -> (Hsla, Hsla) {
    let fill = SCHEME
        .read()
        .ok()
        .and_then(|scheme| *scheme)
        .and_then(|(_, selection)| selection)
        .unwrap_or_else(|| look::shade(SELECTION));
    (rgb(fill).into(), rgb(text_on(fill)).into())
}

/// Near-white or near-black, whichever reads better on `fill`.
fn text_on(fill: u32) -> u32 {
    let [light, dark] = [0xf0f5fa, look::on_light(TEXT)];
    let reads = |text| contrast(rgb8(text), rgb8(fill));
    if reads(light) >= reads(dark) {
        light
    } else {
        dark
    }
}

/// The colour behind terminal text, per Colors → Background.
pub fn terminal_background() -> Hsla {
    rgb(ground().background).into()
}

/// The terminal's text and background as painted, which programs are told.
pub fn ground() -> Ground {
    let pack = |color: RgbColor| {
        (u32::from(color.r) << 16) | (u32::from(color.g) << 8) | u32::from(color.b)
    };
    let colors = terminal_colors();
    Ground {
        foreground: pack(colors.foreground),
        background: if look::match_interface() {
            look::shade(PANE)
        } else {
            pack(colors.background)
        },
    }
}

/// The chosen scheme's colours, else the defaults. Programs that set their
/// own colours still win.
pub fn terminal_colors() -> Colors {
    SCHEME
        .read()
        .ok()
        .and_then(|scheme| *scheme)
        .map_or_else(default_terminal_colors, |(colors, _)| colors)
}

/// Soft pastel defaults.
pub fn default_terminal_colors() -> Colors {
    Colors {
        foreground: rgb8(DEFAULT_FOREGROUND),
        background: rgb8(DEFAULT_BACKGROUND),
        cursor: rgb8(0xc7bbff),
        ansi: [
            rgb8(0x2a2b30),
            rgb8(0xf28fad),
            rgb8(0xa6dba0),
            rgb8(0xf2d48f),
            rgb8(0x8fb4f2),
            rgb8(0xc6a5f2),
            rgb8(0x8fd9d0),
            rgb8(0xc9cce0),
            rgb8(0x5c5d66),
            rgb8(0xf7a8c0),
            rgb8(0xbce8b6),
            rgb8(0xf7e0a8),
            rgb8(0xa8c6f7),
            rgb8(0xd6bdf7),
            rgb8(0xa8e6de),
            rgb8(0xeef0fa),
        ],
    }
}

/// Line icons, as asset paths (see `icons.rs`).
pub mod icon {
    pub const TERMINAL: &str = "lucide/square-terminal.svg";
    pub const FOLDER: &str = "lucide/folder.svg";
    pub const FILE: &str = "lucide/file-text.svg";
    pub const BRANCH: &str = "lucide/git-branch.svg";
    pub const STASH: &str = "lucide/archive.svg";
    pub const HISTORY: &str = "lucide/history.svg";
    pub const SHOW: &str = "lucide/eye.svg";
    pub const HIDE: &str = "lucide/eye-off.svg";
    pub const CHEVRON_LEFT: &str = "lucide/chevron-left.svg";
    pub const CHEVRON_RIGHT: &str = "lucide/chevron-right.svg";
    pub const CHEVRON_DOWN: &str = "lucide/chevron-down.svg";
    pub const CHEVRON_UP: &str = "lucide/chevron-up.svg";
    pub const AGENT: &str = "lucide/bot.svg";
    pub const REFRESH: &str = "lucide/rotate-cw.svg";
    pub const PLUS: &str = "lucide/plus.svg";
    pub const CLOSE: &str = "lucide/x.svg";
    pub const SPLIT_RIGHT: &str = "lucide/columns-2.svg";
    pub const SPLIT_DOWN: &str = "lucide/rows-2.svg";
    pub const MAXIMIZE: &str = "lucide/maximize-2.svg";
    pub const RESTORE: &str = "lucide/minimize-2.svg";
    pub const MORE: &str = "lucide/ellipsis.svg";
    pub const PENCIL: &str = "lucide/pencil.svg";
    pub const TRASH: &str = "lucide/trash-2.svg";
    pub const COPY: &str = "lucide/copy.svg";
    pub const FILE_ADD: &str = "lucide/file-plus.svg";
    pub const FOLDER_ADD: &str = "lucide/folder-plus.svg";
    pub const DUPLICATE: &str = "lucide/copy-plus.svg";
    pub const ARROW_UP: &str = "lucide/arrow-up.svg";
    pub const ARROW_DOWN: &str = "lucide/arrow-down.svg";
    /// The sidebar, on the left.
    pub const SIDEBAR: &str = "lucide/panel-left.svg";
    /// The Files panel, on the right.
    pub const PANEL: &str = "lucide/panel-right.svg";
    pub const SEARCH: &str = "lucide/search.svg";
    pub const FILTER: &str = "lucide/sliders-horizontal.svg";
    /// Changed files, as a count.
    /// Open something elsewhere: in the editor, or a tab.
    pub const OPEN: &str = "lucide/square-arrow-out-up-right.svg";
    /// Show something in the file manager.
    pub const REVEAL: &str = "lucide/folder-open.svg";
    /// A folder expanded in a tree.
    pub const FOLDER_OPEN: &str = "lucide/folder-open.svg";
    pub const COLLAPSE: &str = "lucide/chevrons-down-up.svg";
    pub const MINIMIZE: &str = "lucide/minus.svg";
    pub const WINDOW_MAXIMIZE: &str = "lucide/square.svg";
    pub const WINDOW_RESTORE: &str = "lucide/copy.svg";
    pub const SPINNER: &str = "ui/spinner.svg";
    pub const PIN: &str = "lucide/pin.svg";
    pub const AUTO_APPROVE: &str = "lucide/zap.svg";
    pub const ASK_APPROVE: &str = "lucide/shield.svg";
    pub const DETACH: &str = "lucide/unplug.svg";
    /// A plain plus, without the quarter turn `PLUS` gets in an icon button.
    pub const ZOOM_IN: &str = "ui/zoom-in.svg";
    pub const WRAP: &str = "lucide/text-wrap.svg";
    pub const UNDO: &str = "lucide/undo-2.svg";
    pub const TAG: &str = "lucide/tag.svg";
    pub const COMMIT: &str = "lucide/git-commit-horizontal.svg";
    pub const FLARE_LEFT_FILL: &str = "ui/flare-left-fill.svg";
    pub const FLARE_LEFT_LINE: &str = "ui/flare-left-line.svg";
    pub const FLARE_RIGHT_FILL: &str = "ui/flare-right-fill.svg";
    pub const FLARE_RIGHT_LINE: &str = "ui/flare-right-line.svg";
    pub const SETTINGS: &str = "lucide/settings.svg";
    pub const LOOK: &str = "lucide/palette.svg";
    pub const STAR: &str = "lucide/star.svg";
    pub const HELP: &str = "lucide/circle-question-mark.svg";
    pub const KEYBOARD: &str = "lucide/keyboard.svg";
    pub const GLOBE: &str = "lucide/globe.svg";
    pub const CODE: &str = "lucide/code.svg";
    pub const PULL: &str = "lucide/git-pull-request.svg";
    pub const PULL_DRAFT: &str = "lucide/git-pull-request-draft.svg";
    pub const PULL_CLOSED: &str = "lucide/git-pull-request-closed.svg";
    pub const PULL_NEW: &str = "lucide/git-pull-request-create.svg";
    pub const MERGE: &str = "lucide/git-merge.svg";
    pub const CHECK: &str = "lucide/check.svg";
    pub const PASSED: &str = "lucide/circle-check.svg";
    pub const FAILED: &str = "lucide/circle-x.svg";
    pub const RUNNING: &str = "lucide/circle-dot.svg";
    pub const SKIPPED: &str = "lucide/circle-slash.svg";
    pub const WAITING: &str = "lucide/clock.svg";
    pub const CHECKS: &str = "lucide/list-checks.svg";
    pub const DIFF: &str = "lucide/file-diff.svg";
    pub const COMMENT: &str = "lucide/message-square.svg";
    pub const PERSON: &str = "lucide/user-round.svg";
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::AssetSource;

    #[test]
    fn light_mode_text_reads_on_every_surface() {
        let reads = |text: u32, surface: u32| {
            contrast(rgb8(look::on_light(text)), rgb8(look::on_light(surface)))
        };
        let surfaces = [
            CHROME,
            APP,
            PANE,
            BACKDROP,
            MENU_GROUND,
            MENU_CARD,
            MENU_HOVER,
        ];
        for surface in surfaces {
            for text in [TEXT, SUBTLE, MUTED, WARM, OK, WARN, RECOVERED, DANGER] {
                let ratio = reads(text, surface);
                assert!(ratio >= READS, "{text:06x} on {surface:06x}: {ratio:.2}");
            }
            let ratio = reads(FAINT, surface);
            assert!(ratio >= 3., "faint on {surface:06x}: {ratio:.2}");
        }
        // Pressed and raised rows still carry the main text.
        for surface in [RAISED, MENU_PRESS, SELECTION] {
            assert!(reads(TEXT, surface) >= READS && reads(SUBTLE, surface) >= READS);
        }
    }

    #[test]
    fn light_mode_darkens_pale_tints_only() {
        let ground = rgb8(look::on_light(CHROME));
        for tint in BADGES.into_iter().chain([ACCENT, 0xf2d48f, 0xc9cce0]) {
            assert!(contrast(rgb8(deepen(tint)), ground) >= READS, "{tint:06x}");
        }
        assert_eq!(deepen(0x2b67a5), 0x2b67a5);
    }

    #[test]
    fn selected_text_reads_on_a_dark_or_pale_selection() {
        for fill in [SELECTION, look::on_light(SELECTION), 0xf5e0dc, 0x283457] {
            let ratio = contrast(rgb8(text_on(fill)), rgb8(fill));
            assert!(ratio >= READS, "{fill:06x}: {ratio:.2}");
        }
    }

    #[test]
    fn kde_animation_speed_is_read_from_its_group() {
        use super::look::kde_factor;
        assert_eq!(kde_factor("[KDE]\nAnimationDurationFactor=0\n"), Some(0.));
        assert_eq!(
            kde_factor(
                "[General]\nAnimationDurationFactor=2\n[KDE]\nAnimationDurationFactor = 0.5"
            ),
            Some(0.5)
        );
        assert_eq!(kde_factor("[General]\nAnimationDurationFactor=0\n"), None);
        assert_eq!(kde_factor(""), None);
    }

    #[test]
    fn every_named_icon_is_bundled() {
        let named = [
            icon::CHEVRON_LEFT,
            icon::CHEVRON_RIGHT,
            icon::CHEVRON_DOWN,
            icon::FLARE_LEFT_FILL,
            icon::FLARE_LEFT_LINE,
            icon::FLARE_RIGHT_FILL,
            icon::FLARE_RIGHT_LINE,
            icon::CHEVRON_UP,
            icon::ARROW_UP,
            icon::ARROW_DOWN,
            icon::MAXIMIZE,
            icon::RESTORE,
            icon::WINDOW_RESTORE,
            icon::SEARCH,
            icon::STASH,
            icon::HISTORY,
            icon::SHOW,
            icon::HIDE,
            icon::OPEN,
            icon::REVEAL,
            icon::FOLDER_OPEN,
            icon::FILE_ADD,
            icon::FOLDER_ADD,
            icon::DUPLICATE,
            icon::PULL,
            icon::PULL_DRAFT,
            icon::PULL_CLOSED,
            icon::PULL_NEW,
            icon::MERGE,
            icon::CHECK,
            icon::PASSED,
            icon::FAILED,
            icon::RUNNING,
            icon::SKIPPED,
            icon::WAITING,
            icon::CHECKS,
            icon::DIFF,
            icon::COMMENT,
            icon::PERSON,
        ];
        for path in named {
            let found = crate::desktop::ui::icons::Assets
                .load(path)
                .expect("bundled assets load");
            assert!(found.is_some(), "{path} is not bundled");
        }
    }
}
