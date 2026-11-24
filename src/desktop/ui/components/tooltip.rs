use super::{line, zpx};
use crate::desktop::ui::theme::{self, radius, size, space, token};
use gpui::{
    AnyView, App, AppContext, Context, IntoElement, ParentElement, Render, SharedString, Styled,
    Window, div,
};

/// A hover tooltip: a line of text and an optional muted hint below it.
pub(crate) struct Tooltip {
    text: SharedString,
    hint: Option<SharedString>,
}

/// `element` with a hover tooltip of `text`.
pub(crate) fn tip<E: gpui::StatefulInteractiveElement>(element: E, text: &'static str) -> E {
    element.tooltip(Tooltip::build(text.into(), None))
}

impl Tooltip {
    /// A builder for `.tooltip(...)` on any element with an id.
    pub(crate) fn build(
        text: SharedString,
        hint: Option<SharedString>,
    ) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
        move |_, cx| {
            let (text, hint) = (text.clone(), hint.clone());
            cx.new(|_| Tooltip { text, hint }).into()
        }
    }
}

impl Render for Tooltip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(zpx(space::S10))
            .py(zpx(space::S6))
            .rounded(zpx(radius::MD))
            .bg(token::raised())
            .border(line())
            .border_color(token::border())
            .font_family(theme::MONO)
            .text_size(zpx(size::META))
            .line_height(zpx(size::META_LINE))
            .text_color(token::text())
            .child(self.text.clone())
            .children(
                self.hint
                    .clone()
                    .map(|hint| div().text_color(token::text_muted()).child(hint)),
            )
    }
}
