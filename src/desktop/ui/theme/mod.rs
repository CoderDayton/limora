//! Design tokens for the desktop. See `docs/plans/06-design-direction.md`:
//! Herdr's blue-gray and lavender base, the teaching session's type and one warm
//! accent, and Orca's file-panel badges. Every colour comes from the theme
//! showing: `palette` holds its slots, `library` the themes there are.
use crate::terminal::{Ground, surface::Colors};
use ghostty_vt::style::RgbColor;
use gpui::{Hsla, rgb};
pub(crate) use palette::{Slot, Theme};

pub(crate) mod file;
pub(crate) mod foreign;
pub(crate) mod library;
pub(crate) mod palette;

/// Interface text.
pub const SANS: &str = "Geist";
/// Labels, metadata, and paths.
pub const MONO: &str = "JetBrains Mono";
/// Terminal cells. Nerd Font icons in them come from [`ICONS`], fitted to
/// the cell (`paint::icon`).
pub const TERMINAL: &str = "JetBrains Mono";
/// Interface and terminal icons. All fonts here are bundled (`fonts.rs`).
pub const ICONS: &str = "Symbols Nerd Font";

/// Herdr's lavender, and what light themes show for it when it is picked.
const LAVENDER: u32 = 0xb3a4f7;
const DEEP_LAVENDER: u32 = 0x654ee2;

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

/// A slot of the theme that is showing.
pub fn color(slot: Slot) -> Hsla {
    rgb(palette::painted(slot)).into()
}

/// Paint the interface and editor with one theme and terminals with another,
/// usually the same. `accent` is the user's own pick. Whether anything changed.
pub fn show(interface: &Theme, terminal: &Theme, accent: Option<u32>) -> bool {
    let mut slots = interface.slots;
    if let Some(accent) = accent {
        slots[Slot::Accent as usize] = if interface.light {
            deepen_on(accent, interface.get(Slot::Chrome))
        } else {
            accent
        };
    }
    let mut changed = palette::paint(&slots);
    changed |= look::set_light(interface.light);
    if let Ok(mut painted) = SCREEN.write() {
        changed |= painted.replace(terminal.terminal) != Some(terminal.terminal);
    }
    changed
}

/// A picked tint (a tab's, a space's, an accent) as it shows now: a light
/// theme darkens a pale one until it reads.
pub fn hue(value: u32) -> Hsla {
    rgb(if look::light() { deepen(value) } else { value }).into()
}

/// The contrast body text needs, per WCAG.
const READS: f32 = 4.5;

/// `value`, its hue kept, dark enough to read on the light theme showing.
pub(crate) fn deepen(value: u32) -> u32 {
    deepen_on(value, palette::painted(Slot::Chrome))
}

fn deepen_on(value: u32, ground: u32) -> u32 {
    let value = if value == LAVENDER {
        DEEP_LAVENDER
    } else {
        value
    };
    readable(value, ground, READS, true)
}

/// `value`, its hue kept, moved away from `ground` until its contrast is
/// `least`: darker on a light theme, lighter on a dark one.
fn readable(value: u32, ground: u32, least: f32, light: bool) -> u32 {
    let ground = rgb8(ground);
    let mut tint: Hsla = rgb(value).into();
    let mut moved = value;
    while contrast(rgb8(moved), ground) < least {
        tint.l += if light { -0.01 } else { 0.01 };
        if !(0. ..=1.).contains(&tint.l) {
            return if light { 0 } else { 0xffffff };
        }
        moved = u32::from(gpui::Rgba::from(tint)) >> 8;
    }
    moved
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

    pub struct Look {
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

    /// Whether the interface's theme is a light one.
    pub fn light() -> bool {
        LIGHT.load(Relaxed)
    }

    pub(super) fn set_light(light: bool) -> bool {
        LIGHT.swap(light, Relaxed) != light
    }

    pub fn set(look: Look) {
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
        const TNUM: gpui::FontFeatureTag = gpui::FontFeatureTag::expect_valid(*b"tnum");
        TABULAR
            .load(Relaxed)
            .then(|| gpui::FontFeatures::new([(TNUM, 1)]))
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

/// The colours terminals paint with, once a theme is chosen.
static SCREEN: std::sync::RwLock<Option<palette::Terminal>> = std::sync::RwLock::new(None);

fn terminal() -> palette::Terminal {
    SCREEN
        .read()
        .ok()
        .and_then(|terminal| *terminal)
        .unwrap_or_else(|| library::default_theme().terminal)
}

/// The fill behind selected terminal text, and the text on it.
pub fn terminal_selection() -> (Hsla, Hsla) {
    let fill = terminal().selection;
    (rgb(fill).into(), rgb(text_on(fill)).into())
}

/// Near-white or near-black, whichever reads better on `fill`.
fn text_on(fill: u32) -> u32 {
    let [light, dark] = [0xf0f5fa, 0x16171c];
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
    let terminal = terminal();
    Ground {
        foreground: terminal.foreground,
        background: if look::match_interface() {
            palette::painted(Slot::Pane)
        } else {
            terminal.background
        },
    }
}

/// The theme's terminal colours. Programs that set their own still win.
pub fn terminal_colors() -> Colors {
    terminal().colors()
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
    /// The floating space, and its small preview.
    pub const FLOAT: &str = "lucide/picture-in-picture-2.svg";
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
    pub const CORE: &str = "lucide/server.svg";
    pub const LOOK: &str = "lucide/palette.svg";
    pub const STAR: &str = "lucide/star.svg";
    pub const HELP: &str = "lucide/circle-question-mark.svg";
    pub const KEYBOARD: &str = "lucide/keyboard.svg";
    pub const GLOBE: &str = "lucide/globe.svg";
    pub const LINK: &str = "lucide/link.svg";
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
    fn light_themes_darken_pale_tints_only() {
        for theme in library::built_in().iter().filter(|theme| theme.light) {
            let ground = theme.get(Slot::Chrome);
            for tint in BADGES.into_iter().chain([LAVENDER, 0xf2d48f, 0xc9cce0]) {
                let ratio = contrast(rgb8(deepen_on(tint, ground)), rgb8(ground));
                assert!(ratio >= READS, "{}: {tint:06x} {ratio:.2}", theme.name);
            }
        }
        assert_eq!(deepen_on(0x2b67a5, 0xeceef2), 0x2b67a5);
    }

    #[test]
    fn selected_terminal_text_reads_in_every_theme() {
        for theme in library::built_in() {
            let fill = theme.terminal.selection;
            let ratio = contrast(rgb8(text_on(fill)), rgb8(fill));
            assert!(ratio >= READS, "{}: {ratio:.2}", theme.name);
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
            icon::FLOAT,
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
