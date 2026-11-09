use super::{
    motion::{SNAPPY, SWING, lit, mix},
    tip, zpx,
};
use crate::desktop::theme::{self, color, icon, size};
use gpui::{
    AnimationExt, App, ClickEvent, Div, ElementId, InteractiveElement, IntoElement, MouseButton,
    ParentElement, RenderOnce, SpringAnimation, Stateful, StatefulInteractiveElement, Styled,
    Transformation, Window, div, radians, svg,
};
use std::f32::consts::{FRAC_PI_2, TAU};

/// How an icon moves in response to the pointer.
#[derive(Clone, Copy)]
enum Motion {
    /// Grows a little when hovered and sinks when pressed.
    Pop,
    /// Makes a full turn, with a little swing, for each click.
    Spin,
    /// Turns a quarter while hovered.
    Turn,
}

#[derive(Clone, Copy, Default)]
struct Pointer {
    hover: bool,
    pressed: bool,
    clicks: u32,
}

type Handler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// A square icon button that answers the pointer with colour and motion;
/// callers attach `on_click`.
#[derive(IntoElement)]
pub(crate) struct IconButton {
    id: ElementId,
    icon: &'static str,
    tooltip: Option<&'static str>,
    motion: Motion,
    danger: bool,
    toggled: bool,
    compact: bool,
    on_click: Option<Handler>,
}

pub(crate) fn icon_button(id: impl Into<ElementId>, glyph: &'static str) -> IconButton {
    IconButton {
        id: id.into(),
        icon: glyph,
        tooltip: None,
        motion: match glyph {
            icon::REFRESH => Motion::Spin,
            icon::PLUS | icon::CLOSE => Motion::Turn,
            _ => Motion::Pop,
        },
        danger: false,
        toggled: false,
        compact: false,
        on_click: None,
    }
}

impl IconButton {
    pub(crate) fn tooltip(mut self, text: &'static str) -> Self {
        self.tooltip = Some(text);
        self
    }

    /// Lights red instead of neutral, for buttons that close things.
    pub(crate) fn danger(mut self) -> Self {
        self.danger = true;
        self
    }

    /// Stays lit while something it controls is on.
    pub(crate) fn toggled(mut self, on: bool) -> Self {
        self.toggled = on;
        self
    }

    /// A smaller button, for inside a text box.
    pub(crate) fn compact(mut self) -> Self {
        self.compact = true;
        self
    }

    pub(crate) fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Box::new(handler));
        self
    }
}

impl RenderOnce for IconButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let id = self.id;
        let pointer =
            window.use_keyed_state(ElementId::from((id.clone(), "pointer")), cx, |_, _| {
                Pointer::default()
            });
        let now = *pointer.read(cx);
        let (rest, lit_tint) = (
            color(theme::MUTED),
            color(if self.danger {
                theme::DANGER
            } else {
                theme::TEXT
            }),
        );
        let glow = if self.danger {
            color(theme::DANGER).opacity(0.2)
        } else {
            lit()
        };
        let (side, glyph_size) = if self.compact {
            (size::ROW - 8., size::ICON_SMALL)
        } else {
            (size::ROW, size::ICON)
        };
        // Pressed sinks below rest, hovered rises above it.
        let pose = match (now.pressed, now.hover) {
            (true, _) => -1.0,
            (_, true) => 1.0,
            _ => 0.0,
        };
        let (motion, clicks) = (self.motion, now.clicks);
        // An svg only takes its own colour, not its parent's.
        let tint = if now.hover || self.toggled {
            lit_tint
        } else {
            rest
        };
        let icon = svg()
            .path(self.icon)
            .size(zpx(glyph_size))
            .text_color(tint)
            .with_spring(
                ElementId::from((id.clone(), "icon")),
                SpringAnimation::new(match motion {
                    Motion::Pop => SNAPPY,
                    _ => SWING,
                })
                .to(match motion {
                    Motion::Pop => pose,
                    Motion::Spin => clicks as f32,
                    Motion::Turn => f32::from(now.hover),
                }),
                move |icon, value| {
                    icon.with_transformation(match motion {
                        Motion::Pop => {
                            let scale = if value >= 0. {
                                1. + 0.14 * value
                            } else {
                                1. + 0.18 * value
                            };
                            Transformation::scale(gpui::size(scale, scale))
                        }
                        Motion::Spin => Transformation::rotate(radians(value * TAU)),
                        Motion::Turn => Transformation::rotate(radians(value * FRAC_PI_2)),
                    })
                },
            );
        let (down, up, hover) = (pointer.clone(), pointer.clone(), pointer.clone());
        let handler = self.on_click;
        let button: Stateful<Div> = div()
            .id(id.clone())
            .size(zpx(side))
            .flex_none()
            .rounded(zpx(size::CONTROL_RADIUS))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .on_hover(move |over, _, cx| {
                hover.update(cx, |pointer, cx| {
                    pointer.hover = *over;
                    pointer.pressed &= *over;
                    cx.notify();
                })
            })
            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                down.update(cx, |pointer, cx| {
                    pointer.pressed = true;
                    cx.notify();
                })
            })
            .on_mouse_up(MouseButton::Left, move |_, _, cx| {
                up.update(cx, |pointer, cx| {
                    pointer.pressed = false;
                    cx.notify();
                })
            })
            .on_click(move |event, window, cx| {
                pointer.update(cx, |pointer, cx| {
                    pointer.clicks += 1;
                    cx.notify();
                });
                if let Some(handler) = &handler {
                    handler(event, window, cx);
                }
            })
            .child(icon);
        let button = match self.tooltip {
            Some(text) => tip(button, text),
            None => button,
        };
        // The fill and the icon's colour follow the pointer smoothly.
        let on = now.hover || self.toggled;
        button.with_spring(
            ElementId::from((id, "glow")),
            SpringAnimation::new(SNAPPY).to(on),
            move |button, phase| {
                button
                    .bg(glow.opacity(glow.a * phase.0.clamp(0., 1.)))
                    .text_color(mix(rest, lit_tint, phase.0))
            },
        )
    }
}
