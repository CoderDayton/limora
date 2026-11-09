//! The settings window: categories on the left, their settings on the right.
//! Rows come from `settings_catalog`; their controls are in `settings_controls`.
use super::Shell;
use crate::desktop::{
    components::{glyph, icon_button, line, zpx},
    names, settings,
    settings_catalog::{self as catalog, CATEGORIES, Category, Control, Extra, Group, Item},
    theme::{self, color, icon, size},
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
pub(super) struct SettingsUi {
    pub(super) category: usize,
    pub(super) query: String,
    /// A text setting being typed into, with its draft.
    pub(super) editing: Option<(&'static str, String)>,
    /// A shortcut waiting for its new keys.
    pub(super) recording: Option<&'static str>,
    /// The dropdown that is open.
    pub(super) open_select: Option<&'static str>,
    pub(super) scroll: ScrollHandle,
}

impl Shell {
    /// Set a preference, apply what takes effect at once, and save.
    pub(super) fn change_pref(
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
        // Panes keep the editor command with their font settings.
        if item.key == catalog::ZOOM_KEY
            || item.key.starts_with("terminal.")
            || item.key == "files.editor"
        {
            self.apply_sizes(window, cx);
        }
        if item.key.starts_with("appearance.") {
            self.apply_look(window);
        }
        self.save_settings();
        cx.notify();
    }

    /// Zoom and terminal font size, applied to the window and every pane.
    pub(super) fn apply_sizes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.set_rem_size(px(theme::zoom::rem(self.settings.ui_zoom())));
        for pane in self.panes.values() {
            pane.view.update(cx, |terminal, cx| {
                terminal.set_font(&self.settings, window, cx)
            });
        }
    }

    /// Theme, accent and interface font from the settings, repainted.
    pub(super) fn apply_look(&self, window: &mut Window) {
        theme::look::set(self.settings.look(system_light(window)));
        // Every view paints with the new look, terminals included.
        window.refresh();
    }

    pub(super) fn save_settings(&mut self) {
        if let Err(error) = settings::save(&self.settings) {
            self.error = Some(format!("Settings not saved: {error:#}"));
        }
    }

    /// Opens on its last category with nothing half-edited.
    pub(super) fn reset_settings_ui(&mut self) {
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
                "escape" => self.settings_ui.editing = None,
                "enter" => {
                    let (target, draft) = (*target, draft.clone());
                    self.settings_ui.editing = None;
                    if let Some(item) = catalog::item(target) {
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

    pub(super) fn settings_window(&self, cx: &mut Context<Self>) -> impl IntoElement {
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
            .rounded(zpx(size::RADIUS + 4.))
            .bg(color(theme::PANE))
            .border(line())
            .border_color(color(theme::BORDER))
            .shadow_lg()
            .text_size(zpx(size::SMALL))
            .child(self.settings_rail(cx))
            .child(self.settings_main(cx))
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
            .gap(zpx(4.))
            .p(zpx(12.))
            .bg(color(theme::CHROME))
            .border_r(line())
            .border_color(color(theme::BORDER))
            .child(
                div()
                    .px(zpx(8.))
                    .pt(zpx(6.))
                    .pb(zpx(10.))
                    .text_size(zpx(20.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Settings"),
            )
            .child(search_box(&ui.query))
            .child(
                div()
                    .id("settings-categories")
                    .mt(zpx(8.))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(zpx(2.))
                    .children(rows),
            )
            .child(
                div()
                    .px(zpx(8.))
                    .pt(zpx(8.))
                    .text_size(zpx(size::META))
                    .text_color(color(theme::FAINT))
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
                            .text_color(color(theme::MUTED))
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
                    .pt(zpx(24.))
                    .pb(zpx(16.))
                    .flex()
                    .items_start()
                    .gap(zpx(16.))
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
                                    .mt(zpx(4.))
                                    .text_color(color(theme::MUTED))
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
                    .pt(zpx(16.))
                    .pb(zpx(14.))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(group.title))
                    .when(!group.hint.is_empty(), |head| {
                        head.child(
                            div()
                                .mt(zpx(2.))
                                .text_size(zpx(size::META))
                                .text_color(color(theme::MUTED))
                                .child(group.hint),
                        )
                    }),
            )
            .map(|card| match group.extra {
                Extra::None => card,
                Extra::TerminalPreview => card.child(self.terminal_preview()),
                Extra::SchemePicker => card.child(self.scheme_picker(index, cx)),
            })
            .children(
                group
                    .items
                    .iter()
                    .map(|item| self.setting_row(item, None, cx)),
            )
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
                    .map(|(category, item)| self.setting_row(item, Some(category.name), cx)),
            )
            .into_any_element()
    }
}

/// Whether the desktop is in light mode, for the System theme.
pub(super) fn system_light(window: &Window) -> bool {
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
        .rounded(zpx(size::RADIUS))
        .bg(color(theme::BACKDROP))
        .border(line())
        .border_color(color(theme::BORDER))
}

fn search_box(query: &str) -> impl IntoElement {
    let empty = query.is_empty();
    div()
        .h(zpx(36.))
        .px(zpx(10.))
        .flex()
        .items_center()
        .gap(zpx(8.))
        .rounded(zpx(size::CONTROL_RADIUS))
        .bg(color(theme::RAISED))
        .border(line())
        .border_color(color(if empty { theme::BORDER } else { theme::ACCENT }))
        .child(glyph(icon::SEARCH, size::ICON_SMALL, color(theme::MUTED)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(color(if empty { theme::FAINT } else { theme::TEXT }))
                .child(if empty {
                    "Type to search".to_owned()
                } else {
                    query.to_owned()
                }),
        )
        .when(!empty, |field| {
            field.child(div().w(px(1.5)).h(zpx(18.)).bg(color(theme::ACCENT)))
        })
}

fn category_row(
    index: usize,
    category: &'static Category,
    chosen: bool,
    changed: usize,
    cx: &mut Context<Shell>,
) -> AnyElement {
    let tint = color(if chosen { theme::TEXT } else { theme::MUTED });
    div()
        .id(SharedString::from(format!("settings-category-{index}")))
        .h(zpx(36.))
        .px(zpx(10.))
        .flex()
        .items_center()
        .gap(zpx(10.))
        .rounded(zpx(size::CONTROL_RADIUS))
        .cursor_pointer()
        .text_color(tint)
        .when(chosen, |row| row.bg(color(theme::RAISED)))
        .when(!chosen, |row| {
            row.hover(|row| {
                row.bg(color(theme::RAISED).opacity(0.6))
                    .text_color(color(theme::TEXT))
            })
        })
        .child(glyph(category.icon, 18., tint))
        .child(div().flex_1().min_w_0().truncate().child(category.name))
        .when(changed > 0, |row| {
            row.child(
                div()
                    .font_family(theme::MONO)
                    .text_size(zpx(size::LABEL))
                    .text_color(color(theme::ACCENT))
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

/// A recorded shortcut as it is shown and saved, such as `Ctrl+Shift+T`.
fn shortcut_text(keystroke: &gpui::Keystroke) -> String {
    let modifiers = keystroke.modifiers;
    let mut text = String::new();
    for (held, name) in [
        (modifiers.control, "Ctrl+"),
        (modifiers.alt, "Alt+"),
        (modifiers.shift, "Shift+"),
        (modifiers.platform, "Super+"),
    ] {
        if held {
            text.push_str(name);
        }
    }
    let key = &keystroke.key;
    let mut chars = key.chars();
    match (chars.next(), chars.next()) {
        (Some(only), None) => text.extend(only.to_uppercase()),
        _ => {
            let mut chars = key.chars();
            if let Some(first) = chars.next() {
                text.extend(first.to_uppercase());
                text.push_str(chars.as_str());
            }
        }
    }
    text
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
