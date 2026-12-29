//! A one-line text input, after GPUI Kit's Input and InputGroup: the text
//! box with an optional label above it, addons before and after the text, a
//! clear button, a right-click menu, and a hint or the caller's error below.
mod element;
mod menu;
mod search_box;
mod state;
mod toggle;

pub(crate) use search_box::SearchBox;
pub(crate) use state::{Changed, InputState};
pub(crate) use toggle::{input_toggle, search_option_key, search_toggles};

use super::{SNAPPY, glyph, icon_button, label, line, mix, zpx};
use crate::desktop::ui::theme::{self, icon, size, space};
use element::TextElement;
use gpui::{prelude::*, *};

/// How tall an input is in a dialog; elsewhere it is a row high.
const DIALOG_HEIGHT: f32 = 38.;
/// How much darker than a raised surface the fill is, in lightness.
const SHADE: f32 = 0.02;

fn shaded(mut fill: Hsla) -> Hsla {
    fill.l = (fill.l - SHADE).max(0.);
    fill
}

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

/// The frame around an [`InputState`]: a soft fill that lightens under the
/// pointer, and an accent border while it has focus. Styles set on it go to
/// the frame.
#[derive(IntoElement)]
pub(crate) struct Input {
    state: Entity<InputState>,
    prefix: Option<AnyElement>,
    suffix: Option<AnyElement>,
    cleanable: bool,
    invalid: bool,
    mono: bool,
    dialog: bool,
    bare: bool,
    label: Option<&'static str>,
    icon: Option<&'static str>,
    hint: Option<SharedString>,
    error: Option<SharedString>,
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
            dialog: false,
            bare: false,
            label: None,
            icon: None,
            hint: None,
            error: None,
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

    /// The taller size dialogs use.
    pub(crate) fn dialog(mut self) -> Self {
        self.dialog = true;
        self
    }

    /// No fill or border, for an input inside a frame of its own.
    pub(crate) fn bare(mut self) -> Self {
        self.bare = true;
        self
    }

    /// A heading above the input, in capitals.
    pub(crate) fn label(mut self, label: &'static str) -> Self {
        self.label = Some(label);
        self
    }

    /// What goes in, as an icon before the text.
    pub(crate) fn icon(mut self, icon: &'static str) -> Self {
        self.icon = Some(icon);
        self
    }

    /// A quiet line below; an error takes its place.
    pub(crate) fn hint(mut self, hint: Option<impl Into<SharedString>>) -> Self {
        self.hint = hint.map(Into::into);
        self
    }

    /// What is wrong with the text, in red below. It marks the input invalid.
    pub(crate) fn error(mut self, error: Option<impl Into<SharedString>>) -> Self {
        self.error = error.map(Into::into);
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
        let open = state.menu.is_some();
        let invalid = self.invalid || self.error.is_some();
        let bare = self.bare;
        let (height, radius, pad) = if self.dialog {
            (DIALOG_HEIGHT, theme::radius::LG, space::S12)
        } else {
            (size::ROW, size::CONTROL_RADIUS, space::S8)
        };
        let id = ElementId::from(("text-input", self.state.entity_id().as_u64() as usize));
        let icon = self.icon.map(|icon| {
            let tint = if invalid {
                theme::token::Tone::Danger.solid()
            } else if focused {
                theme::token::focus()
            } else {
                theme::token::text_muted()
            };
            glyph(icon, size::ICON_SMALL, tint)
        });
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
            .when(open, |frame| {
                frame.capture_key_down(window.listener_for(
                    &self.state,
                    |state, event: &KeyDownEvent, _, cx| {
                        state.close_menu(cx);
                        if event.keystroke.key == "escape" {
                            cx.stop_propagation();
                        }
                    },
                ))
            })
            .on_mouse_down(
                MouseButton::Right,
                window.listener_for(&self.state, InputState::open_menu),
            )
            .h(zpx(height))
            .min_w(zpx(80.))
            .pl(zpx(pad))
            .pr(zpx(space::S4))
            .flex()
            .items_center()
            .gap(zpx(if self.icon.is_some() {
                space::S8
            } else {
                space::S6
            }))
            .rounded(zpx(radius))
            .when(!bare, |frame| {
                frame.bg(shaded(theme::token::raised())).border(line())
            })
            .when(!bare && !focused && !invalid, |frame| {
                frame.hover(|frame| {
                    frame
                        .bg(shaded(theme::token::row_glow()))
                        .border_color(theme::token::border())
                })
            })
            .cursor_text()
            .text_size(zpx(size::SMALL))
            .text_color(theme::token::text())
            .when(self.mono, |frame| frame.font_family(theme::MONO))
            .children(icon)
            .children(self.prefix)
            .child(text_area(&self.state, window))
            .children(clear)
            .children(self.suffix)
            .children(menu::overlay(&self.state, window, cx));
        let mut frame = InputState::actions(&self.state, frame, window);
        frame.style().refine(&self.style);
        // The border eases to the accent as the input takes focus; a failed
        // validation keeps it red either way.
        let frame = frame.with_spring(
            (id, "ring"),
            SpringAnimation::new(SNAPPY).to(focused),
            move |frame, phase| {
                if bare {
                    return frame;
                }
                let (rest, ring) = if invalid {
                    let danger = theme::token::Tone::Danger.solid();
                    (danger, danger)
                } else {
                    (theme::token::border_faint(), theme::token::focus())
                };
                frame.border_color(mix(rest, ring, phase.0))
            },
        );
        let note = match (self.error, self.hint) {
            (Some(error), _) => Some((error, theme::token::Tone::Danger.solid())),
            (None, hint) => hint.map(|hint| (hint, theme::token::text_muted())),
        };
        if self.label.is_none() && note.is_none() {
            return frame.into_any_element();
        }
        div()
            .flex()
            .flex_col()
            .gap(zpx(space::S8))
            .children(self.label.map(label))
            .child(frame)
            .children(note.map(|(text, tint)| {
                div()
                    .text_size(zpx(size::META))
                    .line_height(zpx(size::META_LINE))
                    .text_color(tint)
                    .child(text)
            }))
            .into_any_element()
    }
}
