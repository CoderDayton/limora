use super::{
    ACCENT, APP, BORDER, CHROME, DANGER, FAINT, MUTED, OK, PANE, RAISED, SELECTION, SUBTLE, TEXT,
    WARM, WARN, color,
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

pub fn raised() -> Hsla {
    color(RAISED)
}

pub fn scrim() -> Hsla {
    gpui::black().opacity(0.55)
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

pub fn focus() -> Hsla {
    color(ACCENT)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Neutral,
    Accent,
    Ok,
    Warn,
    Warm,
    Danger,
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
        })
    }

    pub fn tint(self) -> Hsla {
        tint(self.solid())
    }

    pub fn tint_strong(self) -> Hsla {
        self.solid().opacity(0.22)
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
        let solids =
            [Tone::Accent, Tone::Ok, Tone::Warn, Tone::Warm, Tone::Danger].map(Tone::solid);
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
