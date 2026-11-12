//! The settings window's rows and the control each kind of setting uses.
use super::Shell;
use crate::desktop::{
    components::{SNAPPY, glyph, line, mix, zpx},
    settings_catalog::{self as catalog, Control, Item, Range, SCHEMES},
    theme::{self, color, icon, size},
};
use gpui::{
    AnimationExt, AnyElement, AppContext, Bounds, Context, Div, FontWeight, Hsla,
    InteractiveElement, IntoElement, ParentElement, Pixels, Point, SharedString, SpringAnimation,
    Stateful, StatefulInteractiveElement, Styled, Window, canvas, div, prelude::FluentBuilder, px,
    relative,
};
use std::{cell::Cell, rc::Rc};

const SLIDER: f32 = 180.;
const KNOB: f32 = 14.;

/// What a slider's track is being dragged by.
#[derive(Clone, Copy)]
pub(super) struct DraggedSlider(&'static str);

impl gpui::Render for DraggedSlider {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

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

/// `value` snapped to the range's step and kept inside it.
fn snap(value: f32, range: &Range) -> f32 {
    let steps = ((value - range.min) / range.step).round();
    (range.min + steps * range.step).clamp(range.min, range.max)
}

/// The number on a slider track under `x`.
fn at(x: Pixels, bounds: Bounds<Pixels>, range: &Range) -> f32 {
    let width = f32::from(bounds.size.width).max(1.);
    let ratio = (f32::from(x - bounds.left()) / width).clamp(0., 1.);
    snap(range.min + ratio * (range.max - range.min), range)
}

impl Shell {
    /// One setting: its name and hint, and its control on the right.
    /// `category` names where a search result lives.
    pub(super) fn setting_row(
        &self,
        item: &'static Item,
        category: Option<&'static str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let changed =
            !matches!(item.control, Control::Action(_)) && self.settings.pref_changed(item);
        let open = self.settings_ui.open_select == Some(item.key);
        let name = div()
            .flex()
            .items_center()
            .gap(zpx(8.))
            .child(div().text_color(color(theme::TEXT)).child(item.label))
            .when(changed, |name| {
                name.child(div().size(zpx(6.)).rounded_full().bg(color(theme::ACCENT)))
                    .child(
                        div()
                            .id(id(item.key, "reset"))
                            .px(zpx(6.))
                            .rounded(zpx(4.))
                            .cursor_pointer()
                            .text_size(zpx(size::META))
                            .text_color(color(theme::MUTED))
                            .hover(|reset| {
                                reset
                                    .bg(color(theme::RAISED))
                                    .text_color(color(theme::TEXT))
                            })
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
                        .text_color(color(theme::ACCENT))
                        .child(category),
                )
            });
        div()
            .border_t(line())
            .border_color(color(theme::BORDER))
            .px(zpx(20.))
            .py(zpx(12.))
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(zpx(24.))
                    .child(div().flex_1().min_w_0().child(name).when(
                        !item.hint.is_empty(),
                        |text| {
                            text.child(
                                div()
                                    .mt(zpx(2.))
                                    .text_size(zpx(size::META))
                                    .text_color(color(theme::MUTED))
                                    .child(item.hint),
                            )
                        },
                    ))
                    .child(div().flex_none().child(self.control(item, cx))),
            )
            .when(open, |row| {
                if let Control::Select(options) = item.control {
                    row.child(self.select_options(item, options, cx))
                } else {
                    row
                }
            })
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
        let open = self.settings_ui.open_select == Some(item.key);
        field(id(item.key, "select"), open)
            .min_w(zpx(200.))
            .cursor_pointer()
            .child(div().flex_1().truncate().child(value.to_owned()))
            .child(glyph(
                if open {
                    icon::CHEVRON_UP
                } else {
                    icon::CHEVRON_DOWN
                },
                size::ICON_SMALL,
                color(theme::MUTED),
            ))
            .on_click(cx.listener(move |this, _, _, cx| {
                let ui = &mut this.settings_ui;
                ui.open_select = (ui.open_select != Some(item.key)).then_some(item.key);
                ui.editing = None;
                cx.notify();
            }))
            .into_any_element()
    }

    /// An open dropdown's choices, under its row.
    fn select_options(
        &self,
        item: &'static Item,
        options: &'static [&'static str],
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let current = self.settings.pref(item);
        div()
            .pt(zpx(10.))
            .flex()
            .flex_wrap()
            .justify_end()
            .gap(zpx(6.))
            .children(options.iter().map(|option| {
                let chosen = current.as_str() == Some(option);
                pill(id(item.key, option), option, chosen).on_click(cx.listener(
                    move |this, _, window, cx| {
                        this.settings_ui.open_select = None;
                        this.change_pref(item, Some((*option).into()), window, cx);
                    },
                ))
            }))
    }

    fn setting_text(
        &self,
        item: &'static Item,
        value: &str,
        placeholder: &'static str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let draft = self
            .settings_ui
            .editing
            .as_ref()
            .filter(|(key, _)| *key == item.key)
            .map(|(_, draft)| draft.clone());
        let editing = draft.is_some();
        let (text, tint) = match draft {
            Some(draft) => (draft, theme::TEXT),
            None if value.is_empty() => (placeholder.to_owned(), theme::FAINT),
            None => (value.to_owned(), theme::TEXT),
        };
        let start = value.to_owned();
        field(id(item.key, "text"), editing)
            .w(zpx(240.))
            .cursor_text()
            .font_family(theme::MONO)
            .text_size(zpx(size::META))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(color(tint))
                    .child(text),
            )
            .when(editing, |field| {
                field.child(
                    div()
                        .flex_none()
                        .w(px(1.5))
                        .h(zpx(16.))
                        .bg(color(theme::ACCENT)),
                )
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                let ui = &mut this.settings_ui;
                ui.editing = Some((item.key, start.clone()));
                ui.open_select = None;
                ui.recording = None;
                cx.notify();
            }))
            .into_any_element()
    }

    fn shortcut(&self, item: &'static Item, value: &str, cx: &mut Context<Self>) -> AnyElement {
        let recording = self.settings_ui.recording == Some(item.key);
        div()
            .id(id(item.key, "keys"))
            .h(zpx(30.))
            .px(zpx(10.))
            .flex()
            .items_center()
            .rounded(zpx(6.))
            .border(line())
            .border_b(px(2.))
            .border_color(color(if recording {
                theme::ACCENT
            } else {
                theme::BORDER
            }))
            .bg(color(theme::RAISED))
            .cursor_pointer()
            .font_family(theme::MONO)
            .text_size(zpx(size::META))
            .text_color(color(if recording {
                theme::ACCENT
            } else {
                theme::TEXT
            }))
            .hover(|keys| keys.border_color(color(theme::ACCENT)))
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
        div()
            .id(id(item.key, "action"))
            .h(zpx(32.))
            .px(zpx(14.))
            .flex()
            .items_center()
            .rounded(zpx(size::CONTROL_RADIUS))
            .border(line())
            .border_color(color(theme::BORDER))
            .bg(color(theme::RAISED))
            .cursor_pointer()
            .hover(|button| button.bg(color(theme::TEXT).opacity(0.08)))
            .child(label)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.run_settings_action(item.key, window, cx)
            }))
            .into_any_element()
    }

    /// The buttons that do something now; the rest arrive with their features.
    fn run_settings_action(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        match key {
            "advanced.open_file" => self.open_settings_file(cx),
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
                self.apply_look(window);
                self.restyle_files(window, cx);
                self.save_settings();
            }
            _ => {}
        }
        cx.notify();
    }

    /// Sample terminal text in the chosen font, size, weight and spacing.
    pub(super) fn terminal_preview(&self) -> impl IntoElement {
        let text = self.settings.terminal_font();
        let font_size = text.size;
        let weight = FontWeight(text.weight);
        let bold = FontWeight(text.bold);
        let cursor = Some(text.cursor);
        let span = |text: &'static str, tint: u32| div().text_color(color(tint)).child(text);
        let text_line = |parts: Vec<Div>| div().flex().gap(px(font_size * 0.6)).children(parts);
        let cursor = match cursor.as_deref() {
            Some("bar") => div().w(px(2.)).h(px(font_size * 1.1)),
            Some("underline") => div().w(px(font_size * 0.6)).h(px(2.)).mt(px(font_size)),
            _ => div().w(px(font_size * 0.6)).h(px(font_size * 1.1)),
        }
        .bg(color(theme::TEXT));
        div()
            .border_t(line())
            .border_color(color(theme::BORDER))
            .bg(color(theme::CHROME))
            .px(zpx(20.))
            .py(zpx(14.))
            .font_family(SharedString::from(text.family))
            .text_size(px(font_size))
            .font_weight(weight)
            .line_height(px(text.line_height))
            .flex()
            .flex_col()
            .child(text_line(vec![
                span("limora", theme::ACCENT),
                span("on", theme::MUTED),
                span("main", theme::OK),
                span("~12 ?3 +204 -37", theme::MUTED),
            ]))
            .child(text_line(vec![
                span("$ cargo build --release", theme::TEXT).font_weight(bold),
            ]))
            .child(text_line(vec![
                span("   Compiling limora v0.1.0", theme::TEXT),
                span("ok", theme::OK),
                span("-> != === => 0O 1lI {}", theme::SUBTLE),
            ]))
            .child(text_line(vec![
                span("bold", theme::TEXT).font_weight(bold),
                span("regular", theme::TEXT),
                span("dim", theme::MUTED),
                span("日本語 ✓ ✗", theme::TEXT),
            ]))
            .child(text_line(vec![span("❯", theme::ACCENT), cursor]))
    }

    /// Cards for each terminal colour scheme.
    pub(super) fn scheme_picker(&self, _group: usize, cx: &mut Context<Self>) -> impl IntoElement {
        let current = self.settings.pref(&catalog::SCHEME);
        div()
            .border_t(line())
            .border_color(color(theme::BORDER))
            .px(zpx(20.))
            .py(zpx(16.))
            .flex()
            .flex_wrap()
            .gap(zpx(12.))
            .children(
                SCHEMES
                    .iter()
                    .map(|&(name, background, foreground, accent)| {
                        let chosen = current.as_str() == Some(name);
                        div()
                            .id(id("scheme", name))
                            .w(zpx(160.))
                            .overflow_hidden()
                            .rounded(zpx(size::CONTROL_RADIUS))
                            .border_2()
                            .border_color(color(if chosen { theme::ACCENT } else { theme::BORDER }))
                            .cursor_pointer()
                            .hover(|card| card.border_color(color(theme::MUTED)))
                            .child(
                                div()
                                    .bg(color(background))
                                    .px(zpx(10.))
                                    .py(zpx(8.))
                                    .font_family(theme::MONO)
                                    .text_size(zpx(size::LABEL))
                                    .child(div().text_color(color(foreground)).child("$ ls"))
                                    .child(
                                        div()
                                            .flex()
                                            .gap(zpx(8.))
                                            .child(div().text_color(color(accent)).child("src/"))
                                            .child(
                                                div().text_color(color(foreground)).child("README"),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .px(zpx(10.))
                                    .py(zpx(6.))
                                    .bg(color(theme::RAISED))
                                    .text_size(zpx(size::META))
                                    .child(name),
                            )
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.change_pref(&catalog::SCHEME, Some(name.into()), window, cx);
                            }))
                    }),
            )
    }
}

