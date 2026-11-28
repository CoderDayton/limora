//! The settings window: categories on the left, their settings on the right.
//! Rows come from `catalog`; their controls are in `controls`.
use super::catalog::{self, CATEGORIES, Category, Control, Extra, Group, Item};
use crate::desktop::{
    settings,
    shell::Shell,
    tabs::names,
    terminal::input::{self, shortcut_text},
    ui::{
        components::{dismiss_layer, glyph, icon_button, line, zpx},
        theme::{
            self, icon, radius, size, space,
            token::{self, Tone},
        },
    },
};
use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, KeyDownEvent, ParentElement,
    ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Window, div, point,
    prelude::FluentBuilder, px, relative,
};
use serde_json::Value;

const WIDTH: f32 = 1040.;
const HEIGHT: f32 = 800.;
const RAIL: f32 = 248.;

/// Where the settings window is: its category, search and what is being edited.
#[derive(Default)]
pub(crate) struct SettingsUi {
    pub(crate) category: usize,
    pub(crate) query: String,
    /// A text setting being typed into, with its draft.
    pub(crate) editing: Option<(&'static str, String)>,
    /// A shortcut waiting for its new keys.
    pub(crate) recording: Option<&'static str>,
    /// The dropdown that is open.
    pub(crate) open_select: Option<&'static str>,
    pub(crate) scroll: ScrollHandle,
    pub(crate) tools: Vec<crate::desktop::editor::downloads::Overview>,
    pub(crate) tools_task: Option<gpui::Task<()>>,
}

impl Shell {
    /// Set a preference, apply what takes effect at once, and save.
    pub(crate) fn change_pref(
        &mut self,
        item: &'static Item,
        value: Option<Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let before = self.settings.clone();
        self.settings.set_pref(item, value);
        if self.settings == before {
            return;
        }
        if item.key == catalog::ZOOM_KEY || item.key.starts_with("terminal.") {
            self.apply_sizes(window, cx);
        }
        if item.key == "agents.resume" {
            crate::desktop::agents::hooks::apply(self.settings.flag(item.key));
        }
        if item.key == "keys.close_pane" {
            input::set_close_key(self.settings.text(item.key), cx);
        }
        if item.key == "files.minimap" || item.key.starts_with("editor.") {
            self.restyle_files(window, cx);
        }
        if item.key.starts_with("appearance.") {
            self.apply_look(window);
            self.restyle_files(window, cx);
        }
        self.save_settings();
        cx.notify();
    }

    /// Zoom and terminal font size, applied to the window and every pane.
    pub(crate) fn apply_sizes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.set_rem_size(px(theme::zoom::rem(self.settings.ui_zoom())));
        for pane in self.panes.values() {
            pane.view.update(cx, |terminal, cx| {
                terminal.set_font(&self.settings, window, cx)
            });
        }
        self.restyle_files(window, cx);
    }

    /// Theme, accent and interface font from the settings, repainted.
    pub(crate) fn apply_look(&self, window: &mut Window) {
        theme::look::set(self.settings.look(system_light(window)));
        // Every view paints with the new look, terminals included.
        window.refresh();
    }

    pub(crate) fn save_settings(&mut self) {
        if let Err(error) = settings::save(&self.settings) {
            self.error = Some(format!("Settings not saved: {error:#}"));
        }
    }

    /// Opens on its last category with nothing half-edited.
    pub(crate) fn reset_settings_ui(&mut self) {
        let ui = &mut self.settings_ui;
        ui.query.clear();
        ui.editing = None;
        ui.recording = None;
        ui.open_select = None;
    }

