//! The settings window's rows and the control each kind of setting uses.
use super::{
    catalog::{self, Control, Item, Range, SCHEMES},
    import::{Format, Scheme},
};
use crate::desktop::{
    shell::Shell,
    ui::{
        components::{
            Input, Steps, dropdown, glyph, line, menu, menu_option, meta, outlined,
            outlined_button, pill, segmented, slider as track, switch, zpx,
        },
        theme::{
            self, hue, icon, radius, size, space,
            token::{self, Tone},
        },
    },
};
use gpui::{
    AnyElement, Context, Div, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement,
    SharedString, Stateful, StatefulInteractiveElement, Styled, Window, deferred, div,
    prelude::FluentBuilder, px, rgb,
};

const COMBO_FROM: usize = 8;
const POPUP_WIDTH: f32 = 240.;
const POPUP_ROWS: f32 = 7.5;
const DIALOG_POPUP: usize = 4;

fn id(key: &str, part: &str) -> SharedString {
    SharedString::from(format!("{key}-{part}"))
}

/// A number shown with as many decimals as its step needs, and its unit.
fn shown(value: f32, range: &Range) -> String {
    let decimals = if range.step >= 1. {
        0
    } else if (range.step * 10.).fract().abs() < 1e-4 {
        1
    } else {
        2
    };
    let number = format!("{value:.decimals$}");
    match range.unit {
        "" => number,
        "×" => format!("{number}×"),
        unit => format!("{number} {unit}"),
    }
}

fn steps(range: &Range) -> Steps {
    Steps {
        min: range.min,
        max: range.max,
        step: range.step,
    }
}

