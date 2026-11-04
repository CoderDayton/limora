//! Design tokens for the desktop. See `docs/plans/06-design-direction.md`:
//! Herdr's blue-gray and lavender base, the teaching session's type and one warm
//! accent, and Orca's file-panel badges.
use crate::terminal::surface::Colors;
use ghostty_vt::style::RgbColor;
use gpui::{Hsla, rgb};

/// Interface text.
pub const SANS: &str = "Geist";
/// Default interface text weight; headings use heavier weights explicitly.
pub const UI_WEIGHT: gpui::FontWeight = gpui::FontWeight::MEDIUM;
/// Labels, metadata, and paths.
pub const MONO: &str = "JetBrains Mono";
/// Terminal cells and icons; the Nerd Font build carries prompt and UI glyphs.
pub const TERMINAL: &str = "JetBrainsMono Nerd Font Mono";

// Neutral charcoal surfaces (teaching session) with a trace of Herdr's blue.
pub const APP: u32 = 0x131417;
pub const PANE: u32 = 0x18191c;
pub const RAISED: u32 = 0x1f2024;
pub const BORDER: u32 = 0x2e2f35;
pub const TEXT: u32 = 0xeaeaec;
pub const SUBTLE: u32 = 0xc0c1c8;
pub const MUTED: u32 = 0x8a8b93;
pub const FAINT: u32 = 0x5a5b63;
/// Herdr's lavender, kept for focus.
pub const ACCENT: u32 = 0xb3a4f7;
/// The teaching session's yellow, used sparingly for emphasis.
pub const WARM: u32 = 0xe8c15a;
pub const OK: u32 = 0x9fd7a0;
pub const WARN: u32 = 0xe0b070;
pub const DANGER: u32 = 0xf28fad;
pub const SELECTION: u32 = 0x3b3760;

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

/// Type and spacing scale, in design pixels at 100% zoom.
pub mod size {
    pub const BODY: f32 = 14.5;
    pub const SMALL: f32 = 13.5;
    pub const META: f32 = 12.;
    pub const LABEL: f32 = 11.;
    pub const ICON: f32 = 15.;
    pub const SIDEBAR: f32 = 280.;
    pub const FILES: f32 = 320.;
    pub const RADIUS: f32 = 10.;
    /// Border width, heavier to match the medium text weight.
    pub const BORDER: f32 = 1.5;
}

/// Badge colours for space initials, picked by name so they stay stable.
const BADGES: [u32; 7] = [
    0x5fbf8f, 0x3fb6a8, 0xe8834f, 0x5b8def, 0x9b7bf2, 0xe0679b, 0xd9a441,
];

pub fn color(value: u32) -> Hsla {
    rgb(value).into()
}

pub fn badge(name: &str) -> Hsla {
    let hash = name.bytes().fold(0u32, |hash, byte| {
        hash.wrapping_mul(31).wrapping_add(byte.into())
    });
    color(BADGES[hash as usize % BADGES.len()])
}

const fn rgb8(value: u32) -> RgbColor {
    RgbColor {
        r: (value >> 16) as u8,
        g: (value >> 8) as u8,
        b: value as u8,
    }
}

/// Soft pastel defaults. Programs that set their own colours still win.
pub fn terminal_colors() -> Colors {
    Colors {
        foreground: rgb8(0xe2e3e8),
        background: rgb8(PANE),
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

/// Nerd Font icons, drawn with `TERMINAL`.
pub mod icon {
    pub const TERMINAL: &str = "\u{f489}";
    pub const FOLDER: &str = "\u{f413}";
    pub const FILE: &str = "\u{f4a5}";
    pub const BRANCH: &str = "\u{f418}";
    pub const PENCIL: &str = "\u{f448}";
    pub const CHEVRON_RIGHT: &str = "\u{f460}";
    pub const CHEVRON_DOWN: &str = "\u{f47c}";
    pub const SIDEBAR: &str = "\u{f0db}";
    pub const AGENT: &str = "\u{f06a9}";
    pub const REFRESH: &str = "\u{f021}";
    pub const PLUS: &str = "\u{f44d}";
}
