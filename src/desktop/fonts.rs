//! Fonts built into the app, so it looks the same without them installed.
//! Sources and licences are in `assets/fonts/`.
use std::borrow::Cow;

macro_rules! font {
    ($file:literal) => {
        Cow::Borrowed(
            include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/fonts/", $file)) as &[u8],
        )
    };
}

/// Every bundled face, for `TextSystem::add_fonts`.
pub fn all() -> Vec<Cow<'static, [u8]>> {
    vec![
        font!("Geist-Regular.otf"),
        font!("Geist-Medium.otf"),
        font!("Geist-SemiBold.otf"),
        font!("Geist-Bold.otf"),
        font!("JetBrainsMono-Variable.ttf"),
        font!("JetBrainsMono-Italic-Variable.ttf"),
        font!("SymbolsNerdFont-Regular.ttf"),
    ]
}

/// Nerd Font icons live in the Private Use Areas.
pub fn is_icon(ch: char) -> bool {
    matches!(ch, '\u{E000}'..='\u{F8FF}' | '\u{F0000}'..='\u{FFFFD}')
}

#[cfg(test)]
mod tests {
    use super::is_icon;

    #[test]
    fn icons_are_the_private_use_areas() {
        assert!(is_icon('\u{E0A0}')); // powerline branch
        assert!(is_icon('\u{F0616}')); // material expand
        assert!(!is_icon('a'));
        assert!(!is_icon('─'));
    }
}
