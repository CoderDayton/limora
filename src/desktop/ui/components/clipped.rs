use super::{Tip, Tooltip};
use gpui::{Div, ElementId, InteractiveElement, ParentElement, SharedString, Stateful};

/// `line` holding `text`, with a tooltip of the full text while it is cut off.
pub(crate) fn clipped(
    id: impl Into<ElementId>,
    line: Div,
    text: impl Into<SharedString>,
) -> Stateful<Div> {
    let text: SharedString = text.into();
    line.id(id)
        .child(text.clone())
        .tip(Tooltip::new(text).if_cut_off().beside())
}
