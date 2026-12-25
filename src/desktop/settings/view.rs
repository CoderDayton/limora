//! The settings window: categories on the left, their settings on the right.
//! Rows come from `catalog`; their controls are in `controls`.
use super::{
    catalog::{self, CATEGORIES, Category, Control, Extra, Group, Item},
    core, gallery, restore, themes,
};
use crate::desktop::{
    settings,
    shell::Shell,
    terminal::input::{self, shortcut_text},
    ui::{
        components::{
            Changed, Input, InputState, clear_glyph_cache, dismiss_layer, glyph, icon_button, line,
            zpx,
        },
        theme::{
            self, icon, radius, size, space,
            token::{self, Tone},
        },
    },
};
use gpui::{
    AnyElement, AppContext, Context, Entity, FontWeight, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, ScrollHandle, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Window, div, point, prelude::FluentBuilder, px, relative,
};
use serde_json::Value;

const WIDTH: f32 = 1040.;
const HEIGHT: f32 = 800.;
const RAIL: f32 = 248.;

/// Where the settings window is: its category, search and what is being edited.
pub(crate) struct SettingsUi {
    pub(crate) category: usize,
    pub(crate) query: Entity<InputState>,
    _query_changes: Subscription,
    /// A text setting or a dropdown's filter being typed into.
    pub(crate) editing: Option<Editing>,
    /// A shortcut waiting for its new keys.
    pub(crate) recording: Option<&'static str>,
    /// The dropdown that is open.
    pub(crate) open_select: Option<&'static str>,
    pub(crate) scroll: ScrollHandle,
    /// The gallery shows every theme, not the first few.
    pub(crate) all_themes: bool,
    pub(crate) tools: Vec<crate::desktop::editor::downloads::Overview>,
    pub(crate) tools_task: Option<gpui::Task<()>>,
    pub(crate) restore: restore::RestoreUi,
    pub(crate) core: core::CoreUi,
    /// What an action button last reported: its key, text and a link to open.
    pub(crate) note: Option<(&'static str, String, Option<String>)>,
}

pub(crate) struct Editing {
    pub(crate) key: &'static str,
    pub(crate) input: Entity<InputState>,
    _events: [Subscription; 2],
}

impl SettingsUi {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Shell>) -> Self {
        let query = cx.new(|cx| InputState::new("Type to search", window, cx));
        let changes = cx.subscribe_in(&query, window, |this: &mut Shell, _, _: &Changed, _, cx| {
            let scroll = &this.settings_ui.scroll;
            scroll.set_offset(point(px(0.), px(0.)));
            cx.notify();
        });
        Self {
            category: 0,
            query,
            _query_changes: changes,
            editing: None,
            recording: None,
            open_select: None,
            scroll: ScrollHandle::new(),
            all_themes: false,
            tools: Vec::new(),
            tools_task: None,
            restore: Default::default(),
            core: Default::default(),
            note: None,
        }
    }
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
        if item.key == catalog::ZOOM_KEY
            || item.key == "appearance.zoom_per_display"
            || item.key.starts_with("terminal.")
        {
            self.apply_sizes(window, cx);
        }
        if item.key == "agents.resume" {
            crate::desktop::agents::hooks::apply(self.settings.flag(item.key));
        }
        if item.key == "panes.close_on_exit" {
            self.close_ended_shell(window, cx);
        }
        if item.key == "advanced.log_level" {
            crate::desktop::logger::set_level(&self.settings.text(item.key));
        }
        if item.key.starts_with("keys.") {
            input::set_keys(&self.settings, cx);
        }
        if item.key == "files.minimap" || item.key.starts_with("editor.") {
            self.restyle_files(window, cx);
        }
        let appearance = item.key.starts_with("appearance.");
        if appearance || item.key.starts_with("colors.") {
            let painted = self.apply_look(window, cx);
            if painted || appearance {
                self.restyle_files(window, cx);
            }
        }
        if item.key == "appearance.theme" {
            self.edit_shown_scheme(window);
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

    /// Theme, accent and interface font from the settings, repainted;
    /// whether any colour changed.
    pub(crate) fn apply_look(&self, window: &mut Window, cx: &mut gpui::App) -> bool {
        theme::look::set(self.settings.look());
        theme::look::apply(window, cx);
        let changed = themes::paint(&self.settings, &self.themes.library, system_light(window));
        if changed {
            // File icons are tinted for the theme.
            clear_glyph_cache();
        }
        themes::save_ground(&self.root);
        for pane in self.panes.values() {
            pane.view.read(cx).apply_screen_settings();
        }
        // Every view paints with the new look, terminals included.
        window.refresh();
        changed
    }

    pub(crate) fn save_settings(&mut self) {
        if let Err(error) = settings::save(&self.settings) {
            self.error = Some(format!("Settings not saved: {error:#}"));
        }
    }

    /// Point the theme picker at the mode that is showing, so a pick shows.
    fn edit_shown_scheme(&mut self, window: &Window) {
        let mode = if self.settings.light(system_light(window)) {
            "light"
        } else {
            "dark"
        };
        if let Some(item) = catalog::item("colors.editing") {
            self.settings.set_pref(item, Some(mode.into()));
        }
    }

    /// Opens on its last category with nothing half-edited.
    pub(crate) fn reset_settings_ui(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.edit_shown_scheme(window);
        let ui = &mut self.settings_ui;
        ui.query.update(cx, |query, cx| query.set_text("", cx));
        ui.editing = None;
        ui.recording = None;
        ui.open_select = None;
        ui.all_themes = false;
    }

    /// Start typing into `key`'s field, holding `text`. A text setting
    /// saves when the field loses focus, like a web input's change.
    pub(crate) fn edit_setting(
        &mut self,
        key: &'static str,
        text: &str,
        placeholder: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = cx.new(|cx| InputState::new(placeholder, window, cx));
        input.update(cx, |input, cx| input.set_text(text, cx));
        let focus = input.read(cx).focus_handle();
        let events = [
            cx.subscribe_in(&input, window, |_, _, _: &Changed, _, cx| cx.notify()),
            cx.on_blur(&focus, window, move |this, window, cx| {
                if this.settings_ui.open_select != Some(key) {
                    this.commit_setting(key, window, cx);
                }
            }),
        ];
        window.focus(&focus, cx);
        self.settings_ui.editing = Some(Editing {
            key,
            input,
            _events: events,
        });
        cx.notify();
    }

    fn commit_setting(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editing) = self
            .settings_ui
            .editing
            .take_if(|editing| editing.key == key)
        else {
            return;
        };
        let text = editing.input.read(cx).text();
        if key == restore::NEW {
            self.add_restore(text, cx);
        } else if core::owns(key) {
            self.commit_core(editing.key, &text, cx);
        } else if self.settings_ui.open_select == Some(editing.key) {
            self.pick_first_match(key, &text, window, cx);
        } else if let Some(item) = catalog::item(key) {
            self.change_pref(item, Some(text.into()), window, cx);
        }
        cx.notify();
    }

