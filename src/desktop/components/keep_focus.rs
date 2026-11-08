use gpui::{InteractiveElement, MouseButton};

/// Clicks inside `element` leave keyboard focus where it is. GPUI otherwise
/// hands focus to the nearest focusable ancestor on mouse down, which blurs the
/// terminal (and drops its focus border) for the length of the click.
pub(crate) fn keep_focus<E: InteractiveElement>(element: E) -> E {
    element.on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
}
