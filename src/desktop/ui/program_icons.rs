//! Icons for known programs, coding agents and shells, matched by the name of
//! the program in front on a terminal. The icons are SVGs under
//! `assets/programs`, drawn on a 16-unit grid at 64px so they stay sharp
//! when GPUI rasterises them at their own size and scales down.
use super::{components::zpx, theme::look};
use gpui::{Image, ImageFormat, IntoElement, ParentElement, Styled, div, rgb, svg};
use std::sync::{Arc, OnceLock};

macro_rules! icon {
    ($file:literal) => {
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/programs/",
            $file
        ))
    };
}

/// Executable names, as the program in front reports them, and their icon.
const PROGRAMS: &[(&[&str], &[u8])] = &[
    // Agents
    (&["claude"], icon!("claude.svg")),
    (&["codex"], icon!("codex.svg")),
    (&["opencode", "opencode2"], icon!("opencode2.svg")),
    (&["hermes"], icon!("hermes.svg")),
    (&["pi"], icon!("pi.svg")),
    (&["omp"], icon!("omp.svg")),
    (&["cursor-agent", "cursor"], icon!("cursor.svg")),
    (&["gemini"], icon!("gemini.svg")),
    (&["aider"], icon!("aider.svg")),
    (&["amp"], icon!("amp.svg")),
    (&["goose"], icon!("goose.svg")),
    (&["crush"], icon!("crush.svg")),
    (&["qwen"], icon!("qwen.svg")),
    (&["copilot"], icon!("copilot.svg")),
    (&["droid"], icon!("droid.svg")),
    // Shells
    (&["zsh"], icon!("zsh.svg")),
    (&["bash"], icon!("bash.svg")),
    (&["fish"], icon!("fish.svg")),
    (&["nu"], icon!("nu.svg")),
    (&["pwsh", "powershell"], icon!("pwsh.svg")),
];

/// The grays that only show on a dark theme.
const PALE: [&str; 4] = ["#E6E6EA", "#EEEEEE", "#DCDCE2", "#C0C1C8"];

/// The icon for anything not listed: other shells and programs.
const TERMINAL: &[u8] = icon!("terminal.svg");

/// Limora's own logo: the lemur on its off-white tile, `size` wide. Both
/// are drawn as shapes, so it is as sharp as the screen allows.
pub(crate) fn logo(size: f32) -> impl IntoElement {
    div()
        .flex_none()
        .size(zpx(size))
        .rounded(zpx(size * 112. / 512.))
        .bg(rgb(0xf6f1e7))
        .child(
            svg()
                .path("ui/lemur.svg")
                .size_full()
                .text_color(rgb(0x2a2522)),
        )
}

/// The icon for the program called `name`, or the terminal icon. Each icon
/// is decoded once per theme lightness and shared.
pub(crate) fn icon(name: &str) -> Arc<Image> {
    static ICONS: [OnceLock<Vec<Arc<Image>>>; 2] = [OnceLock::new(), OnceLock::new()];
    let light = look::light();
    let icons = ICONS[usize::from(light)].get_or_init(|| {
        PROGRAMS
            .iter()
            .map(|(_, svg)| *svg)
            .chain([TERMINAL])
            .map(|svg| {
                let svg = if light { inked(svg) } else { svg.to_vec() };
                Arc::new(Image::from_bytes(ImageFormat::Svg, svg))
            })
            .collect()
    });
    icons[index(name)].clone()
}

/// An icon drawn in pale gray, in dark gray for a light theme. The terminal
/// brings its own dark ground.
fn inked(svg: &[u8]) -> Vec<u8> {
    let text = String::from_utf8_lossy(svg);
    if svg == TERMINAL || !PALE.iter().any(|pale| text.contains(pale)) {
        return svg.to_vec();
    }
    // Details cut out of the pale shape trade places with it.
    let mut text = text.replace("#1B1B1F", "#F0F1F5");
    for pale in PALE {
        text = text.replace(pale, "#4A4C58");
    }
    text.into_bytes()
}

/// `name`'s place in [`PROGRAMS`], or one past the end for the terminal.
fn index(name: &str) -> usize {
    PROGRAMS
        .iter()
        .position(|(names, _)| names.contains(&name))
        .unwrap_or(PROGRAMS.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn programs_are_found_by_any_of_their_names() {
        assert_eq!(index("claude"), 0);
        assert_eq!(index("cursor"), index("cursor-agent"));
        assert_eq!(index("cargo"), PROGRAMS.len());
    }

    #[test]
    fn every_icon_is_an_svg_and_names_are_unique() {
        let mut seen = std::collections::HashSet::new();
        for (names, svg) in PROGRAMS {
            assert!(svg.starts_with(b"<svg"), "{names:?}");
            for name in *names {
                assert!(seen.insert(*name), "{name} listed twice");
            }
        }
        assert!(TERMINAL.starts_with(b"<svg"));
    }

    #[test]
    fn pale_icons_turn_dark_and_colored_ones_stay() {
        let zsh = String::from_utf8(inked(PROGRAMS[index("zsh")].1)).unwrap();
        assert!(zsh.contains("#4A4C58") && !zsh.contains("#C0C1C8"));
        let claude = PROGRAMS[index("claude")].1;
        assert_eq!(inked(claude), claude);
        assert_eq!(inked(TERMINAL), TERMINAL);
    }
}
