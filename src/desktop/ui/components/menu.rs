use super::{glyph, icon_button, line, zpx};
use crate::desktop::ui::theme::{
    icon, radius, size, space,
    token::{self, Tone},
};
use gpui::{
    Anchor, Anchored, AnimationExt, AnyElement, App, Bounds, ClickEvent, Div, ElementId, Empty,
    InteractiveElement, Interactivity, IntoElement, MouseButton, ParentElement, SharedString,
    SpringAnimation, SpringAnimationElement, SpringConfig, Stateful, StatefulInteractiveElement,
    StyleRefinement, Styled, Window, anchored, deferred, div, prelude::FluentBuilder as _, px,
    size as extent,
};
use std::rc::Rc;

const POP: SpringConfig = SpringConfig::new(620., 50., 1.);
const POP_RISE: f32 = 6.;

pub(crate) struct Menu {
    id: ElementId,
    panel: Stateful<Div>,
    parts: Vec<AnyElement>,
    open: Vec<AnyElement>,
}

pub(crate) fn menu(id: impl Into<ElementId>, width: f32) -> Menu {
    let id = id.into();
    let panel = div()
        .id(id.clone())
        .occlude()
        .w(zpx(width))
        .p(zpx(space::S6))
        .flex()
        .flex_col()
        .gap(zpx(space::S6))
        .rounded(zpx(radius::XL))
        .bg(token::menu_ground())
        .border(line())
        .border_color(token::border())
        .shadow_lg();
    Menu {
        id,
        panel,
        parts: Vec::new(),
        open: Vec::new(),
    }
}

impl Menu {
    pub(crate) fn label(mut self, label: impl IntoElement) -> Self {
        self.close_card();
        self.parts.push(label.into_any_element());
        self
    }

    fn close_card(&mut self) {
        if !self.open.is_empty() {
            let items = std::mem::take(&mut self.open);
            self.parts.push(card(items).into_any_element());
        }
    }
}

fn card(items: Vec<AnyElement>) -> Div {
    div()
        .p(zpx(space::S4))
        .flex()
        .flex_col()
        .gap(zpx(space::S2))
        .rounded(zpx(radius::LG))
        .bg(token::menu_card())
        .children(items)
}

impl Styled for Menu {
    fn style(&mut self) -> &mut StyleRefinement {
        self.panel.style()
    }
}

impl InteractiveElement for Menu {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.panel.interactivity()
    }
}

impl StatefulInteractiveElement for Menu {}

impl ParentElement for Menu {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        for mut element in elements {
            if element.downcast_mut::<Empty>().is_some() {
                self.close_card();
            } else {
                self.open.push(element);
            }
        }
    }
}

impl IntoElement for Menu {
    type Element = SpringAnimationElement<Stateful<Div>>;

    fn into_element(mut self) -> Self::Element {
        let pop = ElementId::Name(format!("{}-pop", self.id).into());
        self.close_card();
        self.panel.children(self.parts).with_spring(
            pop,
            SpringAnimation::new(POP).to(true).from(false),
            |panel, phase| {
                panel
                    .opacity(phase.0.clamp(0., 1.))
                    .mt(zpx(-POP_RISE * (1. - phase.0)))
            },
        )
    }
}

pub(crate) fn more_menu(
    id: impl Into<ElementId>,
    open: bool,
    toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    popup: impl IntoElement,
) -> Div {
    div()
        .relative()
        .child(
            icon_button(id, icon::MORE)
                .when(!open, |button| button.tooltip("More"))
                .toggled(open)
                .on_click(toggle),
        )
        .when(open, |more| {
            more.child(
                deferred(div().absolute().top(zpx(34.)).right_0().child(popup)).with_priority(2),
            )
        })
}

pub(crate) fn menu_at(at: gpui::Point<gpui::Pixels>) -> Anchored {
    anchored()
        .attach(Bounds::new(at, extent(px(0.), px(0.))), Anchor::BottomRight)
        .snap_to_window_with_margin(px(8.))
}

/// A transparent layer under an open menu that closes it on a press outside.
/// A left press is swallowed, so it only closes, which also lets a button that
/// opened the menu close it again. A right press passes through, so
/// right-clicking another target opens its own menu there.
pub(crate) fn dismiss_layer(
    id: impl Into<ElementId>,
    close: impl Fn(&mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let close = Rc::new(close);
    let on_left = close.clone();
    div()
        .id(id)
        .absolute()
        .inset_0()
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            cx.stop_propagation();
            on_left(window, cx);
        })
        .on_mouse_down(MouseButton::Right, move |_, window, cx| {
            let close = close.clone();
            window.defer(cx, move |window, cx| close(window, cx));
        })
}

/// One action in a [`menu`]: an icon and a label, tinted for a destructive
/// action. Callers attach `on_click`.
pub(crate) fn menu_item(
    id: impl Into<ElementId>,
    icon: &'static str,
    text: impl Into<SharedString>,
    danger: bool,
) -> Stateful<Div> {
    let (tint, mark) = if danger {
        (Tone::Danger.solid(), Tone::Danger.solid())
    } else {
        (token::text_secondary(), token::text_muted())
    };
    div()
        .id(id)
        .h(zpx(size::ROW))
        .px(zpx(space::S10))
        .flex()
        .items_center()
        .gap(zpx(space::S10))
        .rounded(zpx(radius::SM))
        .cursor_pointer()
        .text_size(zpx(size::SMALL))
        .text_color(tint)
        .hover(move |item| {
            if danger {
                item.bg(Tone::Danger.tint())
            } else {
                item.bg(token::menu_hover()).text_color(token::text())
            }
        })
        .active(move |item| {
            item.bg(if danger {
                Tone::Danger.tint_strong()
            } else {
                token::menu_press()
            })
        })
        .child(glyph(icon, size::ICON_SMALL, mark))
        .child(text.into())
}

pub(crate) fn menu_option(
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
    chosen: bool,
) -> Stateful<Div> {
    div()
        .id(id)
        .h(zpx(size::ROW))
        .px(zpx(space::S10))
        .flex()
        .flex_none()
        .items_center()
        .rounded(zpx(radius::SM))
        .cursor_pointer()
        .text_size(zpx(size::SMALL))
        .text_color(token::text())
        .when(chosen, |option| option.bg(token::selected()))
        .hover(|option| option.bg(token::menu_hover()))
        .active(|option| option.bg(token::menu_press()))
        .child(text.into())
}

pub(crate) fn menu_separator() -> Empty {
    Empty
}
