//! The floating window's bar: a pill of tabs and buttons that drops over the
//! terminal while the pointer is at the window's top edge, or for a moment
//! after the tab changes.
use super::{Grip, View};
use crate::desktop::{
    shell::{
        Rename, Shell,
        format::{front_program, program_badge},
    },
    terminal::card::{lit_button, tab_label},
    ui::{
        components::{SNAPPY, glyph, hover_button, icon_button, keep_focus, line, zpx},
        theme::{icon, size, space, token, zoom},
    },
};
use gpui::{
    AnimationExt, AnyElement, AppContext, Bounds, ClickEvent, Context, DispatchPhase, Div,
    InteractiveElement, IntoElement, MouseButton, MouseMoveEvent, ParentElement, Pixels, Point,
    SharedString, SpringAnimation, StatefulInteractiveElement, Styled, Window, canvas, div,
    prelude::FluentBuilder,
};
use std::time::Duration;

const BAR: f32 = 36.;
const TAB: f32 = 26.;
const TAB_ICON: f32 = 14.;
/// A crowded tab stays wide enough for a short name; the strip scrolls.
const TAB_LEAST: f32 = 86.;
/// The least room left in the bar to drag the window by.
const HANDLE: f32 = 40.;
/// Between the bar and the window's edges, and room under it for its shadow.
const INSET: f32 = space::S6;
const SHADOW: f32 = 24.;
/// How near the top edge the pointer brings the bar out, above the text; and
/// how far it reaches past the edge, over the resize strip.
const REACH: f32 = 10.;
const PAST: f32 = 4.;
/// How long the bar stays after the pointer leaves, and after a tab change.
const LINGER: Duration = Duration::from_millis(350);
const PEEK: Duration = Duration::from_millis(1500);

/// Whether the pointer keeps the bar out, in design pixels from the window's
/// corner. It reaches further down once the bar is there.
fn near(at: (f32, f32), width: f32, shown: bool) -> bool {
    let depth = if shown { BAR + 2. * INSET } else { REACH };
    (-PAST..=width + PAST).contains(&at.0) && (-PAST..=depth).contains(&at.1)
}

impl Shell {
    fn bar_shown(&self) -> bool {
        self.float_near
            || self.float_peek.is_some()
            || matches!(&self.renaming, Some((Rename::Tab(tab), _)) if self.floats(tab))
    }

    /// Show the bar for a moment.
    pub(super) fn peek_bar(&mut self, cx: &mut Context<Self>) {
        self.hold_bar(PEEK, cx);
    }

    pub(super) fn hide_bar(&mut self) {
        self.float_near = false;
        self.float_peek = None;
    }