impl Shell {
    /// One setting: its name and hint, and its control on the right.
    /// `category` names where a search result lives.
    pub(crate) fn setting_row(
        &self,
        item: &'static Item,
        category: Option<&'static str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let changed =
            !matches!(item.control, Control::Action(_)) && self.settings.pref_changed(item);
        let name = div()
            .flex()
            .items_center()
            .gap(zpx(space::S8))
            .child(div().text_color(token::text()).child(item.label))
            .when(changed, |name| {
                name.child(div().size(zpx(6.)).rounded_full().bg(Tone::Accent.solid()))
                    .child(
                        div()
                            .id(id(item.key, "reset"))
                            .px(zpx(space::S6))
                            .rounded(zpx(radius::XS))
                            .cursor_pointer()
                            .text_size(zpx(size::META))
                            .text_color(token::text_muted())
                            .hover(|reset| reset.bg(token::raised()).text_color(token::text()))
                            .child("Reset")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.change_pref(item, None, window, cx);
                            })),
                    )
            })
            .when_some(category, |name, category| {
                name.child(
                    div()
                        .ml_auto()
                        .text_size(zpx(size::META))
                        .text_color(Tone::Accent.solid())
                        .child(category),
                )
            });
        band()
            .py(zpx(space::S12))
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(zpx(space::S24))
                    .child(div().flex_1().min_w_0().child(name).when(
                        !item.hint.is_empty(),
                        |text| {
                            text.child(
                                div()
                                    .mt(zpx(space::S2))
                                    .text_size(zpx(size::META))
                                    .text_color(token::text_muted())
                                    .child(item.hint),
                            )
                        },
                    ))
                    .child(div().flex_none().child(self.control(item, cx))),
            )
            .into_any_element()
    }

    fn control(&self, item: &'static Item, cx: &mut Context<Self>) -> AnyElement {
        let value = self.settings.pref(item);
        match item.control {
            Control::Toggle => toggle(item, value.as_bool().unwrap_or(false), cx),
            Control::Choice(options) => choice(item, value.as_str().unwrap_or(""), options, cx),
            Control::Select(_) => self.select(item, value.as_str().unwrap_or(""), cx),
            Control::Slider(range) => slider(item, value.as_f64().unwrap_or(0.) as f32, range, cx),
            Control::Stepper(range) => {
                stepper(item, value.as_f64().unwrap_or(0.) as f32, range, cx)
            }
            Control::Text { placeholder } => {
                self.setting_text(item, value.as_str().unwrap_or(""), placeholder, cx)
            }
            Control::Swatches(colors) => swatches(item, value.as_str().unwrap_or(""), colors, cx),
            Control::Shortcut => self.shortcut(item, value.as_str().unwrap_or(""), cx),
            Control::Action(label) => self.action(item, label, cx),
        }
    }

    fn select(&self, item: &'static Item, value: &str, cx: &mut Context<Self>) -> AnyElement {
        let Control::Select(options) = item.control else {
            return div().into_any_element();
        };
        let open = self.settings_ui.open_select == Some(item.key);
        let combo = options.len() >= COMBO_FROM;
        let typing = self
            .settings_ui
            .editing
            .as_ref()
            .filter(|editing| open && combo && editing.key == item.key)
            .map(|editing| editing.input.clone());
        let query = typing.as_ref().map(|input| input.read(cx).text());
        let current = value.to_owned();
        let trigger = field(id(item.key, "select"), open)
            .min_w(zpx(200.))
            .cursor_pointer()
            .child(match &typing {
                Some(input) => div()
                    .id(id(item.key, "filter"))
                    .flex_1()
                    // Clicks in the filter place the caret; they don't close the list.
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(Input::new(input).h(zpx(28.)).w(zpx(150.)))
                    .into_any_element(),
                None => div()
                    .flex_1()
                    .truncate()
                    .child(current.clone())
                    .into_any_element(),
            })
            .child(glyph(
                if open {
                    icon::CHEVRON_UP
                } else {
                    icon::CHEVRON_DOWN
                },
                size::ICON_SMALL,
                token::text_muted(),
            ))
            .on_click(cx.listener(move |this, _, window, cx| {
                let ui = &mut this.settings_ui;
                let opening = ui.open_select != Some(item.key);
                ui.open_select = opening.then_some(item.key);
                ui.editing = None;
                if opening && combo {
                    let shown = current.clone().into();
                    this.edit_setting(item.key, "", shown, window, cx);
                }
                cx.notify();
            }));
        div()
            .relative()
            .child(trigger)
            .when(open, |wrap| {
                let popup = self.select_popup(item, options, query.as_deref(), cx);
                let below = dropdown(34., space::S4, true, popup);
                wrap.child(deferred(below).with_priority(DIALOG_POPUP))
            })
            .into_any_element()
    }

    fn select_popup(
        &self,
        item: &'static Item,
        options: &'static [&'static str],
        query: Option<&str>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let current = self.settings.pref(item);
        let shown = matches(options, query.unwrap_or_default());
        menu(id(item.key, "menu"), POPUP_WIDTH)
            .max_h(zpx(size::ROW * POPUP_ROWS))
            .overflow_y_scroll()
            .when(shown.is_empty(), |popup| {
                popup.child(meta("No match").px(zpx(space::S10)))
            })
            .children(shown.into_iter().map(|option| {
                let chosen = current.as_str() == Some(option);
                menu_option(id(item.key, option), option, chosen).on_click(cx.listener(
                    move |this, _, window, cx| this.pick_option(item, option, window, cx),
                ))
            }))
    }

    pub(crate) fn pick_option(
        &mut self,
        item: &'static Item,
        option: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings_ui.open_select = None;
        self.settings_ui.editing = None;
        self.change_pref(item, Some(option.into()), window, cx);
    }

    pub(crate) fn pick_first_match(
        &mut self,
        key: &str,
        query: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(item) = catalog::item(key) else {
            return;
        };
        let Control::Select(options) = item.control else {
            return;
        };
        if let Some(first) = matches(options, query).first() {
            self.pick_option(item, first, window, cx);
        }
    }

    fn setting_text(
        &self,
        item: &'static Item,
        value: &str,
        placeholder: &'static str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Some(editing) = self
            .settings_ui
            .editing
            .as_ref()
            .filter(|editing| editing.key == item.key)
        {
            return Input::new(&editing.input)
                .mono()
                .w(zpx(240.))
                .h(zpx(34.))
                .rounded(zpx(radius::MD))
                .bg(token::raised())
                .text_size(zpx(size::META))
                .into_any_element();
        }
        let (text, tint) = if value.is_empty() {
            (placeholder.to_owned(), token::text_faint())
        } else {
            (value.to_owned(), token::text())
        };
        let start = value.to_owned();
        field(id(item.key, "text"), false)
            .w(zpx(240.))
            .cursor_text()
            .font_family(theme::MONO)
            .text_size(zpx(size::META))
            .child(div().min_w_0().truncate().text_color(tint).child(text))
            .on_click(cx.listener(move |this, _, window, cx| {
                let ui = &mut this.settings_ui;
                ui.open_select = None;
                ui.recording = None;
                this.edit_setting(item.key, &start, placeholder.into(), window, cx);
            }))
            .into_any_element()
    }

    fn shortcut(&self, item: &'static Item, value: &str, cx: &mut Context<Self>) -> AnyElement {
        let recording = self.settings_ui.recording == Some(item.key);
        outlined(theme::radius::SM, theme::token::raised())
            .id(id(item.key, "keys"))
            .h(zpx(30.))
            .px(zpx(space::S10))
            .flex()
            .items_center()
            .border_b(px(2.))
            .when(recording, |keys| keys.border_color(token::focus()))
            .cursor_pointer()
            .font_family(theme::MONO)
            .text_size(zpx(size::META))
            .text_color(if recording {
                Tone::Accent.solid()
            } else {
                token::text()
            })
            .hover(|keys| keys.border_color(token::focus()))
            .child(if recording {
                "Press keys…".to_owned()
            } else {
                value.to_owned()
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                let ui = &mut this.settings_ui;
                ui.recording = (ui.recording != Some(item.key)).then_some(item.key);
                ui.editing = None;
                cx.notify();
            }))
            .into_any_element()
    }

    fn action(
        &self,
        item: &'static Item,
        label: &'static str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let note = (self.settings_ui.note.as_ref())
            .filter(|(key, ..)| *key == item.key)
            .map(|(_, text, url)| {
                let note = div()
                    .id(id(item.key, "note"))
                    .max_w(zpx(320.))
                    .text_size(zpx(size::META))
                    .text_color(token::text_muted())
                    .child(text.clone());
                match url.clone() {
                    Some(url) => note
                        .cursor_pointer()
                        .text_color(Tone::Accent.solid())
                        .hover(|note| note.underline())
                        .on_click(cx.listener(move |_, _, _, cx| cx.open_url(&url))),
                    None => note,
                }
            });
        let button = outlined_button(id(item.key, "action"))
            .h(zpx(32.))
            .px(zpx(space::S14))
            .child(label)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.run_settings_action(item.key, window, cx)
            }));
        div()
            .flex()
            .items_center()
            .gap(zpx(space::S10))
            .children(note)
            .child(button)
            .into_any_element()
    }

    /// What each settings button does.
    fn run_settings_action(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        match key {
            "advanced.open_file" => self.open_settings_file(cx),
            "colors.import_ghostty" => {
                self.import_scheme("colors.import_ghostty", Format::Ghostty, window, cx)
            }
            "colors.import_yaml" => {
                self.import_scheme("colors.import_yaml", Format::Yaml, window, cx)
            }
            "about.version" => self.check_updates_now("about.version", cx),
            "about.licenses" => match super::licenses::write() {
                Ok(path) => {
                    self.close_dialog(window, cx);
                    self.open_file(&path, None, None, None, window, cx);
                }
                Err(error) => self.error = Some(format!("Licenses not opened: {error:#}")),
            },
            "advanced.reveal" => {
                if let Some(folder) =
                    crate::desktop::settings::path().and_then(|path| path.parent().map(Into::into))
                {
                    let folder: std::path::PathBuf = folder;
                    cx.reveal_path(&folder);
                }
            }
            "advanced.reset_all" => {
                self.settings.reset_prefs();
                self.apply_sizes(window, cx);
                self.apply_look(window, cx);
                self.apply_scheme(window, cx);
                crate::desktop::terminal::input::set_keys(&self.settings, cx);
                self.restyle_files(window, cx);
                crate::desktop::logger::set_level(&self.settings.text("advanced.log_level"));
                self.save_settings();
            }
            "advanced.clear_cache" => {
                crate::desktop::ui::components::clear_glyph_cache();
                crate::desktop::workspace::clear_cache();
                limora_git::status::clear_cache();
                self.run_find(cx);
                self.refresh(cx);
            }
            _ => {}
        }
        cx.notify();
    }

    /// Sample terminal text in the chosen font, size, weight and spacing.
    pub(crate) fn terminal_preview(&self) -> impl IntoElement {
        let text = self.settings.terminal_font();
        let font_size = text.size;
        let weight = FontWeight(text.weight);
        let bold = FontWeight(text.bold);
        let cursor = Some(text.cursor);
        let span = |text: &'static str, tint: Hsla| div().text_color(tint).child(text);
        let text_line = |parts: Vec<Div>| div().flex().gap(px(font_size * 0.6)).children(parts);
        let cursor = match cursor.as_deref() {
            Some("bar") => div().w(px(2.)).h(px(font_size * 1.1)),
            Some("underline") => div().w(px(font_size * 0.6)).h(px(2.)).mt(px(font_size)),
            _ => div().w(px(font_size * 0.6)).h(px(font_size * 1.1)),
        }
        .bg(token::text());
        band()
            .bg(token::chrome())
            .py(zpx(space::S14))
            .font_family(SharedString::from(text.family))
            .text_size(px(font_size))
            .font_weight(weight)
            .line_height(px(text.line_height))
            .flex()
            .flex_col()
            .child(text_line(vec![
                span("limora", Tone::Accent.solid()),
                span("on", token::text_muted()),
                span("main", Tone::Ok.solid()),
                span("~12 ?3 +204 -37", token::text_muted()),
            ]))
            .child(text_line(vec![
                span("$ cargo build --release", token::text()).font_weight(bold),
            ]))
            .child(text_line(vec![
                span("   Compiling limora v0.1.0", token::text()),
                span("ok", Tone::Ok.solid()),
                span("-> != === => 0O 1lI {}", token::text_secondary()),
            ]))
            .child(text_line(vec![
                span("bold", token::text()).font_weight(bold),
                span("regular", token::text()),
                span("dim", token::text_muted()),
                span("日本語 ✓ ✗", token::text()),
            ]))
            .child(text_line(vec![span("❯", Tone::Accent.solid()), cursor]))
    }

    /// Cards for each terminal colour scheme, for the mode Editing names.
    pub(crate) fn scheme_picker(&self, _group: usize, cx: &mut Context<Self>) -> impl IntoElement {
        let slot = match self.settings.text("colors.editing").as_str() {
            "light" => &catalog::SCHEME_LIGHT,
            _ => &catalog::SCHEME,
        };
        let current = self.settings.pref(slot);
        band()
            .py(zpx(theme::space::S16))
            .flex()
            .flex_wrap()
            .gap(zpx(space::S12))
            .children(
                SCHEMES
                    .iter()
                    .map(|scheme| scheme.card)
                    .chain(self.imported.iter().map(Scheme::card))
                    .map(|(name, background, foreground, accent)| {
                        let chosen = current.as_str() == Some(name);
                        let name = SharedString::from(name.to_owned());
                        div()
                            .id(id("scheme", &name))
                            .w(zpx(160.))
                            .overflow_hidden()
                            .rounded(zpx(radius::MD))
                            .border_2()
                            .border_color(if chosen {
                                Tone::Accent.solid()
                            } else {
                                token::border()
                            })
                            .cursor_pointer()
                            .hover(|card| card.border_color(token::text_muted()))
                            .child(
                                div()
                                    .bg(rgb(background))
                                    .px(zpx(space::S10))
                                    .py(zpx(space::S8))
                                    .font_family(theme::MONO)
                                    .text_size(zpx(size::LABEL))
                                    .child(div().text_color(rgb(foreground)).child("$ ls"))
                                    .child(
                                        div()
                                            .flex()
                                            .gap(zpx(space::S8))
                                            .child(div().text_color(rgb(accent)).child("src/"))
                                            .child(
                                                div().text_color(rgb(foreground)).child("README"),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .px(zpx(space::S10))
                                    .py(zpx(space::S6))
                                    .bg(token::raised())
                                    .text_size(zpx(size::META))
                                    .child(name.clone()),
                            )
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let name = name.to_string().into();
                                this.change_pref(slot, Some(name), window, cx);
                            }))
                    }),
            )
    }
}