/// A bordered field that lights up while it is in use.
fn field(id: SharedString, active: bool) -> Stateful<Div> {
    div()
        .id(id)
        .h(zpx(34.))
        .px(zpx(10.))
        .flex()
        .items_center()
        .gap(zpx(8.))
        .rounded(zpx(size::CONTROL_RADIUS))
        .bg(color(theme::RAISED))
        .border(line())
        .border_color(color(if active { theme::ACCENT } else { theme::BORDER }))
}

/// One choice of a segmented control or a dropdown.
fn pill(id: SharedString, label: &'static str, chosen: bool) -> Stateful<Div> {
    div()
        .id(id)
        .h(zpx(28.))
        .px(zpx(12.))
        .flex()
        .items_center()
        .rounded(zpx(size::CONTROL_RADIUS - 2.))
        .cursor_pointer()
        .text_color(color(if chosen { theme::TEXT } else { theme::MUTED }))
        .when(chosen, |pill| pill.bg(color(theme::RAISED)))
        .when(!chosen, |pill| {
            pill.hover(|pill| pill.text_color(color(theme::TEXT)))
        })
        .child(label)
}

pub(super) fn toggle(item: &'static Item, on: bool, cx: &mut Context<Shell>) -> AnyElement {
    let (off_fill, on_fill) = (color(theme::RAISED), color(theme::ACCENT));
    let (off_knob, on_knob) = (color(theme::MUTED), color(theme::APP));
    div()
        .id(id(item.key, "toggle"))
        .w(zpx(40.))
        .h(zpx(22.))
        .relative()
        .rounded_full()
        .cursor_pointer()
        .border(line())
        .border_color(color(theme::BORDER))
        .on_click(cx.listener(move |this, _, window, cx| {
            this.change_pref(item, Some((!on).into()), window, cx);
        }))
        .with_spring(
            id(item.key, "toggle-fill"),
            SpringAnimation::new(SNAPPY).to(on),
            move |track, phase| {
                let t = phase.0.clamp(0., 1.);
                track.bg(mix(off_fill, on_fill, t)).child(
                    div()
                        .absolute()
                        .top(zpx(2.))
                        .left(zpx(2. + 18. * phase.0))
                        .size(zpx(16.))
                        .rounded_full()
                        .bg(mix(off_knob, on_knob, t)),
                )
            },
        )
        .into_any_element()
}

