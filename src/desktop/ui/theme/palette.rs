//! A theme's colours: one slot per interface and syntax token, plus the
//! terminal's own. A theme names what it wants and the rest is worked out
//! from its background, text and terminal colours.
use super::{READS, contrast, luminance, readable, rgb8};
use crate::terminal::surface::Colors;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

macro_rules! slots {
    ($($section:literal { $($slot:ident = $key:literal),+ $(,)? })+) => {
        /// A colour the interface or the editor paints with.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Slot { $($($slot),+),+ }

        impl Slot {
            /// Every slot, with where a theme file sets it.
            pub const ALL: &'static [(Slot, &'static str, &'static str)] =
                &[$($((Slot::$slot, $section, $key)),+),+];
        }
    };
}

slots! {
    "ui" {
        // Surfaces, from the edge of the window in.
        Chrome = "sidebar",
        App = "window",
        Pane = "panel",
        Backdrop = "backdrop",
        Raised = "raised",
        MenuGround = "menu",
        MenuCard = "menu_card",
        MenuHover = "menu_hover",
        MenuPress = "menu_press",
        Border = "border",
        Selection = "selection",
        Text = "text",
        Subtle = "text_secondary",
        Muted = "text_muted",
        Faint = "text_faint",
        Accent = "accent",
        Warm = "highlight",
        Ok = "success",
        Warn = "warning",
        Recovered = "info",
        Danger = "danger",
    }
    "syntax" {
        Comment = "comment",
        Str = "string",
        Number = "number",
        Keyword = "keyword",
        Function = "function",
        TypeName = "type",
        Constant = "constant",
    }
}

pub const SLOTS: usize = Slot::ALL.len();
pub type Slots = [u32; SLOTS];

/// The terminal's colours, as the theme's author chose them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Terminal {
    pub foreground: u32,
    pub background: u32,
    pub cursor: u32,
    pub selection: u32,
    pub ansi: [u32; 16],
}

