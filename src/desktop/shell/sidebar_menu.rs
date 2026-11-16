//! The sidebar's options: what its rows show, how sessions are ordered, and
//! which are left out. Each control is a setting, so the same choices sit
//! in the settings window.

use super::{
    Shell,
    settings_controls::{choice, toggle},
};
use crate::desktop::{
    components::{icon_button, menu, menu_separator, zpx},
    settings_catalog::{self as catalog, Control},
    theme::{icon, size, space, token},
};
use gpui::{
    AnyElement, Context, Div, FontWeight, IntoElement, ParentElement, Styled, deferred, div,
    prelude::FluentBuilder,
};

const MENU_WIDTH: f32 = 320.;
/// The settings that leave sessions or spaces out; any one lights the button.
const FILTERS: [&str; 2] = ["sidebar.hide_idle", "sidebar.hide_empty"];

fn heading(text: &'static str) -> Div {
    div()
        .px(zpx(space::S8))
        .pt(zpx(space::S8))
        .pb(zpx(space::S2))
        .text_size(zpx(size::LABEL))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(token::text_muted())
        .child(text)
}

impl Shell {
    /// One setting as a menu row: a switch beside its label, or a choice
    /// under it.
    fn option(&self, key: &'static str, cx: &mut Context<Self>) -> Option<AnyElement> {
        let item = catalog::item(key)?;
        let label = div()
            .min_w_0()
            .text_size(zpx(size::SMALL - 1.))
            .text_color(token::text())
            .child(item.label);
        let row = div().px(zpx(space::S8)).py(zpx(5.)).flex();
        Some(match item.control {
            Control::Choice(options) => row
                .flex_col()
                .gap(zpx(space::S6))
                .child(label)
                .child(
                    div()
                        .flex()
                        .child(choice(item, &self.settings.text(key), options, cx)),
                )
                .into_any_element(),
            _ => row
                .items_center()
                .justify_between()
                .gap(zpx(space::S12))
                .child(label)
                .child(toggle(item, self.settings.flag(key), cx))
                .into_any_element(),
        })
    }

    /// The options button beside the space count, and its menu while open.
    pub(super) fn sidebar_options(&self, cx: &mut Context<Self>) -> Div {
        let open = self.sidebar_menu;
        let filtered = FILTERS.iter().any(|key| self.settings.flag(key));
        let mut popup = menu("sidebar-menu", MENU_WIDTH).child(
            div()
                .px(zpx(space::S8))
                .pt(zpx(space::S6))
                .text_size(zpx(size::BODY))
                .font_weight(FontWeight::SEMIBOLD)
                .child("Sidebar options"),
        );
        let sections: [(&str, &[&str]); 3] = [
            (
                "Show",
                &[
                    "sidebar.layout",
                    "sidebar.session_detail",
                    "sidebar.git_stats",
                ],
            ),
            ("Order", &["sidebar.sort"]),
            ("Filters", &FILTERS),
        ];
        for (at, (name, keys)) in sections.into_iter().enumerate() {
            if at > 0 {
                popup = popup.child(menu_separator());
            }
            popup = popup
                .child(heading(name))
                .children(keys.iter().filter_map(|key| self.option(key, cx)));
        }
        div()
            .relative()
            .flex_none()
            .child(
                icon_button("sidebar-options", icon::FILTER)
                    .when(!open, |button| button.tooltip("Sidebar options"))
                    .toggled(open || filtered)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.sidebar_menu = !this.sidebar_menu;
                        cx.notify();
                    })),
            )
            .when(open, |options| {
                let at = div().absolute().top(zpx(32.)).left_0();
                options.child(deferred(at.child(popup)).with_priority(2))
            })
    }
}
