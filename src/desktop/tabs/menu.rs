//! A tab's right-click menu: split, pin, rename, close and colour.
use super::TabColor;
use crate::desktop::{
    shell::Shell,
    tabs,
    terminal::PaneCommand,
    ui::{
        components::{Menu, Tooltip, glyph, menu, menu_item, menu_separator, zpx},
        theme::{color, icon, size, space, token},
    },
};
use gpui::{
    Context, Hsla, InteractiveElement, IntoElement, ParentElement, Pixels, Point,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
};

const MENU_WIDTH: f32 = 268.;
const SWATCH: f32 = 16.;

/// The open tab menu: which tab, and where the pointer opened it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct TabMenu {
    pub tab: u64,
    pub at: Point<Pixels>,
}

impl Shell {
    pub(crate) fn tab_menu_popup(&self, tab: u64, cx: &mut Context<Self>) -> impl IntoElement {
        let strip = self.space_tabs();
        let place = strip.iter().position(|&index| self.tabs[index].id == tab);
        let current = place.map(|place| &self.tabs[strip[place]]);
        let pinned = current.is_some_and(|tab| tab.pinned);
        let chosen = current.and_then(|tab| tab.color);
        // Bulk closes leave pinned tabs alone.
        let closable = |indices: &[usize]| -> Vec<u64> {
            indices
                .iter()
                .map(|&index| &self.tabs[index])
                .filter(|other| !other.pinned && other.id != tab)
                .map(|other| other.id)
                .collect()
        };
        let others = closable(&strip);
        let right = place.map_or_else(Vec::new, |place| closable(&strip[place + 1..]));
        let focus = current.map(|tab| tab.focus.clone());
        let split = |id: &'static str, glyph, label, stacked| {
            let focus = focus.clone();
            menu_item(id, glyph, label, false).on_click(cx.listener(
                move |this: &mut Self, _, window, cx| {
                    this.tab_menu = None;
                    if let Some(focus) = focus.clone() {
                        this.open(focus, window, cx);
                        this.command(PaneCommand::Split { stacked }, window, cx);
                    }
                    cx.notify();
                },
            ))
        };
        let close = |id: &'static str, label, ids: Vec<u64>| {
            let disabled = ids.is_empty();
            menu_item(id, icon::CLOSE, label, false)
                .when(disabled, |item| item.opacity(0.4))
                .on_click(cx.listener(move |this: &mut Self, _, window, cx| {
                    this.tab_menu = None;
                    if !ids.is_empty() {
                        this.end_tabs(ids.clone(), window, cx);
                    }
                    cx.notify();
                }))
        };
        let menu = menu("tab-menu", MENU_WIDTH)
            .child(split(
                "tab-split-right",
                icon::SPLIT_RIGHT,
                "Split right",
                false,
            ))
            .child(split(
                "tab-split-down",
                icon::SPLIT_DOWN,
                "Split down",
                true,
            ))
            .child(menu_separator())
            .child(
                menu_item(
                    "tab-pin",
                    icon::PIN,
                    if pinned { "Unpin tab" } else { "Pin tab" },
                    false,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.tab_menu = None;
                    tabs::set_pinned(&mut this.tabs, tab, !pinned);
                    cx.notify();
                })),
            );
        self.session_items(menu, focus, cx)
            .child(menu_separator())
            .child(close("tab-close", "Close", vec![tab]))
            .child(close("tab-close-others", "Close others", others))
            .child(close("tab-close-right", "Close to the right", right))
            .child(menu_separator())
            .child(self.colour_row(tab, chosen, cx))
    }

    fn session_items(&self, menu: Menu, focus: Option<String>, cx: &Context<Self>) -> Menu {
        let Some(focus) = focus.filter(|focus| self.snapshot.session(focus).is_some()) else {
            return menu;
        };
        let approving = self.approves(&focus);
        let rename = focus.clone();
        menu.child(
            menu_item("tab-rename", icon::PENCIL, "Rename", false).on_click(cx.listener(
                move |this, _, window: &mut Window, cx| {
                    this.tab_menu = None;
                    this.rename_selector(&rename, window, cx);
                    cx.notify();
                },
            )),
        )
        .child(
            menu_item(
                "tab-approve",
                icon::AGENT,
                if approving {
                    "Stop auto-approving permissions"
                } else {
                    "Auto-approve permissions"
                },
                false,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.tab_menu = None;
                this.flip_approve(&focus, cx);
            })),
        )
    }

    /// "Tab colour" and a swatch per colour, the first clearing it.
    fn colour_row(
        &self,
        tab: u64,
        chosen: Option<TabColor>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mut swatches = vec![
            swatch("tab-colour-none", None, chosen.is_none(), "No colour")
                .on_click(cx.listener(move |this, _, _, cx| this.colour_tab(tab, None, cx)))
                .into_any_element(),
        ];
        swatches.extend(TabColor::ALL.into_iter().map(|choice| {
            swatch(
                gpui::SharedString::from(format!("tab-colour-{}", choice.name())),
                Some(color(choice.rgb())),
                chosen == Some(choice),
                choice.name(),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.colour_tab(tab, Some(choice), cx)))
            .into_any_element()
        }));
        div()
            .px(zpx(9.))
            .pt(zpx(space::S4))
            .pb(zpx(space::S6))
            .flex()
            .flex_col()
            .gap(zpx(space::S8))
            .child(
                div()
                    .text_size(zpx(size::LABEL))
                    .text_color(token::text_muted())
                    .child("Tab colour"),
            )
            .child(div().flex().gap(zpx(space::S4)).children(swatches))
    }

    fn colour_tab(&mut self, tab: u64, choice: Option<TabColor>, cx: &mut Context<Self>) {
        self.tab_menu = None;
        if let Some(tab) = self.tabs.iter_mut().find(|other| other.id == tab) {
            tab.color = choice;
        }
        cx.notify();
    }
}

/// A round colour button; `None` is the "no colour" one, a ring with a cross.
fn swatch(
    id: impl Into<gpui::ElementId>,
    fill: Option<Hsla>,
    chosen: bool,
    name: &'static str,
) -> gpui::Stateful<gpui::Div> {
    let ring = if chosen {
        token::text()
    } else {
        gpui::transparent_black()
    };
    div()
        .id(id)
        .size(zpx(SWATCH + 4.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .border(zpx(1.5))
        .border_color(ring)
        .cursor_pointer()
        .hover(|swatch| swatch.opacity(0.8))
        .child(match fill {
            Some(fill) => div()
                .size(zpx(SWATCH - 2.))
                .rounded_full()
                .bg(fill)
                .into_any_element(),
            None => div()
                .size(zpx(SWATCH - 2.))
                .rounded_full()
                .border(zpx(1.5))
                .border_color(token::text_muted())
                .flex()
                .items_center()
                .justify_center()
                .child(glyph(icon::CLOSE, SWATCH - 8., token::text_muted()))
                .into_any_element(),
        })
        .tooltip(Tooltip::build(name.into(), None))
}