    fn settings_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let key = keystroke.key.as_str();
        if let Some(target) = self.settings_ui.recording {
            cx.stop_propagation();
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
        // Every other key belongs to a focused input, which needs it unstopped.
        if let Some(target) = self.settings_ui.editing.as_ref().map(|editing| editing.key) {
            match key {
                "escape" => {
                    self.settings_ui.editing = None;
                    self.settings_ui.open_select = None;
                    window.focus(&self.dialog_focus, cx);
                }
                "enter" => {
                    self.commit_setting(target, window, cx);
                    window.focus(&self.dialog_focus, cx);
                }
                _ => return,
            }
            cx.stop_propagation();
            cx.notify();
            return;
        }
        let query = self.settings_ui.query.clone();
        match key {
            "escape" if self.settings_ui.open_select.is_some() => {
                self.settings_ui.open_select = None
            }
            "escape" if !query.read(cx).is_empty() => query.update(cx, |query, cx| query.clear(cx)),
            "escape" => self.close_dialog(window, cx),
            _ => {
                // Typing anywhere searches.
                let typed = keystroke.key_char.as_deref().filter(|text| {
                    !keystroke.modifiers.control
                        && !keystroke.modifiers.platform
                        && !text.trim().is_empty()
                });
                let Some(typed) = typed.filter(|_| !query.read(cx).focused(window)) else {
                    return;
                };
                query.update(cx, |query, cx| query.append(typed, cx));
                InputState::focus(&query, window, cx);
            }
        }
        cx.stop_propagation();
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
        let searching = !ui.query.read(cx).is_empty();
        let mut rows = Vec::with_capacity(CATEGORIES.len());
        for (index, category) in CATEGORIES.iter().enumerate() {
            let chosen = index == ui.category && !searching;
            let mut changed = changed_in(category, &self.settings);
            if category.name == catalog::CORE {
                changed += ui.core.changed();
            }
            rows.push(category_row(index, category, chosen, changed, cx));
        }
        let saved = if CATEGORIES[ui.category.min(CATEGORIES.len() - 1)].name == catalog::CORE {
            "Saved as you go in the data folder"
        } else {
            "Saved as you go to settings.json"
        };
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
            .child(
                Input::new(&ui.query)
                    .cleanable()
                    .prefix(glyph(icon::SEARCH, size::ICON_SMALL, token::text_muted()))
                    .h(zpx(36.))
                    .rounded(zpx(radius::MD))
                    .bg(token::raised()),
            )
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
                    .child(saved),
            )
    }

    fn settings_main(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = &self.settings_ui;
        let (title, blurb, groups): (SharedString, SharedString, Vec<AnyElement>) =
            if ui.query.read(cx).is_empty() {
                let category = &CATEGORIES[ui.category.min(CATEGORIES.len() - 1)];
                (
                    category.name.into(),
                    category.blurb.into(),
                    category
                        .groups
                        .iter()
                        .map(|group| self.settings_group(group, cx))
                        .collect(),
                )
            } else {
                let query = ui.query.read(cx).text();
                let found = search(&query);
                let themes = gallery::search(&self.themes.library, &query);
                let core = core_groups(&query);
                let results = found.len() + themes.len() + core.len();
                let count = format!(
                    "{results} result{} for “{}”",
                    if results == 1 { "" } else { "s" },
                    query
                );
                let body = if results == 0 {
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
                    let settings = (!found.is_empty()).then(|| self.search_results(&found, cx));
                    let themes = (!themes.is_empty()).then(|| {
                        group_card()
                            .child(self.theme_cards(Some("Themes"), &themes, cx))
                            .into_any_element()
                    });
                    let core = core.iter().map(|group| self.settings_group(group, cx));
                    settings.into_iter().chain(themes).chain(core).collect()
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

    fn settings_group(&self, group: &'static Group, cx: &mut Context<Self>) -> AnyElement {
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
                Extra::TerminalPreview => card.child(self.terminal_preview()),
                _ => card,
            })
            .children(
                group
                    .items
                    .iter()
                    .filter(|item| self.shows_setting(item))
                    .map(|item| self.setting_row(item, None, cx)),
            )
            .map(|card| match group.extra {
                Extra::LanguageTools => card.child(self.language_tools(cx)),
                Extra::RestoreList => card.child(self.restore_list(cx)),
                Extra::CoreService => card.child(self.core_service(cx)),
                Extra::SessionLimits => card.child(self.session_limits(cx)),
                Extra::CoreBounds => {
                    let query = self.settings_ui.query.read(cx).text();
                    card.child(self.core_bounds(&query, cx))
                }
                Extra::ThemePicker => card.child(self.theme_picker(cx)),
                Extra::ThemeProblems => card.children(self.theme_problems(cx)),
                Extra::None | Extra::TerminalPreview => card,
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
            ui.query.update(cx, |query, cx| query.set_text("", cx));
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
    let mut found = Vec::new();
    for category in CATEGORIES {
        for group in category.groups {
            for item in group.items {
                let text = format!(
                    "{} {} {} {}",
                    item.label, item.hint, group.title, category.name
                );
                if mentions(&text, query) {
                    found.push((category, item));
                }
            }
        }
    }
    found
}

/// Whether `text` has every word of `query`.
pub(super) fn mentions(text: &str, query: &str) -> bool {
    let text = text.to_lowercase();
    query
        .split_whitespace()
        .all(|word| text.contains(&word.to_lowercase()))
}

/// The core's groups that mention every word of `query`, themselves or in a
/// row. Theirs are not catalogue rows, which [`search`] finds.
fn core_groups(query: &str) -> Vec<&'static Group> {
    let core = CATEGORIES
        .iter()
        .filter(|category| category.name == catalog::CORE);
    core.flat_map(|category| category.groups)
        .filter(|group| {
            let rows = match group.extra {
                Extra::SessionLimits => core::SESSION,
                Extra::CoreBounds => core::BOUNDS,
                _ => &[],
            };
            let head = format!("{} {} {}", catalog::CORE, group.title, group.hint);
            mentions(&head, query)
                || (rows.iter()).any(|row| mentions(&format!("{head} {}", row.text()), query))
        })
        .collect()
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

    #[test]
    fn search_finds_the_cores_settings() {
        let extras =
            |query| -> Vec<Extra> { core_groups(query).iter().map(|group| group.extra).collect() };
        assert_eq!(extras("largest paste"), [Extra::CoreBounds]);
        assert_eq!(extras("max_input"), [Extra::CoreBounds]);
        assert_eq!(extras("reboot"), [Extra::RestoreList]);
        assert!(extras("cpus").contains(&Extra::SessionLimits));
        assert!(extras("nonsense").is_empty());
    }
}
