use super::{InputState, KeyHandler, state, text_area};
use crate::desktop::ui::{
    components::{SNAPPY, glyph, icon_button, line, mix, zpx},
    theme::{self, icon, size, space},
};
use gpui::{prelude::*, *};

/// A search field: a soft filled bar that gets an accent outline when it
/// takes focus, with a clear button while it has text.
#[derive(IntoElement)]
pub(crate) struct SearchBox {
    state: Entity<InputState>,
    invalid: bool,
    on_key: Option<KeyHandler>,
}

impl SearchBox {
    pub(crate) fn new(state: &Entity<InputState>) -> Self {
        Self {
            state: state.clone(),
            invalid: false,
            on_key: None,
        }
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
}

impl RenderOnce for SearchBox {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = self.state.read(cx);
        let typed = !state.is_empty();
        let focused = state.focused(window);
        let focus = state.focus.clone();
        let id = ElementId::from(("search-box", self.state.entity_id().as_u64() as usize));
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
            .h(zpx(34.))
            .pl(zpx(space::S10))
            .pr(zpx(space::S4))
            .flex()
            .items_center()
            .gap(zpx(space::S8))
            .rounded(zpx(theme::radius::LG))
            .border(line())
            .cursor_text()
            .text_size(zpx(size::SMALL - 1.5))
            .text_color(theme::token::text())
            .child(glyph(
                icon::SEARCH,
                size::ICON_SMALL,
                theme::token::text_muted(),
            ))
            .child(text_area(&self.state, window))
            .children(clear);
        let invalid = self.invalid;
        InputState::actions(&self.state, field, window).with_spring(
            (id, "ring"),
            SpringAnimation::new(SNAPPY).to(focused),
            move |field, phase| {
                let (raised, chrome) = (theme::token::raised(), theme::token::chrome());
                field
                    .bg(mix(raised, chrome, phase.0))
                    .border_color(if invalid {
                        theme::token::Tone::Danger.solid()
                    } else {
                        mix(raised, theme::token::focus_ring(), phase.0)
                    })
            },
        )
    }
}
