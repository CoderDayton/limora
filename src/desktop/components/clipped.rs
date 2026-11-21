use super::Tooltip;
use gpui::{
    AnyView, AppContext, Context, Div, ElementId, InteractiveElement, IntoElement, ParentElement,
    Pixels, Render, SharedString, Stateful, StatefulInteractiveElement, Styled, TextStyle, Window,
    canvas, div, px,
};
use std::{cell::RefCell, rc::Rc, time::Duration};

const DELAY: Duration = Duration::from_millis(700);

struct Nothing;

impl Render for Nothing {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

fn cut_off(text: &SharedString, room: Pixels, style: &TextStyle, window: &mut Window) -> bool {
    let size = style.font_size.to_pixels(window.rem_size());
    let run = style.to_run(text.len());
    let full = window
        .text_system()
        .shape_line(text.clone(), size, &[run], None);
    full.width > room + px(0.5)
}

pub(crate) fn clipped(
    id: impl Into<ElementId>,
    line: Div,
    text: impl Into<SharedString>,
) -> Stateful<Div> {
    let text: SharedString = text.into();
    let laid: Rc<RefCell<Option<(Pixels, TextStyle)>>> = Rc::default();
    let seen = laid.clone();
    let (tip, full) = (Tooltip::build(text.clone(), None), text.clone());
    line.id(id)
        .relative()
        .child(text)
        .child(
            canvas(
                move |area, window, _| {
                    *seen.borrow_mut() = Some((area.size.width, window.text_style()));
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        )
        .tooltip(move |window, cx| -> AnyView {
            let cut = laid
                .borrow()
                .as_ref()
                .is_some_and(|(room, style)| cut_off(&full, *room, style, window));
            if cut {
                tip(window, cx)
            } else {
                cx.new(|_| Nothing).into()
            }
        })
        .tooltip_show_delay(DELAY)
}