    fn settings_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let key = keystroke.key.as_str();
        cx.stop_propagation();
        if let Some(target) = self.settings_ui.recording {
            if key == "escape" {
                self.settings_ui.recording = None;
            } else if !matches!(key, "control" | "shift" | "alt" | "platform" | "function") {
                let keys = shortcut_text(keystroke);
                self.settings_ui.recording = None;
                if let Some(item) = catalog::item(target) {
                    self.change_pref(item, Some(keys.into()), window, cx);
                }
            }
            cx.notify();
            return;
        }
        if let Some((target, draft)) = self.settings_ui.editing.as_mut() {
            match key {
                "escape" => {
                    self.settings_ui.editing = None;
                    self.settings_ui.open_select = None;
                }
                "enter" => {
                    let (target, draft) = (*target, draft.clone());
                    self.settings_ui.editing = None;
                    if self.settings_ui.open_select == Some(target) {
                        self.pick_first_match(target, &draft, window, cx);
                    } else if let Some(item) = catalog::item(target) {
                        self.change_pref(item, Some(draft.into()), window, cx);
                    }
                }
                _ => {
                    if !keystroke.modifiers.control && !keystroke.modifiers.platform {
                        names::edit(draft, key, keystroke.key_char.as_deref());
                    }
                }
            }
            cx.notify();
            return;
        }
        let ui = &mut self.settings_ui;
        match key {
            "escape" if ui.open_select.is_some() => ui.open_select = None,
            "escape" if !ui.query.is_empty() => ui.query.clear(),
            "escape" => {
                self.close_dialog(window, cx);
                return;
            }
            // Typing anywhere searches.
            _ if !keystroke.modifiers.control && !keystroke.modifiers.platform => {
                if names::edit(&mut ui.query, key, keystroke.key_char.as_deref()) {
                    ui.scroll.set_offset(point(px(0.), px(0.)));
                }
            }
            _ => return,
        }
        cx.notify();
    }

    pub(crate) fn settings_window(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("settings")
            .on_click(|_, _, cx| cx.stop_propagation())
            .track_focus(&self.dialog_focus)
            .on_key_down(cx.listener(Self::settings_key))
            .w(zpx(WIDTH))
            .h(zpx(HEIGHT))
            .max_w(relative(0.94))
            .max_h(relative(0.92))
            .flex()
            .overflow_hidden()
            .rounded(zpx(radius::XXL))
            .bg(token::pane())
            .border(line())
            .border_color(token::border())
            .shadow_lg()
            .text_size(zpx(size::SMALL))
            .child(self.settings_rail(cx))
            .child(self.settings_main(cx))
            .when(self.settings_ui.open_select.is_some(), |window| {
                let shell = cx.entity().downgrade();
                window.child(dismiss_layer("select-backdrop", move |_, cx| {
                    let _ = shell.update(cx, |this, cx| {
                        this.settings_ui.open_select = None;
                        this.settings_ui.editing = None;
                        cx.notify();
                    });
                }))
            })
    }

    fn settings_rail(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = &self.settings_ui;
        let searching = !ui.query.is_empty();
        let mut rows = Vec::with_capacity(CATEGORIES.len());
        for (index, category) in CATEGORIES.iter().enumerate() {
            let chosen = index == ui.category && !searching;
            let changed = changed_in(category, &self.settings);
            rows.push(category_row(index, category, chosen, changed, cx));
        }
        div()
            .w(zpx(RAIL))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .gap(zpx(space::S4))
            .p(zpx(space::S12))
            .bg(token::chrome())
            .border_r(line())
            .border_color(token::border())
            .child(
                div()
                    .px(zpx(space::S8))
                    .pt(zpx(space::S6))
                    .pb(zpx(space::S10))
                    .text_size(zpx(20.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Settings"),
            )
            .child(search_box(&ui.query))
            .child(
                div()
                    .id("settings-categories")
                    .mt(zpx(space::S8))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(zpx(space::S2))
                    .children(rows),
            )
            .child(
                div()
                    .px(zpx(space::S8))
                    .pt(zpx(space::S8))
                    .text_size(zpx(size::META))
                    .text_color(token::text_faint())
                    .child("Saved as you go to settings.json"),
            )
    }

    fn settings_main(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = &self.settings_ui;
        let (title, blurb, groups): (SharedString, SharedString, Vec<AnyElement>) =
            if ui.query.is_empty() {
                let category = &CATEGORIES[ui.category.min(CATEGORIES.len() - 1)];
                (
                    category.name.into(),
                    category.blurb.into(),
                    category
                        .groups
                        .iter()
                        .enumerate()
                        .map(|(index, group)| self.settings_group(index, group, cx))
                        .collect(),
                )
            } else {
                let found = search(&ui.query);
                let count = format!(
                    "{} result{} for “{}”",
                    found.len(),
                    if found.len() == 1 { "" } else { "s" },
                    ui.query
                );
                let body = if found.is_empty() {
                    vec![
                        div()
                            .py(zpx(40.))
                            .flex()
                            .justify_center()
                            .text_color(token::text_muted())
                            .child("Nothing matches. Try “font”, “cursor” or “notify”.")
                            .into_any_element(),
                    ]
                } else {
                    vec![self.search_results(&found, cx)]
                };
                ("Search".into(), count.into(), body)
            };
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .px(zpx(32.))
                    .pt(zpx(space::S24))
                    .pb(zpx(space::S16))
                    .flex()
                    .items_start()
                    .gap(zpx(space::S16))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(zpx(24.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(title),
                            )
                            .child(
                                div()
                                    .mt(zpx(space::S4))
                                    .text_color(token::text_muted())
                                    .child(blurb),
                            ),
                    )
                    .child(
                        icon_button("settings-close", icon::CLOSE)
                            .tooltip("Close")
                            .on_click(
                                cx.listener(|this, _, window, cx| this.close_dialog(window, cx)),
                            ),
                    ),
            )
            .child(
                div()
                    .id("settings-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&ui.scroll)
                    .px(zpx(32.))
                    .pb(zpx(32.))
                    .flex()
                    .flex_col()
                    .gap(zpx(20.))
                    .children(groups),
            )
    }

    fn settings_group(
        &self,
        index: usize,
        group: &'static Group,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        group_card()
            .child(
                div()
                    .px(zpx(20.))
                    .pt(zpx(space::S16))
                    .pb(zpx(space::S14))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(group.title))
                    .when(!group.hint.is_empty(), |head| {
                        head.child(
                            div()
                                .mt(zpx(space::S2))
                                .text_size(zpx(size::META))
                                .text_color(token::text_muted())
                                .child(group.hint),
                        )
                    }),
            )
            .map(|card| match group.extra {
                Extra::None | Extra::LanguageTools => card,
                Extra::TerminalPreview => card.child(self.terminal_preview()),
                Extra::SchemePicker => card.child(self.scheme_picker(index, cx)),
            })
            .children(
                group
                    .items
                    .iter()
                    .filter(|item| self.shows_setting(item))
                    .map(|item| self.setting_row(item, None, cx)),
            )
            .when(group.extra == Extra::LanguageTools, |card| {
                card.child(self.language_tools(cx))
            })
            .into_any_element()
    }

    fn search_results(
        &self,
        found: &[(&'static Category, &'static Item)],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        group_card()
            .children(
                found
                    .iter()
                    .filter(|(_, item)| self.shows_setting(item))
                    .map(|(category, item)| self.setting_row(item, Some(category.name), cx)),
            )
            .into_any_element()
    }
}