/// A bordered field that lights up while it is in use.
fn field(id: SharedString, active: bool) -> Stateful<Div> {
    outlined(theme::radius::MD, theme::token::raised())
        .id(id)
        .h(zpx(34.))
        .px(zpx(space::S10))
        .flex()
        .items_center()
        .gap(zpx(space::S8))
        .when(active, |field| field.border_color(token::focus()))
}

fn matches(options: &'static [&'static str], query: &str) -> Vec<&'static str> {
    let needle = query.trim().to_lowercase();
    let lowered = |option: &str| option.to_lowercase();
    let (first, rest): (Vec<_>, Vec<_>) = options
        .iter()
        .copied()
        .filter(|option| needle.is_empty() || lowered(option).contains(&needle))
        .partition(|option| lowered(option).starts_with(&needle));
    first.into_iter().chain(rest).collect()
}

pub(super) fn band() -> Div {
    div()
        .border_t(line())
        .border_color(token::border())
        .px(zpx(20.))
}

pub(crate) fn toggle(item: &'static Item, on: bool, cx: &mut Context<Shell>) -> AnyElement {
    switch(
        id(item.key, "toggle"),
        on,
        cx.listener(move |this, _, window, cx| {
            this.change_pref(item, Some((!on).into()), window, cx);
        }),
    )
    .into_any_element()
}

