use super::{
    Tip, Tooltip,
    motion::{SNAPPY, SWING, lit, mix},
    zpx,
};
use crate::desktop::ui::theme::{self, icon, size};
use gpui::{
    AnimationExt, App, AppContext, ClickEvent, Context, Div, ElementId, Entity, InteractiveElement,
    IntoElement, MouseButton, ParentElement, Render, RenderOnce, SpringAnimation, Stateful,
    StatefulInteractiveElement, Styled, Transformation, Window, div, radians, svg,
};
use std::f32::consts::{FRAC_PI_2, TAU};

/// How an icon moves in response to the pointer.
#[derive(Clone, Copy, PartialEq)]
enum Motion {
    /// Grows a little when hovered and sinks when pressed.
    Pop,
    /// Makes a full turn, with a little swing, for each click.
    Spin,
    /// Turns a quarter while hovered.
    Turn,
    Fold(bool),
}

#[derive(Clone, Copy, Default, PartialEq)]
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
    tooltip: Option<Tooltip>,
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
            icon::CLOSE => Motion::Turn,
            _ => Motion::Pop,
        },
        danger: false,
        toggled: false,
        compact: false,
        on_click: None,
    }
}

impl IconButton {
    pub(crate) fn tooltip(mut self, tooltip: impl Into<Tooltip>) -> Self {
        self.tooltip = Some(tooltip.into());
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

    pub(crate) fn folds(mut self, open: bool) -> Self {
        self.motion = Motion::Fold(open);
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

#[derive(Clone, Copy, PartialEq)]
struct Look {
    icon: &'static str,
    motion: Motion,
    danger: bool,
    toggled: bool,
    compact: bool,
}

struct Face {
    look: Look,
    pointer: Pointer,
}

impl Face {
    fn pointer<C: Fn(&mut Pointer) + 'static>(
        face: &Entity<Face>,
        change: C,
    ) -> impl Fn(&mut App) + use<C> {
        let face = face.downgrade();
        move |cx| {
            let _ = face.update(cx, |face, cx| {
                let was = face.pointer;
                change(&mut face.pointer);
                if face.pointer != was {
                    cx.notify();
                }
            });
        }
    }
}

impl RenderOnce for IconButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let id = self.id;
        let look = Look {
            icon: self.icon,
            motion: self.motion,
            danger: self.danger,
            toggled: self.toggled,
            compact: self.compact,
        };
        let face =
            window.with_global_id(ElementId::from((id.clone(), "face")), |global, window| {
                window.with_element_state(global, |kept: Option<(Entity<Face>, Look)>, _| {
                    let face = match kept {
                        Some((face, was)) => {
                            if was != look {
                                face.update(cx, |face, cx| {
                                    face.look = look;
                                    cx.notify();
                                });
                            }
                            face
                        }
                        None => cx.new(|_| Face {
                            look,
                            pointer: Pointer::default(),
                        }),
                    };
                    (face.clone(), (face, look))
                })
            });
        let side = if self.compact {
            size::ROW - 8.
        } else {
            size::ROW
        };
        let (down, up, click) = (
            Face::pointer(&face, |pointer| pointer.pressed = true),
            Face::pointer(&face, |pointer| pointer.pressed = false),
            Face::pointer(&face, |pointer| pointer.clicks += 1),
        );
        let weak = face.downgrade();
        let handler = self.on_click;
        let button: Stateful<Div> = div()
            .id(id)
            .size(zpx(side))
            .flex_none()
            .cursor_pointer()
            .on_hover(move |over, _, cx| {
                let over = *over;
                let _ = weak.update(cx, |face, cx| {
                    let was = face.pointer;
                    face.pointer.hover = over;
                    face.pointer.pressed &= over;
                    if face.pointer != was {
                        cx.notify();
                    }
                });
            })
            .on_mouse_down(MouseButton::Left, move |_, _, cx| down(cx))
            .on_mouse_up(MouseButton::Left, move |_, _, cx| up(cx))
            .on_click(move |event, window, cx| {
                click(cx);
                if let Some(handler) = &handler {
                    handler(event, window, cx);
                }
            })
            .child(face);
        match self.tooltip {
            Some(tooltip) => button.tip(tooltip),
            None => button,
        }
    }
}

fn pose_of(motion: Motion, value: f32) -> Transformation {
    match motion {
        Motion::Pop => {
            let scale = if value >= 0. {
                1. + 0.14 * value
            } else {
                1. + 0.18 * value
            };
            Transformation::scale(gpui::size(scale, scale))
        }
        Motion::Spin => Transformation::rotate(radians(value * TAU)),
        Motion::Turn | Motion::Fold(_) => Transformation::rotate(radians(value * FRAC_PI_2)),
    }
}

impl Render for Face {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let (look, now) = (self.look, self.pointer);
        let (rest, lit_tint) = (
            theme::token::text_muted(),
            if look.danger {
                theme::token::Tone::Danger.solid()
            } else {
                theme::token::text()
            },
        );
        let glow = if look.danger {
            theme::token::Tone::Danger.tint_strong()
        } else {
            lit()
        };
        let glyph_size = if look.compact {
            size::ICON_SMALL
        } else {
            size::ICON
        };
        // Pressed sinks below rest, hovered rises above it.
        let pose = match (now.pressed, now.hover) {
            (true, _) => -1.0,
            (_, true) => 1.0,
            _ => 0.0,
        };
        let (motion, clicks) = (look.motion, now.clicks);
        // An svg only takes its own colour, not its parent's.
        let tint = if now.hover || look.toggled {
            lit_tint
        } else {
            rest
        };
        let icon = svg()
            .path(look.icon)
            .size(zpx(glyph_size))
            .text_color(tint)
            .with_spring(
                "icon",
                SpringAnimation::new(match motion {
                    Motion::Pop | Motion::Fold(_) => SNAPPY,
                    _ => SWING,
                })
                .to(match motion {
                    Motion::Pop => pose,
                    Motion::Spin => clicks as f32,
                    Motion::Turn => f32::from(now.hover),
                    Motion::Fold(open) => f32::from(open),
                }),
                move |icon, value| icon.with_transformation(pose_of(motion, value)),
            );
        // The fill and the icon's colour follow the pointer smoothly.
        let on = now.hover || look.toggled;
        div()
            .size_full()
            .rounded(zpx(size::CONTROL_RADIUS))
            .flex()
            .items_center()
            .justify_center()
            .child(icon)
            .with_spring(
                "glow",
                SpringAnimation::new(SNAPPY).to(on),
                move |button, phase| {
                    button
                        .bg(glow.opacity(phase.0.clamp(0., 1.)))
                        .text_color(mix(rest, lit_tint, phase.0))
                },
            )
    }
}
