use super::{Slot, color};
use gpui::Hsla;

pub fn chrome() -> Hsla {
    color(Slot::Chrome)
}

pub fn app() -> Hsla {
    color(Slot::App)
}

pub fn pane() -> Hsla {
    color(Slot::Pane)
}

pub fn backdrop() -> Hsla {
    color(Slot::Backdrop)
}

pub fn raised() -> Hsla {
    color(Slot::Raised)
}

pub fn menu_ground() -> Hsla {
    color(Slot::MenuGround)
}

pub fn menu_card() -> Hsla {
    color(Slot::MenuCard)
}

pub fn menu_hover() -> Hsla {
    color(Slot::MenuHover)
}

pub fn menu_press() -> Hsla {
    color(Slot::MenuPress)
}

pub fn scrim() -> Hsla {
    gpui::black().opacity(if super::look::light() { 0.3 } else { 0.55 })
}

pub fn raised_soft() -> Hsla {
    color(Slot::Raised).opacity(0.6)
}

pub fn raised_faint() -> Hsla {
    color(Slot::Raised).opacity(0.35)
}

pub fn row_glow() -> Hsla {
    color(Slot::Raised).blend(color(Slot::Border).opacity(0.5))
}

pub fn wash(c: Hsla) -> Hsla {
    c.opacity(0.04)
}

pub fn hover() -> Hsla {
    color(Slot::Text).opacity(0.06)
}

pub fn hover_raised() -> Hsla {
    color(Slot::Text).opacity(0.08)
}

pub fn selected() -> Hsla {
    color(Slot::Selection)
}

pub fn tint(solid: Hsla) -> Hsla {
    solid.opacity(0.12)
}

pub fn edge(solid: Hsla) -> Hsla {
    solid.opacity(0.3)
}

pub fn track() -> Hsla {
    color(Slot::Text).opacity(0.1)
}

pub fn text() -> Hsla {
    color(Slot::Text)
}

pub fn text_secondary() -> Hsla {
    color(Slot::Subtle)
}

pub fn text_muted() -> Hsla {
    color(Slot::Muted)
}

pub fn text_faint() -> Hsla {
    color(Slot::Faint)
}

pub fn dimmed(tint: Hsla) -> Hsla {
    tint.opacity(0.45)
}

pub fn border() -> Hsla {
    color(Slot::Border)
}

pub fn border_faint() -> Hsla {
    color(Slot::Raised).blend(color(Slot::Border).opacity(0.25))
}

pub fn border_subtle() -> Hsla {
    color(Slot::Border).opacity(0.6)
}

pub fn focus() -> Hsla {
    color(Slot::Accent)
}

pub fn focus_ring() -> Hsla {
    color(Slot::Accent).opacity(0.7)
}

pub fn highlight() -> Hsla {
    color(Slot::Warm).opacity(0.25)
}

pub fn thumb() -> Hsla {
    color(Slot::Text).opacity(0.2)
}

pub fn thumb_hover() -> Hsla {
    color(Slot::Text).opacity(0.32)
}

pub fn thumb_drag() -> Hsla {
    color(Slot::Text).opacity(0.38)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Neutral,
    Accent,
    Ok,
    Warn,
    Warm,
    Danger,
    Recovered,
}

impl Tone {
    pub fn solid(self) -> Hsla {
        color(match self {
            Tone::Neutral => Slot::Muted,
            Tone::Accent => Slot::Accent,
            Tone::Ok => Slot::Ok,
            Tone::Warn => Slot::Warn,
            Tone::Warm => Slot::Warm,
            Tone::Danger => Slot::Danger,
            Tone::Recovered => Slot::Recovered,
        })
    }

    pub fn tint(self) -> Hsla {
        tint(self.solid())
    }

    pub fn tint_strong(self) -> Hsla {
        self.solid().opacity(0.2)
    }

    pub fn edge(self) -> Hsla {
        edge(self.solid())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tones_shade_from_one_colour() {
        let solids = [
            Tone::Accent,
            Tone::Ok,
            Tone::Warn,
            Tone::Warm,
            Tone::Danger,
            Tone::Recovered,
        ]
        .map(Tone::solid);
        for (i, a) in solids.iter().enumerate() {
            assert!(solids[i + 1..].iter().all(|b| a != b));
        }
        for tone in [Tone::Accent, Tone::Danger, Tone::Ok] {
            let solid = tone.solid();
            assert!(tone.tint().a < tone.edge().a);
            assert!(tone.edge().a < solid.a);
        }
    }
}
