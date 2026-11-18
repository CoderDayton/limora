use super::{
    ACCENT, APP, BACKDROP, BORDER, CHROME, DANGER, FAINT, MENU_CARD, MENU_GROUND, MENU_HOVER,
    MENU_PRESS, MUTED, OK, PANE, RAISED, RECOVERED, SELECTION, SUBTLE, TEXT, WARM, WARN, color,
};
use gpui::Hsla;

pub fn chrome() -> Hsla {
    color(CHROME)
}

pub fn app() -> Hsla {
    color(APP)
}

pub fn pane() -> Hsla {
    color(PANE)
}

pub fn backdrop() -> Hsla {
    color(BACKDROP)
}

pub fn raised() -> Hsla {
    color(RAISED)
}

pub fn menu_ground() -> Hsla {
    color(MENU_GROUND)
}

pub fn menu_card() -> Hsla {
    color(MENU_CARD)
}

pub fn menu_hover() -> Hsla {
    color(MENU_HOVER)
}

pub fn menu_press() -> Hsla {
    color(MENU_PRESS)
}

pub fn scrim() -> Hsla {
    gpui::black().opacity(0.55)
}

pub fn raised_soft() -> Hsla {
    color(RAISED).opacity(0.6)
}

pub fn raised_faint() -> Hsla {
    color(RAISED).opacity(0.35)
}

pub fn row_glow() -> Hsla {
    color(RAISED).blend(color(BORDER).opacity(0.5))
}

pub fn wash(c: Hsla) -> Hsla {
    c.opacity(0.04)
}

pub fn inset() -> Hsla {
    color(TEXT).opacity(0.035)
}

pub fn hover() -> Hsla {
    color(TEXT).opacity(0.06)
}

pub fn hover_raised() -> Hsla {
    color(TEXT).opacity(0.08)
}

pub fn selected() -> Hsla {
    color(SELECTION)
}

pub fn tint(solid: Hsla) -> Hsla {
    solid.opacity(0.12)
}

pub fn edge(solid: Hsla) -> Hsla {
    solid.opacity(0.3)
}

pub fn track() -> Hsla {
    color(TEXT).opacity(0.1)
}

pub fn text() -> Hsla {
    color(TEXT)
}

pub fn text_secondary() -> Hsla {
    color(SUBTLE)
}

pub fn text_muted() -> Hsla {
    color(MUTED)
}

pub fn text_faint() -> Hsla {
    color(FAINT)
}

pub fn dimmed(tint: Hsla) -> Hsla {
    tint.opacity(0.45)
}

pub fn border() -> Hsla {
    color(BORDER)
}

pub fn border_faint() -> Hsla {
    color(RAISED).blend(color(BORDER).opacity(0.25))
}

pub fn border_subtle() -> Hsla {
    color(BORDER).opacity(0.6)
}

pub fn focus() -> Hsla {
    color(ACCENT)
}

pub fn focus_ring() -> Hsla {
    color(ACCENT).opacity(0.7)
}

pub fn highlight() -> Hsla {
    color(WARM).opacity(0.25)
}

pub fn thumb() -> Hsla {
    color(TEXT).opacity(0.2)
}

pub fn thumb_hover() -> Hsla {
    color(TEXT).opacity(0.32)
}

pub fn thumb_drag() -> Hsla {
    color(TEXT).opacity(0.38)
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
            Tone::Neutral => MUTED,
            Tone::Accent => ACCENT,
            Tone::Ok => OK,
            Tone::Warn => WARN,
            Tone::Warm => WARM,
            Tone::Danger => DANGER,
            Tone::Recovered => RECOVERED,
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