pub(crate) fn choice(
    item: &'static Item,
    value: &str,
    options: &'static [(&'static str, &'static str)],
    cx: &mut Context<Shell>,
) -> AnyElement {
    segmented()
        .children(options.iter().map(|&(saved, label)| {
            pill(id(item.key, saved), label, value == saved).on_click(cx.listener(
                move |this, _, window, cx| this.change_pref(item, Some(saved.into()), window, cx),
            ))
        }))
        .into_any_element()
}

fn slider(item: &'static Item, value: f32, range: Range, cx: &mut Context<Shell>) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(zpx(space::S12))
        .child(track(
            id(item.key, "slider"),
            value,
            steps(&range),
            cx.listener(move |this, value: &f32, window, cx| {
                this.change_pref(item, Some((*value).into()), window, cx);
            }),
        ))
        .child(value_chip(shown(value, &range)))
        .into_any_element()
}

fn stepper(item: &'static Item, value: f32, range: Range, cx: &mut Context<Shell>) -> AnyElement {
    let button = |part: &'static str, label: &'static str, by: f32, cx: &mut Context<Shell>| {
        outlined_button(id(item.key, part))
            .size(zpx(30.))
            .justify_center()
            .child(label)
            .on_click(cx.listener(move |this, _, window, cx| {
                let next = steps(&range).snap(value + by * range.step);
                this.change_pref(item, Some(next.into()), window, cx);
            }))
    };
    div()
        .flex()
        .items_center()
        .gap(zpx(space::S6))
        .child(button("less", "−", -1., cx))
        .child(value_chip(shown(value, &range)))
        .child(button("more", "+", 1., cx))
        .into_any_element()
}

