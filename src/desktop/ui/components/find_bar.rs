use super::{Input, InputState, Tooltip, icon_button, zpx};
use crate::desktop::ui::theme::{
    icon, size, space,
    token::{self, Tone},
};
use gpui::{prelude::*, *};

pub(crate) type Click = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

pub(crate) fn match_count(at: Option<usize>, total: usize, more: bool) -> (String, bool) {
    let more = if more { "+" } else { "" };
    match (at, total) {
        (_, 0) => ("No results".into(), true),
        (Some(at), total) => (format!("{at} of {total}{more}"), false),
        (None, total) => (format!("{total}{more} found"), false),
    }
}

pub(crate) fn find_field(state: &Entity<InputState>) -> Input {
    Input::new(state)
        .mono()
        .cleanable()
        .flex_1()
        .min_w(zpx(120.))
        .max_w(zpx(460.))
}

pub(crate) fn find_controls(
    id: &'static str,
    (status, bad): (String, bool),
    [(up, on_up), (down, on_down)]: [(Tooltip, Click); 2],
    on_close: Click,
) -> Div {
    let button = |which: usize, glyph: &'static str, tip: Tooltip, click: Click| {
        icon_button((id, which), glyph)
            .compact()
            .tooltip(tip)
            .on_click(click)
    };
    div()
        .flex()
        .items_center()
        .gap(zpx(space::S6))
        .when(!status.is_empty(), |controls| {
            controls.child(
                div()
                    .min_w(zpx(64.))
                    .max_w(zpx(180.))
                    .pr(zpx(space::S2))
                    .truncate()
                    .text_size(zpx(size::META))
                    .text_color(if bad {
                        Tone::Danger.solid()
                    } else {
                        token::text_muted()
                    })
                    .child(status),
            )
        })
        .child(button(0, icon::CHEVRON_UP, up, on_up))
        .child(button(1, icon::CHEVRON_DOWN, down, on_down))
        .child(button(
            2,
            icon::CLOSE,
            Tooltip::new("Close").keys("Escape"),
            on_close,
        ))
}

#[cfg(test)]
mod tests {
    use super::match_count;

    #[test]
    fn counts_read_as_position_of_total() {
        assert_eq!(match_count(Some(3), 5, false), ("3 of 5".into(), false));
        assert_eq!(match_count(Some(1), 10, true), ("1 of 10+".into(), false));
        assert_eq!(match_count(None, 4, false), ("4 found".into(), false));
        assert_eq!(match_count(None, 0, false), ("No results".into(), true));
    }
}
