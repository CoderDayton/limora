//! Design tokens for the desktop. See `docs/plans/06-design-direction.md`:
//! Herdr's blue-gray and lavender base, the teaching session's type and one warm
//! accent, and Orca's file-panel badges.
use crate::terminal::surface::Colors;
use ghostty_vt::style::RgbColor;
use gpui::{Hsla, rgb};

/// Interface text.
pub const SANS: &str = "Geist";
/// Labels, metadata, and paths.
pub const MONO: &str = "JetBrains Mono";
/// Large titles.
pub const SERIF: &str = "DejaVu Serif";
/// Terminal cells and icons; the Nerd Font build carries prompt and UI glyphs.
pub const TERMINAL: &str = "JetBrainsMono Nerd Font Mono";

pub const APP: u32 = 0x16171e;
pub const PANE: u32 = 0x1b1c25;
pub const RAISED: u32 = 0x23242f;
pub const SELECTED: u32 = 0x2a2b3a;
pub const BORDER: u32 = 0x282937;
pub const TEXT: u32 = 0xe3e5f0;
pub const SUBTLE: u32 = 0xb4b7cc;
pub const MUTED: u32 = 0x7d8099;
pub const FAINT: u32 = 0x50536a;
pub const ACCENT: u32 = 0xb3a4f7;
pub const WARM: u32 = 0xe9c46a;
pub const OK: u32 = 0x9fd7a0;
pub const WARN: u32 = 0xe0b070;
pub const DANGER: u32 = 0xf28fad;
pub const SELECTION: u32 = 0x3b3760;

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
        foreground: rgb8(0xdfe2f2),
        background: rgb8(PANE),
        cursor: rgb8(0xc7bbff),
        ansi: [
            rgb8(0x2c2e40),
            rgb8(0xf28fad),
            rgb8(0xa6dba0),
            rgb8(0xf2d48f),
            rgb8(0x8fb4f2),
            rgb8(0xc6a5f2),
            rgb8(0x8fd9d0),
            rgb8(0xc9cce0),
            rgb8(0x5a5d78),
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
