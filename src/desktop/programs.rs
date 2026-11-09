//! Icons for known programs, coding agents and shells, matched by the name of
//! the program in front on a terminal. The icons are SVGs under
//! `assets/programs`, drawn on a 16-unit grid at 64px so they stay sharp
//! when GPUI rasterises them at their own size and scales down.
use gpui::{Image, ImageFormat};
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

/// The icon for anything not listed: other shells and programs.
const TERMINAL: &[u8] = icon!("terminal.svg");

/// Limora's own logo: the lemur alone, on a transparent background.
pub(crate) fn logo() -> Arc<Image> {
    static LOGO: OnceLock<Arc<Image>> = OnceLock::new();
    LOGO.get_or_init(|| {
        let png = include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/limora-mark.png"
        ));
        Arc::new(Image::from_bytes(ImageFormat::Png, png.to_vec()))
    })
    .clone()
}

/// The icon for the program called `name`, or the terminal icon. Each icon
/// is decoded once and shared.
pub(crate) fn icon(name: &str) -> Arc<Image> {
    static ICONS: OnceLock<Vec<Arc<Image>>> = OnceLock::new();
    let icons = ICONS.get_or_init(|| {
        PROGRAMS
            .iter()
            .map(|(_, svg)| *svg)
            .chain([TERMINAL])
            .map(|svg| Arc::new(Image::from_bytes(ImageFormat::Svg, svg.to_vec())))
            .collect()
    });
    icons[index(name)].clone()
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
}