pub(super) fn choice(
    item: &'static Item,
    value: &str,
    options: &'static [(&'static str, &'static str)],
    cx: &mut Context<Shell>,
) -> AnyElement {
    div()
        .p(zpx(2.))
        .flex()
        .gap(zpx(2.))
        .rounded(zpx(size::CONTROL_RADIUS))
        .bg(color(theme::CHROME))
        .border(line())
        .border_color(color(theme::BORDER))
        .children(options.iter().map(|&(saved, label)| {
            pill(id(item.key, saved), label, value == saved).on_click(cx.listener(
                move |this, _, window, cx| this.change_pref(item, Some(saved.into()), window, cx),
            ))
        }))
        .into_any_element()
}

fn slider(item: &'static Item, value: f32, range: Range, cx: &mut Context<Shell>) -> AnyElement {
    let ratio = ((value - range.min) / (range.max - range.min)).clamp(0., 1.);
    let bounds: Rc<Cell<Bounds<Pixels>>> = Rc::default();
    let measured = bounds.clone();
    div()
        .flex()
        .items_center()
        .gap(zpx(12.))
        .child(
            div()
                .id(id(item.key, "slider"))
                .relative()
                .w(zpx(SLIDER))
                .h(zpx(22.))
                .flex()
                .items_center()
                .cursor_pointer()
                .child(
                    canvas(move |area, _, _| measured.set(area), |_, _, _, _| {})
                        .absolute()
                        .inset_0(),
                )
                .child(
                    div()
                        .w_full()
                        .h(zpx(4.))
                        .rounded_full()
                        .bg(color(theme::RAISED))
                        .child(
                            div()
                                .h_full()
                                .w(relative(ratio))
                                .rounded_full()
                                .bg(color(theme::ACCENT)),
                        ),
                )
                .child(
                    div()
                        .absolute()
                        .top(zpx((22. - KNOB) / 2.))
                        .left(relative(ratio))
                        .ml(zpx(-KNOB / 2.))
                        .size(zpx(KNOB))
                        .rounded_full()
                        .bg(color(theme::TEXT))
                        .border_2()
                        .border_color(color(theme::ACCENT)),
                )
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                        let value = at(event.position.x, bounds.get(), &range);
                        this.change_pref(item, Some(value.into()), window, cx);
                    }),
                )
                .on_drag(
                    DraggedSlider(item.key),
                    |dragged, _: Point<Pixels>, _, cx| cx.new(|_| *dragged),
                )
                .on_drag_move(cx.listener(
                    move |this, event: &gpui::DragMoveEvent<DraggedSlider>, window, cx| {
                        if event.drag(cx).0 != item.key {
                            return;
                        }
                        let value = at(event.event.position.x, event.bounds, &range);
                        this.change_pref(item, Some(value.into()), window, cx);
                    },
                )),
        )
        .child(value_chip(shown(value, &range)))
        .into_any_element()
}