    fn hold_bar(&mut self, time: Duration, cx: &mut Context<Self>) {
        self.float_peek = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(time).await;
            let _ = this.update(cx, |this, cx| {
                this.float_peek = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn point_at_bar(
        &mut self,
        event: &MouseMoveEvent,
        bounds: Bounds<Pixels>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let scale = f32::from(window.rem_size()) / zoom::BASE;
        let design = |at: Point<Pixels>| (f32::from(at.x) / scale, f32::from(at.y) / scale);
        let at = design(event.position - bounds.origin);
        let shown = self.bar_shown();
        let near = near(at, f32::from(bounds.size.width) / scale, shown);
        // A selection dragged up to the edge is not a reach for the bar.
        if near == self.float_near || (near && !shown && event.pressed_button.is_some()) {
            return;
        }
        self.float_near = near;
        if near {
            self.float_peek = None;
            cx.notify();
        } else {
            self.hold_bar(LINGER, cx);
        }
    }

    /// Follows the pointer over the whole window, whatever is under it.
    pub(super) fn bar_sensor(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let shell = cx.entity().downgrade();
        canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture {
                        let _ = shell.update(cx, |this, cx| {
                            this.point_at_bar(event, bounds, window, cx);
                        });
                    }
                });
            },
        )
        .absolute()
        .inset_0()
    }

    /// Tabs, room to drag the window by, and its buttons. Hidden, it waits
    /// above its frame, which clips it and lets the pointer through.
    pub(super) fn float_bar(&self, maximized: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let handle = div()
            .id("float-handle")
            .flex_1()
            .min_w(zpx(HANDLE))
            .h_full()
            .on_mouse_down(MouseButton::Left, cx.listener(Self::grab_float))
            .on_click(cx.listener(|this, event: &ClickEvent, _, cx| {
                if event.click_count() == 2 {
                    this.maximize_float(cx);
                }
            }))
            .when(!maximized, |handle| {
                handle.on_drag(Grip(0, 0), |grip, _, _, cx| cx.new(|_| *grip))
            });
        let bar = keep_focus(div())
            .absolute()
            .left(zpx(INSET))
            .right(zpx(INSET))
            .h(zpx(BAR))
            .occlude()
            .px(zpx(space::S4))
            .flex()
            .items_center()
            .gap(zpx(space::S4))
            .rounded(zpx(BAR / 2.))
            .border(line())
            .border_color(token::border())
            .bg(token::chrome())
            .shadow_lg()
            .child(
                div()
                    .id("float-tabs")
                    .min_w_0()
                    .flex_shrink_1()
                    .flex()
                    .items_center()
                    .rounded(zpx(TAB / 2.))
                    .overflow_x_scroll()
                    .track_scroll(&self.float_scroll)
                    .children(self.float_tabs(cx)),
            )
            .child(
                icon_button("float-new-tab", icon::PLUS)
                    .compact()
                    .tooltip("New floating tab")
                    .on_click(cx.listener(|this, _, window, cx| this.new_floating(window, cx))),
            )
            .child(handle)
            .child(self.float_buttons(maximized, cx))
            .with_spring(
                "float-bar",
                SpringAnimation::new(SNAPPY).to(self.bar_shown()),
                |bar, phase| {
                    let out = phase.0.clamp(0., 1.);
                    bar.opacity(out)
                        .top(zpx(INSET - (BAR + INSET + 2.) * (1. - out)))
                },
            );
        div()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .h(zpx(INSET + BAR + SHADOW))
            .overflow_hidden()
            .child(bar)
    }

    fn float_buttons(&self, maximized: bool, cx: &mut Context<Self>) -> Div {
        let (size_icon, size_tip) = if maximized {
            (icon::WINDOW_RESTORE, "Restore")
        } else {
            (icon::WINDOW_MAXIMIZE, "Maximize")
        };
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(zpx(space::S2))
            .child(
                icon_button("float-preview", icon::FLOAT)
                    .compact()
                    .tooltip("Picture in picture")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.shrink_float(View::Preview, window, cx)
                    })),
            )
            .child(
                icon_button("float-minimize", icon::MINIMIZE)
                    .compact()
                    .tooltip("Minimize")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.shrink_float(View::Minimized, window, cx)
                    })),
            )
            .child(
                icon_button("float-maximize", size_icon)
                    .compact()
                    .tooltip(size_tip)
                    .on_click(cx.listener(|this, _, _, cx| this.maximize_float(cx))),
            )
            .child(
                icon_button("float-close", icon::CLOSE)
                    .compact()
                    .tooltip("Close")
                    .danger()
                    .on_click(cx.listener(|this, _, window, cx| {
                        if let Some(float) = &this.float {
                            this.end_floating(float.tabs.clone(), window, cx);
                        }
                    })),
            )
    }

    /// The tabs, each after the first behind a divider that hides beside the
    /// active one.
    fn float_tabs(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(float) = &self.float else {
            return Vec::new();
        };
        let active = float.tabs.iter().position(|tab| *tab == float.active);
        float
            .tabs
            .iter()
            .enumerate()
            .map(|(index, tab)| {
                let bare = index == 0 || active == Some(index) || active == Some(index - 1);
                div()
                    .flex()
                    .flex_shrink_1()
                    .items_center()
                    .child(
                        div()
                            .flex_none()
                            .w(line())
                            .h(zpx(TAB_ICON))
                            .when(!bare, |divider| divider.bg(token::border())),
                    )
                    .child(self.float_tab(tab, active == Some(index), cx))
                    .into_any_element()
            })
            .collect()
    }

    fn float_tab(&self, selector: &str, active: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let id = SharedString::from(format!("float-tab-{selector}"));
        let session = self.snapshot.session(selector).map(|(_, session)| session);
        let badge = match session {
            Some(session) => program_badge(session, TAB_ICON),
            None => glyph(icon::TERMINAL, TAB_ICON, token::text_muted()),
        };
        let name = match self.rename_field(&Rename::Tab(selector.to_owned()), cx) {
            Some(field) => field.w(zpx(size::TAB)).into_any_element(),
            None => tab_label(self.float_title(selector), active, false).into_any_element(),
        };
        let light = (!active).then(|| self.light(&[selector], cx)).flatten();
        let (open, close, middle) = (
            selector.to_owned(),
            selector.to_owned(),
            selector.to_owned(),
        );
        div()
            .id(id.clone())
            .group(id.clone())
            .flex_shrink_1()
            .h(zpx(TAB))
            .max_w(zpx(size::TAB))
            .min_w(zpx(TAB_LEAST))
            .pl(zpx(space::S12))
            .pr(zpx(space::S6))
            .flex()
            .items_center()
            .gap(zpx(space::S8))
            .rounded(zpx(TAB / 2.))
            .border(line())
            .border_color(gpui::transparent_black())
            .text_size(zpx(size::META))
            .when(active, |tab| {
                tab.bg(token::raised()).border_color(token::border())
            })
            .when(!active, |tab| {
                tab.hover(|tab| tab.bg(token::text().opacity(0.04)))
            })
            .child(badge)
            .child(div().flex_1().min_w_0().flex().child(name))
            .child(lit_button(
                light,
                id.clone(),
                hover_button(
                    SharedString::from(format!("close-{id}")),
                    id,
                    icon::CLOSE,
                    active,
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.end_floating(vec![close.clone()], window, cx);
                })),
            ))
            // Middle click closes, as the close button does.
            .on_mouse_up(
                MouseButton::Middle,
                cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.end_floating(vec![middle.clone()], window, cx);
                }),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                if event.click_count() >= 2 {
                    this.rename_selector(&open, window, cx);
                } else {
                    this.show_floating(open.clone(), window, cx);
                }
            }))
    }

    /// A tab's name; its program's until a title or name is known.
    pub(super) fn float_title(&self, selector: &str) -> String {
        let title = self.pane_title(selector);
        if !title.is_empty() {
            return title;
        }
        match self.snapshot.session(selector) {
            Some((_, session)) => front_program(session).to_owned(),
            None => "Terminal".to_owned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bar_comes_out_at_the_edge_and_stays_while_used() {
        assert!(near((100., 5.), 400., false));
        assert!(near((100., -3.), 400., false));
        // Text under the edge is not a reach for the bar, but the bar is.
        assert!(!near((100., 20.), 400., false));
        assert!(near((100., 20.), 400., true));
        assert!(!near((100., 60.), 400., true));
        assert!(!near((420., 5.), 400., true));
    }
}