impl Terminal {
    pub fn colors(&self) -> Colors {
        Colors {
            foreground: rgb8(self.foreground),
            background: rgb8(self.background),
            cursor: rgb8(self.cursor),
            ansi: self.ansi.map(rgb8),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Theme {
    pub name: String,
    pub author: String,
    pub light: bool,
    pub slots: Slots,
    pub terminal: Terminal,
}

impl Theme {
    pub fn get(&self, slot: Slot) -> u32 {
        self.slots[slot as usize]
    }
}

/// What a theme file says, before the gaps are filled.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Draft {
    pub name: String,
    pub author: String,
    /// Only for a file that names no background.
    pub light: Option<bool>,
    pub background: Option<u32>,
    pub foreground: Option<u32>,
    pub accent: Option<u32>,
    pub cursor: Option<u32>,
    pub selection: Option<u32>,
    pub ansi: [Option<u32>; 16],
    pub slots: [Option<u32>; SLOTS],
}

/// Limora Dark's and Limora Light's text, for a file that names none.
const PLAIN: [(u32, u32); 2] = [(0x1d1e22, 0xe2e3e8), (0xfbfbfd, 0x23242b)];
const PLAIN_ANSI: [[u32; 8]; 2] = [
    [
        0x2a2b30, 0xf28fad, 0xa6dba0, 0xf2d48f, 0x8fb4f2, 0xc6a5f2, 0x8fd9d0, 0xc9cce0,
    ],
    [
        0x23242b, 0xc2335f, 0x2f7d3a, 0x8a6a00, 0x2f63b8, 0x7a3fc2, 0x1f7f75, 0x666975,
    ],
];

impl Draft {
    /// Whether the file named any colour at all.
    pub fn is_empty(&self) -> bool {
        let named = [
            self.background,
            self.foreground,
            self.accent,
            self.cursor,
            self.selection,
        ];
        !named
            .iter()
            .chain(&self.ansi)
            .chain(&self.slots)
            .any(Option::is_some)
    }

    pub fn set(&mut self, slot: Slot, color: Option<u32>) {
        self.slots[slot as usize] = color.or(self.slots[slot as usize]);
    }

    /// This draft over the theme it extends. Another background makes the
    /// base's interface colours the wrong ones, so they are worked out again.
    pub fn over(self, base: &Draft) -> Draft {
        let moved = self.background.is_some() && self.background != base.background;
        let mut slots = self.slots;
        for (index, slot) in slots.iter_mut().enumerate() {
            let (which, section, _) = Slot::ALL[index];
            let stale =
                (moved && section == "ui") || (self.accent.is_some() && which == Slot::Accent);
            if slot.is_none() && !stale {
                *slot = base.slots[index];
            }
        }
        let mut ansi = self.ansi;
        for (own, base) in ansi.iter_mut().zip(base.ansi) {
            *own = own.or(base);
        }
        Draft {
            name: self.name,
            author: if self.author.is_empty() {
                base.author.clone()
            } else {
                self.author
            },
            light: self.light.or(base.light),
            background: self.background.or(base.background),
            foreground: self.foreground.or(base.foreground),
            accent: self.accent.or(base.accent),
            cursor: self.cursor.or(base.cursor),
            selection: self.selection.or(base.selection),
            ansi,
            slots,
        }
    }

    /// The finished theme.
    pub fn build(&self) -> Theme {
        let light = match (self.background, self.foreground) {
            (Some(back), Some(text)) => luminance(rgb8(back)) > luminance(rgb8(text)),
            // Black and white text read equally well on this luminance.
            (Some(back), None) => luminance(rgb8(back)) > 0.179,
            (None, Some(text)) => luminance(rgb8(text)) <= 0.179,
            (None, None) => self.light.unwrap_or(false),
        };
        let plain = PLAIN[usize::from(light)];
        let background = self.background.unwrap_or(plain.0);
        let foreground = self.foreground.unwrap_or(plain.1);
        let ansi = self.ansi(background, foreground, light);
        let accent = self.accent.unwrap_or(ansi[4]);
        let derived = derive(background, foreground, accent, &ansi, light);
        let mut slots = derived;
        for (slot, own) in slots.iter_mut().zip(self.slots) {
            *slot = own.unwrap_or(*slot);
        }
        // Comments are muted text, whichever way that was set.
        if self.slots[Slot::Comment as usize].is_none() {
            slots[Slot::Comment as usize] = slots[Slot::Muted as usize];
        }
        Theme {
            name: self.name.clone(),
            author: self.author.clone(),
            light,
            slots,
            terminal: Terminal {
                foreground,
                background,
                cursor: self.cursor.unwrap_or(foreground),
                selection: self.selection.unwrap_or(slots[Slot::Selection as usize]),
                ansi,
            },
        }
    }

    /// The sixteen terminal colours. A bright one left out is its normal one
    /// moved toward the text.
    fn ansi(&self, background: u32, foreground: u32, light: bool) -> [u32; 16] {
        std::array::from_fn(|index| {
            let normal = |index: usize| {
                self.ansi[index].unwrap_or(match index {
                    0 if light => foreground,
                    0 => mix(background, foreground, 0.08),
                    _ => PLAIN_ANSI[usize::from(light)][index],
                })
            };
            match index {
                0..8 => normal(index),
                8 => self.ansi[8].unwrap_or_else(|| mix(background, foreground, 0.4)),
                _ => self.ansi[index].unwrap_or_else(|| mix(normal(index - 8), foreground, 0.15)),
            }
        })
    }
}

/// `a` moved the fraction `t` of the way to `b`.
pub fn mix(a: u32, b: u32, t: f32) -> u32 {
    let channel = |shift: u32| {
        let (a, b) = ((a >> shift & 0xff) as f32, (b >> shift & 0xff) as f32);
        ((a + (b - a) * t).round() as u32) << shift
    };
    channel(16) | channel(8) | channel(0)
}

/// Every slot from a theme's main colours. Text is moved away from the
/// hardest surface it sits on until it reads.
fn derive(back: u32, text: u32, accent: u32, ansi: &[u32; 16], light: bool) -> Slots {
    const BLACK: u32 = 0;
    const WHITE: u32 = 0xffffff;
    let up = |t| mix(back, text, t);
    let down = |t| mix(back, BLACK, t);
    // Limora Dark's and Limora Light's own steps between surfaces.
    let [chrome, app, pane, menu, card] = if light {
        [
            up(0.07),
            up(0.05),
            up(0.02),
            up(0.07),
            mix(back, WHITE, 0.5),
        ]
    } else {
        [down(0.41), down(0.35), down(0.18), down(0.52), down(0.2)]
    };
    let [raised, hover, press, border] = if light {
        [up(0.1), up(0.07), up(0.13), up(0.19)]
    } else {
        [up(0.05), up(0.06), up(0.1), up(0.15)]
    };
    let ground = if light && luminance(rgb8(chrome)) < luminance(rgb8(hover)) {
        chrome
    } else {
        hover
    };
    let reads = |color, least| readable(color, ground, least, light);
    let main = reads(text, 7.);
    let tone = |color| reads(color, READS);
    let muted = reads(mix(main, back, 0.4), READS);
    let accent = tone(accent);
    let mut slots = [0; SLOTS];
    for &(slot, ..) in Slot::ALL {
        slots[slot as usize] = match slot {
            Slot::Chrome => chrome,
            Slot::App => app,
            Slot::Pane => pane,
            Slot::Backdrop => back,
            Slot::Raised => raised,
            Slot::MenuGround => menu,
            Slot::MenuCard => card,
            Slot::MenuHover => hover,
            Slot::MenuPress => press,
            Slot::Border => border,
            Slot::Selection => selection(back, accent, main),
            Slot::Text => main,
            Slot::Subtle => reads(mix(main, back, 0.2), 5.5),
            Slot::Muted | Slot::Comment => muted,
            Slot::Faint => reads(mix(main, back, 0.65), 3.),
            Slot::Accent => accent,
            Slot::Warm | Slot::Number => tone(ansi[3]),
            Slot::Ok | Slot::Str => tone(ansi[2]),
            Slot::Warn => tone(mix(ansi[3], ansi[1], 0.35)),
            Slot::Recovered | Slot::Function => tone(ansi[4]),
            Slot::Danger => tone(ansi[1]),
            Slot::Keyword => tone(ansi[5]),
            Slot::TypeName => tone(ansi[6]),
            Slot::Constant => tone(ansi[9]),
        };
    }
    slots
}

/// The background tinted with the accent, as far as the text on it reads.
fn selection(back: u32, accent: u32, text: u32) -> u32 {
    (0..=5)
        .map(|step| mix(back, accent, 0.25 - step as f32 * 0.05))
        .find(|fill| contrast(rgb8(text), rgb8(*fill)) >= 5.5)
        .unwrap_or(back)
}

/// The colours painted now. They start as Limora Dark's.
static PAINTED: std::sync::LazyLock<[AtomicU32; SLOTS]> =
    std::sync::LazyLock::new(|| super::library::default_theme().slots.map(AtomicU32::new));

pub(super) fn painted(slot: Slot) -> u32 {
    PAINTED[slot as usize].load(Relaxed)
}

/// Paint with these colours from the next frame; whether any changed.
pub(super) fn paint(slots: &Slots) -> bool {
    let mut changed = false;
    for (painted, slot) in PAINTED.iter().zip(slots) {
        changed |= painted.swap(*slot, Relaxed) != *slot;
    }
    changed
}
