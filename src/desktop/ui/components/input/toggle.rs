//! Small on/off switches for inside an input, and the search switches built
//! from them: Match case, Whole word and Regex, also on Alt+C, Alt+W, Alt+R.
use crate::desktop::{
    editor::core::search::SearchOptions,
    ui::{
        components::{SNAPPY, Tip, Tooltip, lit, mix, zpx},
        theme::{self, size, space},
    },
};
use gpui::{prelude::*, *};
use std::rc::Rc;

/// `label` in a small square that lights while `on`.
pub(crate) fn input_toggle(
    id: impl Into<ElementId>,
    label: &'static str,
    tooltip: Tooltip,
    on: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let id = id.into();
    div()
        .id(id.clone())
        .h(zpx(size::ROW - 10.))
        .min_w(zpx(size::ROW - 10.))
        .px(zpx(space::S4))
        .flex()
        .items_center()
        .justify_center()
        .rounded(zpx(theme::radius::XS))
        .border(px(1.))
        .cursor_pointer()
        .font_family(theme::MONO)
        .text_size(zpx(size::META))
        .hover(|toggle| toggle.bg(lit()))
        .child(label)
        .tip(tooltip)
        .on_click(on_click)
        .with_spring(
            (id, "on"),
            SpringAnimation::new(SNAPPY).to(on),
            |toggle, phase| {
                let lit = phase.0.clamp(0., 1.);
                let accent = theme::token::Tone::Accent.solid();
                toggle
                    .border_color(accent.opacity(0.8 * lit))
                    .bg(accent.opacity(0.22 * lit))
                    .text_color(mix(
                        theme::token::text_muted(),
                        theme::token::text(),
                        phase.0,
                    ))
            },
        )
}

/// The three search switches, each calling `set` with the options it makes.
pub(crate) fn search_toggles(
    id: &'static str,
    options: SearchOptions,
    set: impl Fn(SearchOptions, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let set = Rc::new(set);
    let toggle = |which: usize, label, tooltip, on| {
        let set = set.clone();
        input_toggle((id, which), label, tooltip, on, move |_, window, cx| {
            set(flip(options, which), window, cx)
        })
    };
    div()
        .flex()
        .items_center()
        .gap(zpx(space::S2))
        .child(toggle(
            0,
            "Aa",
            Tooltip::new("Match case").keys("Alt+C"),
            options.case,
        ))
        .child(toggle(
            1,
            "ab",
            Tooltip::new("Whole word").keys("Alt+W"),
            options.word,
        ))
        .child(toggle(
            2,
            ".*",
            Tooltip::new("Regular expression").keys("Alt+R"),
            options.regex,
        ))
}

/// The options with Alt+C, Alt+W or Alt+R applied; `None` for other keys.
pub(crate) fn search_option_key(options: SearchOptions, key: &Keystroke) -> Option<SearchOptions> {
    let m = key.modifiers;
    if !m.alt || m.control || m.shift || m.platform {
        return None;
    }
    let which = ["c", "w", "r"].iter().position(|k| *k == key.key)?;
    Some(flip(options, which))
}

fn flip(mut options: SearchOptions, which: usize) -> SearchOptions {
    let flag = match which {
        0 => &mut options.case,
        1 => &mut options.word,
        _ => &mut options.regex,
    };
    *flag = !*flag;
    options
}

#[cfg(test)]
mod tests {
    use super::{SearchOptions, search_option_key};
    use gpui::{Keystroke, Modifiers};

    #[test]
    fn alt_letters_flip_one_switch() {
        let alt = |key: &str| Keystroke {
            modifiers: Modifiers {
                alt: true,
                ..Default::default()
            },
            key: key.into(),
            key_char: None,
        };
        let on = search_option_key(SearchOptions::default(), &alt("r")).unwrap();
        assert!(on.regex && !on.case && !on.word);
        assert!(!search_option_key(on, &alt("r")).unwrap().regex);
        assert!(search_option_key(on, &alt("x")).is_none());
        let plain = Keystroke {
            modifiers: Modifiers::default(),
            ..alt("c")
        };
        assert!(search_option_key(on, &plain).is_none());
    }
}
