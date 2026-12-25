//! Which key the app's shortcuts are held with: Cmd on a Mac, Ctrl elsewhere.
use gpui::Modifiers;

pub(crate) const MAC: bool = cfg!(target_os = "macos");

/// A shortcut's text or binding: `mac` on a Mac, else `other`.
pub(crate) const fn keys(mac: &'static str, other: &'static str) -> &'static str {
    if MAC { mac } else { other }
}

/// Whether the key shortcuts are held with is down.
pub(crate) fn held(modifiers: Modifiers) -> bool {
    if MAC {
        modifiers.platform
    } else {
        modifiers.control
    }
}
