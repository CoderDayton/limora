use super::{Tooltip, glyph, status_item, zpx};
use crate::desktop::theme::{self, color, size};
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
    status_item(theme::MUTED)
        .id(id)
        .h(zpx(size::ROW - 4.))
        .px(zpx(8.))
        .rounded(zpx(size::CONTROL_RADIUS))
        .cursor_pointer()
        .hover(|chip| chip.bg(color(theme::RAISED)).text_color(color(theme::TEXT)))
        .child(glyph(icon, size::ICON_SMALL, color(theme::MUTED)))
        .child(text.into())
        .tooltip(Tooltip::build(full, Some("Click to copy".into())))
        .on_click(move |_, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(copied.to_string()))
        })
}
