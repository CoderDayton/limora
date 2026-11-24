use super::{Tooltip, glyph, status_item, zpx};
use crate::desktop::ui::theme::{self, radius, size, space};
use gpui::{
    ClipboardItem, Div, ElementId, InteractiveElement, ParentElement, SharedString, Stateful,
    StatefulInteractiveElement, Styled,
};

/// A status-bar entry showing `text` that reveals `full` in a tooltip and
/// copies it on click.
pub(crate) fn copy_chip(
    id: impl Into<ElementId>,
    icon: &'static str,
    text: impl Into<SharedString>,
    full: impl Into<SharedString>,
) -> Stateful<Div> {
    let full: SharedString = full.into();
    let copied = full.clone();
    status_item(theme::token::text_muted())
        .id(id)
        .h(zpx(size::ROW - 4.))
        .px(zpx(space::S8))
        .rounded(zpx(radius::MD))
        .cursor_pointer()
        .hover(|chip| {
            chip.bg(theme::token::raised())
                .text_color(theme::token::text())
        })
        .child(glyph(icon, size::ICON_SMALL, theme::token::text_muted()))
        .child(text.into())
        .tooltip(Tooltip::build(full, Some("Click to copy".into())))
        .on_click(move |_, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(copied.to_string()))
        })
}
