//! The scrollbar beside the side panel's lists.

use crate::desktop::{shell::Shell, ui::theme::token};
use gpui::{
    AppContext, Context, Div, DragMoveEvent, InteractiveElement, IntoElement, MouseButton,
    MouseDownEvent, ParentElement, Pixels, Stateful, StatefulInteractiveElement, Styled, Window,
    div, point, px,
};

const SCROLLBAR: f32 = 10.;
const THUMB: f32 = 6.;
const THUMB_MIN: f32 = 24.;

/// The list a scrollbar moves.
#[derive(Clone, Copy)]
pub(crate) enum Scroller {
    History,
    Pulls,
    Files,
    /// Changes and file search results.
    List,
}

/// The scrollbar thumb being dragged, and where on it it was grabbed.
#[derive(Clone, Copy)]
pub(crate) struct DraggedThumb {
    grab: f32,
}

impl gpui::Render for DraggedThumb {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// How far a list is scrolled, how far it can scroll, and its viewport.
struct Extent {
    scroll: f32,
    max: f32,
    view: f32,
    top: Pixels,
}

/// The thumb's top and length on a track `view` tall; `None` when all fits.
fn thumb(scroll: f32, max: f32, view: f32) -> Option<(f32, f32)> {
    if max < 1. || view < 1. {
        return None;
    }
    let length = (view / (max + view) * view).clamp(THUMB_MIN.min(view), view);
    Some(((scroll / max).clamp(0., 1.) * (view - length), length))
}

/// The scroll that puts the thumb's top at `top`.
fn scroll_at(top: f32, length: f32, max: f32, view: f32) -> f32 {
    (top / (view - length).max(1.) * max).clamp(0., max)
}

impl Shell {
    fn extent(&self, of: Scroller) -> Extent {
        let handle = |handle: &gpui::ScrollHandle| {
            let bounds = handle.bounds();
            Extent {
                scroll: -f32::from(handle.offset().y),
                max: f32::from(handle.max_offset().y),
                view: f32::from(bounds.size.height),
                top: bounds.top(),
            }
        };
        match of {
            Scroller::History | Scroller::Pulls => {
                let list = match of {
                    Scroller::Pulls => self.pull_list(),
                    _ => &self.git_panel.history,
                };
                let bounds = list.viewport_bounds();
                Extent {
                    scroll: -f32::from(list.scroll_px_offset_for_scrollbar().y),
                    max: f32::from(list.max_offset_for_scrollbar().y),
                    view: f32::from(bounds.size.height),
                    top: bounds.top(),
                }
            }
            Scroller::Files => handle(&self.files_scroll.0.borrow().base_handle),
            Scroller::List => handle(&self.list_scroll),
        }
    }

    fn scroll_to(&mut self, of: Scroller, scroll: f32, cx: &mut Context<Self>) {
        let to = point(px(0.), px(-scroll));
        match of {
            Scroller::History => self.git_panel.history.set_offset_from_scrollbar(to),
            Scroller::Pulls => self.pull_list().set_offset_from_scrollbar(to),
            Scroller::Files => {
                self.files_scroll.0.borrow().base_handle.set_offset(to);
                self.persist_soon(cx);
            }
            Scroller::List => self.list_scroll.set_offset(to),
        }
        cx.notify();
    }

    /// Drag the thumb, or click the track to jump there. Placed over the
    /// list's viewport, in a parent of the same bounds.
    pub(crate) fn scrollbar(&self, of: Scroller, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let Extent {
            scroll, max, view, ..
        } = self.extent(of);
        let (top, length) = thumb(scroll, max, view)?;
        Some(
            div()
                .id("panel-scrollbar")
                .absolute()
                .top_0()
                .bottom_0()
                .right_0()
                .w(px(SCROLLBAR))
                .block_mouse_except_scroll()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        let y = f32::from(event.position.y - this.extent(of).top);
                        if !(top..=top + length).contains(&y) {
                            this.scroll_to(of, scroll_at(y - length / 2., length, max, view), cx);
                        }
                    }),
                )
                .on_drag_move(cx.listener(
                    move |this, event: &DragMoveEvent<DraggedThumb>, _, cx| {
                        let Extent {
                            scroll, max, view, ..
                        } = this.extent(of);
                        let Some((_, length)) = thumb(scroll, max, view) else {
                            return;
                        };
                        let y = f32::from(event.event.position.y - event.bounds.top());
                        let to = scroll_at(y - event.drag(cx).grab, length, max, view);
                        this.scroll_to(of, to, cx);
                    },
                ))
                .child(
                    div()
                        .id("panel-thumb")
                        .absolute()
                        .top(px(top))
                        .h(px(length))
                        .right(px(2.))
                        .w(px(THUMB))
                        .rounded_full()
                        .bg(token::thumb())
                        .hover(|thumb| thumb.bg(token::thumb_hover()))
                        .on_drag(DraggedThumb { grab: 0. }, |_, grab, _, cx| {
                            cx.new(|_| DraggedThumb {
                                grab: f32::from(grab.y),
                            })
                        }),
                ),
        )
    }
}
