use super::{InputState, KeyHandler, element::TextElement, state};
use crate::desktop::ui::{
    components::{glyph, icon_button, line, zpx},
    theme::{self, icon, size, space},
};
use gpui::{prelude::*, *};

type SelectHandler = std::rc::Rc<dyn Fn(usize, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub(crate) struct SearchBox {
    state: Entity<InputState>,
    modes: Vec<&'static str>,
    selected: usize,
    on_select: Option<SelectHandler>,
    trailing: Option<AnyElement>,
    invalid: bool,
    on_key: Option<KeyHandler>,
}

impl SearchBox {
    pub(crate) fn new(state: &Entity<InputState>) -> Self {
        Self {
            state: state.clone(),
            modes: Vec::new(),
            selected: 0,
            on_select: None,
            trailing: None,
            invalid: false,
            on_key: None,
        }
    }

    pub(crate) fn modes(
        mut self,
        modes: Vec<&'static str>,
        selected: usize,
        on_select: impl Fn(usize, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.modes = modes;
        self.selected = selected;
        self.on_select = Some(std::rc::Rc::new(on_select));
        self
    }

    pub(crate) fn trailing(mut self, trailing: impl IntoElement) -> Self {
        self.trailing = Some(trailing.into_any_element());
        self
    }

    pub(crate) fn invalid(mut self, invalid: bool) -> Self {
        self.invalid = invalid;
        self
    }

    pub(crate) fn on_key_down(
        mut self,
        handler: impl Fn(&KeyDownEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_key = Some(Box::new(handler));
        self
    }

    fn lid(&self, id: &ElementId) -> Option<Div> {
        if self.modes.is_empty() {
            return None;
        }
        let tabs = self.modes.iter().enumerate().map(|(index, label)| {
            let on = index == self.selected;
            let (fill, ink) = if on {
                (theme::token::raised(), theme::token::text())
            } else {
                (transparent_black(), theme::token::text_muted())
            };
            let select = self.on_select.clone();
            div()
                .id(ElementId::NamedInteger(
                    format!("{id}-mode").into(),
                    index as u64,
                ))
                .flex_1()
                .h(zpx(32.))
                .flex()
                .items_center()
                .justify_center()
                .bg(fill)
                .text_size(zpx(size::META - 0.5))
                .text_color(ink)
                .cursor_pointer()
                .when(!on, |tab| {
                    tab.hover(|tab| {
                        tab.text_color(theme::token::text())
                            .bg(theme::token::hover())
                    })
                })
                .child(*label)
                .on_click(move |_, window, cx| {
                    if let Some(select) = &select {
                        select(index, window, cx);
                    }
                })
        });
        Some(
            div()
                .flex()
                .border_b(line())
                .border_color(theme::token::border_faint())
                .children(tabs),
        )
    }
}

impl RenderOnce for SearchBox {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = self.state.read(cx);
        let typed = !state.is_empty();
        let focus = state.focus.clone();
        let id = ElementId::from(("search-box", self.state.entity_id().as_u64() as usize));
        let lid = self.lid(&id);
        let clear = typed.then(|| {
            let state = self.state.clone();
            icon_button((id.clone(), "clear"), icon::CLOSE)
                .compact()
                .tooltip("Clear")
                .on_click(move |_, _, cx| state.update(cx, |state, cx| state.clear(cx)))
        });
        let field = div()
            .id((id.clone(), "field"))
            .key_context(state::CONTEXT)
            .track_focus(&focus)
            .when_some(self.on_key, |field, on_key| {
                field.on_key_down(move |event, window, cx| on_key(event, window, cx))
            })
            .h(zpx(36.))
            .pl(zpx(space::S10))
            .pr(zpx(space::S6))
            .flex()
            .items_center()
            .gap(zpx(space::S8))
            .cursor_text()
            .text_size(zpx(size::SMALL - 1.5))
            .text_color(theme::token::text())
            .child(glyph(
                icon::SEARCH,
                size::ICON_SMALL - 1.,
                if typed {
                    theme::token::text_muted()
                } else {
                    theme::token::text_faint()
                },
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .child(TextElement(self.state.clone())),
            )
            .children(clear)
            .children(self.trailing);
        let field = InputState::actions(&self.state, field, window);
        let invalid = self.invalid;
        div()
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded(zpx(theme::radius::LG))
            .bg(theme::token::chrome())
            .border(line())
            .border_color(if invalid {
                theme::token::Tone::Danger.solid()
            } else {
                theme::token::border()
            })
            .children(lid)
            .child(field)
    }
}