fn swatches(
    item: &'static Item,
    value: &str,
    colors: &'static [u32],
    cx: &mut Context<Shell>,
) -> AnyElement {
    div()
        .flex()
        .gap(zpx(space::S8))
        .children(colors.iter().map(|&accent| {
            let saved = format!("#{accent:06x}");
            let chosen = value.eq_ignore_ascii_case(&saved);
            div()
                .id(id(item.key, &saved))
                .size(zpx(24.))
                .rounded_full()
                .bg(hue(accent))
                .border_2()
                .border_color(if chosen {
                    token::text()
                } else {
                    Hsla::transparent_black()
                })
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.change_pref(item, Some(saved.clone().into()), window, cx);
                }))
        }))
        .into_any_element()
}

fn value_chip(text: String) -> impl IntoElement {
    outlined(theme::radius::SM, theme::token::raised())
        .w(zpx(76.))
        .h(zpx(26.))
        .px(zpx(space::S8))
        .flex()
        .items_center()
        .justify_center()
        .font_family(theme::MONO)
        .text_size(zpx(size::META))
        .child(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    const RANGE: Range = Range {
        min: 1.,
        max: 2.,
        step: 0.05,
        unit: "×",
    };

    #[test]
    fn numbers_show_the_decimals_their_step_needs() {
        assert_eq!(shown(1.3, &RANGE), "1.30×");
        let pixels = Range {
            min: 0.,
            max: 24.,
            step: 1.,
            unit: "px",
        };
        assert_eq!(shown(8., &pixels), "8 px");
        let half = Range {
            min: 12.,
            max: 22.,
            step: 0.5,
            unit: "px",
        };
        assert_eq!(shown(17.5, &half), "17.5 px");
    }

    #[test]
    fn a_combo_lists_prefix_matches_first_and_all_with_no_query() {
        const NAMES: &[&str] = &["Claude Code", "Codex", "OpenCode", "Qwen Code"];
        assert_eq!(matches(NAMES, ""), NAMES);
        assert_eq!(
            matches(NAMES, " COD "),
            ["Codex", "Claude Code", "OpenCode", "Qwen Code"]
        );
        assert!(matches(NAMES, "zzz").is_empty());
    }
}
