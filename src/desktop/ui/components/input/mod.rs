//! A one-line text input, after GPUI Kit's Input and InputGroup: the text
//! box with optional addons before and after it, a clear button, and an
//! invalid state that shows the caller's validation.
mod element;
mod search_box;
mod state;
mod toggle;

pub(crate) use search_box::SearchBox;
pub(crate) use state::{Changed, InputState};
pub(crate) use toggle::{input_toggle, search_option_key, search_toggles};

use super::{SNAPPY, icon_button, line, mix, zpx};
use crate::desktop::ui::theme::{self, icon, size, space};
use element::TextElement;
use gpui::{prelude::*, *};

type KeyHandler = Box<dyn Fn(&KeyDownEvent, &mut Window, &mut App)>;

/// The text and its pointer handling, as tall as the frame so a click
/// above or below the text still places the caret.
fn text_area(state: &Entity<InputState>, window: &Window) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .h_full()
        .flex()
        .items_center()
        .overflow_hidden()
        .on_mouse_down(
            MouseButton::Left,
            window.listener_for(state, InputState::press),
        )
        .on_mouse_down(
            MouseButton::Middle,
            window.listener_for(state, InputState::middle_press),
        )
        .child(TextElement(state.clone()))
}

/// The frame around an [`InputState`]: border, focus ring, addons.
#[derive(IntoElement)]
pub(crate) struct Input {
    state: Entity<InputState>,
    prefix: Option<AnyElement>,
    suffix: Option<AnyElement>,
    cleanable: bool,
    invalid: bool,
    mono: bool,
    on_key: Option<KeyHandler>,
    style: StyleRefinement,
}

impl Input {
    pub(crate) fn new(state: &Entity<InputState>) -> Self {
        Self {
            state: state.clone(),
            prefix: None,
            suffix: None,
            cleanable: false,
            invalid: false,
            mono: false,
            on_key: None,
            style: StyleRefinement::default(),
        }
    }

    /// Before the text, like a search glyph.
    pub(crate) fn prefix(mut self, prefix: impl IntoElement) -> Self {
        self.prefix = Some(prefix.into_any_element());
        self
    }

    /// After the text and the clear button, like option toggles.
    pub(crate) fn suffix(mut self, suffix: impl IntoElement) -> Self {
        self.suffix = Some(suffix.into_any_element());
        self
    }

    /// A cross that empties the input, shown while it has text.
    pub(crate) fn cleanable(mut self) -> Self {
        self.cleanable = true;
        self
    }

    /// Shows the caller's validation result; it never rejects typing.
    pub(crate) fn invalid(mut self, invalid: bool) -> Self {
        self.invalid = invalid;
        self
    }

    pub(crate) fn mono(mut self) -> Self {
        self.mono = true;
        self
    }

    /// Keys the input does not edit with (Enter, Escape, Tab), first.
    pub(crate) fn on_key_down(
        mut self,
        handler: impl Fn(&KeyDownEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_key = Some(Box::new(handler));
        self
    }
}

impl Styled for Input {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl RenderOnce for Input {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = self.state.read(cx);
        let focused = state.focused(window);
        let empty = state.is_empty();
        let focus = state.focus.clone();
        let id = ElementId::from(("text-input", self.state.entity_id().as_u64() as usize));
        let clear = (self.cleanable && !empty).then(|| {
            let state = self.state.clone();
            icon_button((id.clone(), "clear"), icon::CLOSE)
                .compact()
                .tooltip("Clear")
                .on_click(move |_, _, cx| state.update(cx, |state, cx| state.clear(cx)))
        });
        let frame = div()
            .id(id.clone())
            .key_context(state::CONTEXT)
            .track_focus(&focus)
            .when_some(self.on_key, |frame, on_key| {
                frame.on_key_down(move |event, window, cx| on_key(event, window, cx))
            })
            .h(zpx(size::ROW))
            .min_w(zpx(80.))
            .pl(zpx(space::S8))
            .pr(zpx(space::S4))
            .flex()
            .items_center()
            .gap(zpx(space::S6))
            .rounded(zpx(size::CONTROL_RADIUS))
            .bg(theme::token::app())
            .border(line())
            .cursor_text()
            .text_size(zpx(size::SMALL))
            .text_color(theme::token::text())
            .when(self.mono, |frame| frame.font_family(theme::MONO))
            .children(self.prefix)
            .child(text_area(&self.state, window))
            .children(clear)
            .children(self.suffix);
        let mut frame = InputState::actions(&self.state, frame, window);
        frame.style().refine(&self.style);
        let invalid = self.invalid;
        // The ring eases to the accent as the input takes focus; a failed
        // validation keeps it red either way.
        frame.with_spring(
            (id, "ring"),
            SpringAnimation::new(SNAPPY).to(focused),
            move |frame, phase| {
                frame.border_color(if invalid {
                    theme::token::Tone::Danger.solid()
                } else {
                    mix(theme::token::border(), theme::token::focus(), phase.0)
                })
            },
        )
    }
}