fn stepper(item: &'static Item, value: f32, range: Range, cx: &mut Context<Shell>) -> AnyElement {
    let button = |part: &'static str, label: &'static str, by: f32, cx: &mut Context<Shell>| {
        div()
            .id(id(item.key, part))
            .size(zpx(30.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(zpx(size::CONTROL_RADIUS))
            .border(line())
            .border_color(color(theme::BORDER))
            .bg(color(theme::RAISED))
            .cursor_pointer()
            .hover(|button| button.bg(color(theme::TEXT).opacity(0.08)))
            .child(label)
            .on_click(cx.listener(move |this, _, window, cx| {
                let next = snap(value + by * range.step, &range);
                this.change_pref(item, Some(next.into()), window, cx);
            }))
    };
    div()
        .flex()
        .items_center()
        .gap(zpx(6.))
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
        .gap(zpx(8.))
        .children(colors.iter().map(|&rgb| {
            let saved = format!("#{rgb:06x}");
            let chosen = value.eq_ignore_ascii_case(&saved);
            div()
                .id(id(item.key, &saved))
                .size(zpx(24.))
                .rounded_full()
                .bg(color(rgb))
                .border_2()
                .border_color(if chosen {
                    color(theme::TEXT)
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
    div()
        .w(zpx(76.))
        .h(zpx(26.))
        .px(zpx(8.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(zpx(6.))
        .bg(color(theme::RAISED))
        .border(line())
        .border_color(color(theme::BORDER))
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
    fn values_snap_to_the_step_and_stay_in_range() {
        assert!((snap(1.333, &RANGE) - 1.35).abs() < 1e-5);
        assert_eq!(snap(9., &RANGE), 2.);
        assert_eq!(snap(-3., &RANGE), 1.);
    }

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
}