/// Whether the desktop is in light mode, for the System theme.
pub(crate) fn system_light(window: &Window) -> bool {
    matches!(
        window.appearance(),
        gpui::WindowAppearance::Light | gpui::WindowAppearance::VibrantLight
    )
}

/// A group's card.
fn group_card() -> gpui::Div {
    div()
        // Full height inside the scrolling column, never squeezed to fit it.
        .flex_none()
        .flex()
        .flex_col()
        .overflow_hidden()
        .rounded(zpx(radius::XL))
        .bg(token::backdrop())
        .border(line())
        .border_color(token::border())
}

fn search_box(query: &str) -> impl IntoElement {
    let empty = query.is_empty();
    div()
        .h(zpx(36.))
        .px(zpx(space::S10))
        .flex()
        .items_center()
        .gap(zpx(space::S8))
        .rounded(zpx(radius::MD))
        .bg(token::raised())
        .border(line())
        .border_color(if empty {
            token::border()
        } else {
            token::focus()
        })
        .child(glyph(icon::SEARCH, size::ICON_SMALL, token::text_muted()))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(if empty {
                    token::text_faint()
                } else {
                    token::text()
                })
                .child(if empty {
                    "Type to search".to_owned()
                } else {
                    query.to_owned()
                }),
        )
        .when(!empty, |field| {
            field.child(div().w(px(1.5)).h(zpx(18.)).bg(Tone::Accent.solid()))
        })
}

fn category_row(
    index: usize,
    category: &'static Category,
    chosen: bool,
    changed: usize,
    cx: &mut Context<Shell>,
) -> AnyElement {
    let tint = if chosen {
        token::text()
    } else {
        token::text_muted()
    };
    div()
        .id(SharedString::from(format!("settings-category-{index}")))
        .h(zpx(36.))
        .px(zpx(space::S10))
        .flex()
        .items_center()
        .gap(zpx(space::S10))
        .rounded(zpx(radius::MD))
        .cursor_pointer()
        .text_color(tint)
        .when(chosen, |row| row.bg(token::raised()))
        .when(!chosen, |row| {
            row.hover(|row| row.bg(token::raised_soft()).text_color(token::text()))
        })
        .child(glyph(category.icon, 18., tint))
        .child(div().flex_1().min_w_0().truncate().child(category.name))
        .when(changed > 0, |row| {
            row.child(
                div()
                    .font_family(theme::MONO)
                    .text_size(zpx(size::LABEL))
                    .text_color(Tone::Accent.solid())
                    .child(changed.to_string()),
            )
        })
        .on_click(cx.listener(move |this, _, _, cx| {
            let ui = &mut this.settings_ui;
            ui.category = index;
            ui.query.clear();
            ui.editing = None;
            ui.open_select = None;
            ui.scroll.set_offset(point(px(0.), px(0.)));
            cx.notify();
        }))
        .into_any_element()
}

/// How many of a category's settings differ from their defaults.
fn changed_in(category: &Category, settings: &settings::Settings) -> usize {
    category
        .groups
        .iter()
        .flat_map(|group| group.items)
        .filter(|item| !matches!(item.control, Control::Action(_)) && settings.pref_changed(item))
        .count()
}

/// Settings whose name, hint or category mentions every word of `query`.
fn search(query: &str) -> Vec<(&'static Category, &'static Item)> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    let mut found = Vec::new();
    for category in CATEGORIES {
        for group in category.groups {
            for item in group.items {
                let text = format!(
                    "{} {} {} {}",
                    item.label, item.hint, group.title, category.name
                )
                .to_lowercase();
                if words.iter().all(|word| text.contains(word.as_str())) {
                    found.push((category, item));
                }
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_needs_every_word() {
        assert!(
            search("cursor blink")
                .iter()
                .any(|(_, item)| item.key == "terminal.cursor_blink")
        );
        assert!(search("cursor nonsense").is_empty());
        assert!(search("FONT").len() > 3);
    }
}
