//! The floating window's title bar: its tabs, room to drag the window by, and
//! its buttons.
use super::{Grip, View};
use crate::desktop::{
    shell::{
        Rename, Shell,
        format::{front_program, program_badge},
    },
    terminal::card::tab_label,
    ui::{
        components::{
            WORKING, dot, glyph, hover_button, icon_button, keep_focus, key, pane_zpx, zpx,
        },
        theme::{icon, radius, size, space, token},
    },
};
use gpui::{
    AnyElement, AppContext, ClickEvent, Context, Div, FontWeight, InteractiveElement, IntoElement,
    MouseButton, ParentElement, SharedString, Stateful, StatefulInteractiveElement, Styled, div,
    prelude::FluentBuilder,
};

pub(super) const BAR: f32 = 36.;
const TAB_ICON: f32 = 15.;
/// The active tab's least and most width, and the line under it.
const TAB_WIDTH: (f32, f32) = (170., 320.);
const UNDERLINE: f32 = 2.;
/// The least room left in the bar to drag the window by.
const HANDLE: f32 = 40.;

impl Shell {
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
        keep_focus(div())
            .flex_none()
            .h(zpx(BAR))
            .pr(zpx(space::S6))
            .flex()
            .items_center()
            .gap(zpx(space::S6))
            .rounded_t(pane_zpx(radius::XL))
            .bg(token::chrome())
            .child(
                div()
                    .id("float-tabs")
                    .h_full()
                    .min_w_0()
                    .flex_shrink_1()
                    .flex()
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
    }

    fn float_buttons(&self, maximized: bool, cx: &mut Context<Self>) -> Div {
        let (size_icon, size_tip) = if maximized {
            (icon::RESTORE, "Restore")
        } else {
            (icon::MAXIMIZE, "Maximize")
        };
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(zpx(space::S4))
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

    fn float_tabs(&self, cx: &mut Context<Self>) -> Vec<Stateful<Div>> {
        let Some(float) = &self.float else {
            return Vec::new();
        };
        float
            .tabs
            .iter()
            .enumerate()
            .map(|(index, tab)| {
                self.float_tab(tab, *tab == float.active, cx)
                    // The first tab fills the window's corner.
                    .when(index == 0, |tab| tab.rounded_tl(pane_zpx(radius::XL)))
            })
            .collect()
    }

    /// A spinner while the tab's agent works, or a light when it or a bell
    /// wants a look.
    fn float_status(
        &self,
        selector: &str,
        active: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let working = self
            .snapshot
            .session(selector)
            .and_then(|(_, session)| self.agent(session, cx))
            .filter(|agent| agent.working())
            .and_then(|agent| agent.tint());
        if let Some(tint) = working {
            let spinner = self
                .spinners
                .get(key("float-working", selector), (WORKING, tint), cx);
            return Some(spinner.into_any_element());
        }
        let light = (!active).then(|| self.light(&[selector], cx)).flatten()?;
        Some(dot(light).size(zpx(7.)).into_any_element())
    }

    /// The active tab is filled, underlined and carries the close button; the
    /// others are only as wide as their names.
    fn float_tab(&self, selector: &str, active: bool, cx: &mut Context<Self>) -> Stateful<Div> {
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
        let (open, close, middle) = (
            selector.to_owned(),
            selector.to_owned(),
            selector.to_owned(),
        );
        let close = active.then(|| {
            hover_button(
                SharedString::from(format!("close-{id}")),
                id.clone(),
                icon::CLOSE,
                true,
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.end_floating(vec![close.clone()], window, cx);
            }))
        });
        // Bright while the window has the keyboard.
        let underline = if self.float_front().is_some() {
            token::text()
        } else {
            token::text_faint()
        };
        div()
            .id(id)
            .relative()
            .flex_none()
            .h_full()
            .max_w(zpx(size::TAB))
            .px(zpx(space::S12))
            .flex()
            .items_center()
            .gap(zpx(space::S8))
            .text_size(zpx(size::META))
            .when(active, |tab| {
                tab.min_w(zpx(TAB_WIDTH.0))
                    .max_w(zpx(TAB_WIDTH.1))
                    .pr(zpx(space::S8))
                    .bg(token::text().opacity(0.08))
                    .font_weight(FontWeight::MEDIUM)
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .right_0()
                            .bottom_0()
                            .h(zpx(UNDERLINE))
                            .bg(underline),
                    )
            })
            .when(!active, |tab| {
                tab.hover(|tab| tab.bg(token::text().opacity(0.04)))
            })
            .children(self.float_status(selector, active, cx))
            .child(badge.when(!active, |badge| badge.opacity(0.6)))
            .child(div().flex_1().min_w_0().flex().child(name))
            .children(close)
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
