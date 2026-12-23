//! The theme gallery: a card per theme, each a small window painted with it.
use super::{controls::band, themes};
use crate::desktop::{
    shell::Shell,
    ui::{
        components::{glyph, icon_button, meta, outlined_button, zpx},
        theme::{
            Slot, Theme, icon,
            library::{Library, built_in},
            radius, size, space,
            token::{self, Tone},
        },
    },
};
use gpui::{
    AnyElement, Context, Div, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, rgb,
};
use std::path::{Path, PathBuf};

const CARD: f32 = 160.;
const PREVIEW: f32 = 84.;
/// Three rows, until every theme is asked for.
const FIRST: usize = 12;

/// A theme on a card, with its file if the user can edit it.
#[derive(Clone, Copy)]
pub(super) struct Shown<'a> {
    theme: &'a Theme,
    file: Option<&'a Path>,
}

fn own(library: &Library) -> impl Iterator<Item = Shown<'_>> {
    library.custom.iter().map(|custom| Shown {
        theme: &custom.theme,
        file: custom.file.as_deref(),
    })
}

fn bundled(light: bool) -> Vec<Shown<'static>> {
    built_in()
        .iter()
        .filter(|theme| theme.light == light)
        .map(|theme| Shown { theme, file: None })
        .collect()
}

/// The first few themes for a mode, the picked one always among them.
fn first<'a>(library: &'a Library, light: bool, picked: &str) -> Vec<Shown<'a>> {
    let is_picked = |shown: &Shown| shown.theme.name == picked;
    let mut few: Vec<Shown> = own(library).chain(bundled(light)).take(FIRST).collect();
    if !few.iter().any(is_picked)
        && let Some(shown) = own(library)
            .chain(bundled(light))
            .chain(bundled(!light))
            .find(is_picked)
    {
        few.truncate(FIRST - 1);
        few.push(shown);
    }
    few
}

/// The themes whose name, author or mode has every word.
pub(super) fn search<'a>(library: &'a Library, query: &str) -> Vec<Shown<'a>> {
    let query = plain(query);
    let words: Vec<&str> = query.split_whitespace().collect();
    if words.is_empty() {
        return Vec::new();
    }
    own(library)
        .chain(bundled(false))
        .chain(bundled(true))
        .filter(|shown| {
            let Theme { name, author, .. } = shown.theme;
            let mode = if shown.theme.light { "light" } else { "dark" };
            let text = plain(&format!("{name} {author} {mode} theme"));
            words.iter().all(|word| text.contains(word))
        })
        .collect()
}

/// Lower case without accents, so “rose” finds “Rosé”.
fn plain(text: &str) -> String {
    text.to_lowercase()
        .chars()
        .map(|char| match char {
            'à'..='å' => 'a',
            'ç' => 'c',
            'è'..='ë' => 'e',
            'ì'..='ï' => 'i',
            'ñ' => 'n',
            'ò'..='ö' | 'ø' => 'o',
            'ù'..='ü' => 'u',
            'ý' | 'ÿ' => 'y',
            _ => char,
        })
        .collect()
}

impl Shell {
    /// The themes for the mode Editing names: the user's own first, then
    /// those made for that mode.
    pub(super) fn theme_picker(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let light = self.editing_light();
        let library = &self.themes.library;
        let picked = self.settings.pref(themes::slot(light));
        let picked = picked.as_str().unwrap_or_default();
        let lost = library.find(picked).is_none().then(|| {
            let shown = themes::chosen(&self.settings, library, light).name;
            band()
                .py(zpx(space::S10))
                .text_size(zpx(size::META))
                .text_color(Tone::Warn.solid())
                .child(format!("“{picked}” is not here now. Showing {shown}."))
        });
        let all = self.settings_ui.all_themes;
        let more = div().px(zpx(20.)).pb(zpx(space::S16)).flex().child(
            outlined_button("all-themes")
                .h(zpx(32.))
                .px(zpx(space::S14))
                .child(if all {
                    "Show fewer".to_owned()
                } else {
                    let count = library.custom.len() + built_in().len();
                    format!("Show all {count} themes")
                })
                .on_click(cx.listener(|this, _, _, cx| {
                    let ui = &mut this.settings_ui;
                    ui.all_themes = !ui.all_themes;
                    cx.notify();
                })),
        );
        let list = div().flex().flex_col().children(lost);
        if !all {
            let few = first(library, light, picked);
            return list.child(self.theme_cards(None, &few, cx)).child(more);
        }
        let mine: Vec<Shown> = own(library).collect();
        let (first, second) = if light {
            ("Light", "Dark")
        } else {
            ("Dark", "Light")
        };
        list.when(!mine.is_empty(), |list| {
            list.child(self.theme_cards(Some("Yours"), &mine, cx))
        })
        .child(self.theme_cards(Some(first), &bundled(light), cx))
        .child(self.theme_cards(Some(second), &bundled(!light), cx))
        .child(more)
    }

    /// Cards under a title. A click paints with that theme.
    pub(super) fn theme_cards(
        &self,
        title: Option<&'static str>,
        shown: &[Shown],
        cx: &mut Context<Self>,
    ) -> Div {
        let current = self.settings.pref(themes::slot(self.editing_light()));
        band()
            .py(zpx(space::S14))
            .flex()
            .flex_col()
            .gap(zpx(space::S10))
            .children(title.map(|title| meta(title).text_color(token::text_muted())))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(zpx(space::S12))
                    .children(shown.iter().map(|shown| {
                        let chosen = current.as_str() == Some(shown.theme.name.as_str());
                        self.theme_card(shown, chosen, cx)
                    })),
            )
    }

    fn theme_card(&self, shown: &Shown, chosen: bool, cx: &mut Context<Self>) -> AnyElement {
        let theme = shown.theme;
        let name = SharedString::from(theme.name.clone());
        let pencil = shown.file.map(|file| {
            let file = file.to_owned();
            icon_button(
                SharedString::from(format!("theme-edit-{name}")),
                icon::PENCIL,
            )
            .compact()
            .tooltip("Edit the theme file")
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.open_theme(&file, window, cx);
            }))
        });
        let label = div()
            .h(zpx(32.))
            .pl(zpx(space::S10))
            .pr(zpx(space::S6))
            .flex()
            .items_center()
            .gap(zpx(space::S4))
            .bg(token::raised())
            .text_size(zpx(size::LABEL))
            .text_color(token::text())
            .when(chosen, |label| label.font_weight(FontWeight::MEDIUM))
            .child(div().flex_1().min_w_0().truncate().child(name.clone()))
            .children(pencil)
            .when(chosen, |label| {
                label.child(glyph(icon::CHECK, size::ICON_SMALL, Tone::Accent.solid()))
            });
        div()
            .id(SharedString::from(format!("theme-{name}")))
            .w(zpx(CARD))
            .flex_none()
            .overflow_hidden()
            .rounded(zpx(radius::MD))
            .border_2()
            .border_color(if chosen {
                Tone::Accent.solid()
            } else {
                token::border()
            })
            .cursor_pointer()
            .when(!chosen, |card| {
                card.hover(|card| card.border_color(token::text_muted()))
            })
            .child(preview(theme))
            .child(label)
            .on_click(cx.listener(move |this, _, window, cx| {
                let slot = themes::slot(this.editing_light());
                this.change_pref(slot, Some(name.to_string().into()), window, cx);
            }))
            .into_any_element()
    }

    /// The theme files that did not load. A click opens one.
    pub(super) fn theme_problems(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let problems = self.themes.library.problems.iter().enumerate();
        problems
            .map(|(index, problem)| {
                let file: PathBuf = problem.file.clone();
                let name = file.file_name().unwrap_or_default().to_string_lossy();
                band()
                    .id(("theme-problem", index))
                    .py(zpx(space::S10))
                    .cursor_pointer()
                    .hover(|row| row.bg(token::raised()))
                    .child(div().text_color(token::text()).child(name.into_owned()))
                    .child(
                        div()
                            .text_size(zpx(size::META))
                            .text_color(Tone::Danger.solid())
                            .child(problem.error.clone()),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_theme(&file, window, cx);
                    }))
                    .into_any_element()
            })
            .collect()
    }
}

/// A small window in the theme's colours: the sidebar, code, and the
/// terminal's palette.
fn preview(theme: &Theme) -> Div {
    let bar = |width: f32, color: u32| {
        div()
            .w(zpx(width))
            .h(zpx(4.))
            .flex_none()
            .rounded_full()
            .bg(rgb(color))
    };
    let of = |slot| theme.get(slot);
    let line = |bars: &[(f32, Slot)]| {
        div()
            .flex()
            .gap(zpx(space::S4))
            .children(bars.iter().map(|(width, slot)| bar(*width, of(*slot))))
    };
    let sidebar = div()
        .w(zpx(42.))
        .h_full()
        .flex_none()
        .bg(rgb(of(Slot::Chrome)))
        .border_r_1()
        .border_color(rgb(of(Slot::Border)))
        .p(zpx(space::S8))
        .flex()
        .flex_col()
        .gap(zpx(space::S6))
        .child(bar(22., of(Slot::Accent)))
        .child(bar(26., of(Slot::Text)))
        .child(bar(18., of(Slot::Muted)))
        .child(bar(24., of(Slot::Muted)))
        .child(bar(14., of(Slot::Faint)));
    let ansi = &theme.terminal.ansi;
    let dots = div()
        .mt_auto()
        .flex()
        .gap(zpx(space::S4))
        .children(ansi[1..7].iter().map(|color| {
            div()
                .size(zpx(8.))
                .flex_none()
                .rounded_full()
                .bg(rgb(*color))
        }));
    let code = div()
        .flex_1()
        .h_full()
        .bg(rgb(theme.terminal.background))
        .p(zpx(space::S8))
        .flex()
        .flex_col()
        .gap(zpx(space::S6))
        .child(line(&[
            (14., Slot::Keyword),
            (26., Slot::Function),
            (16., Slot::Text),
        ]))
        .child(line(&[
            (10., Slot::Text),
            (30., Slot::Str),
            (12., Slot::Number),
        ]))
        .child(line(&[(22., Slot::TypeName), (18., Slot::Constant)]))
        .child(line(&[(44., Slot::Comment)]))
        .child(dots);
    div().h(zpx(PREVIEW)).flex().child(sidebar).child(code)
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn the_picked_theme_is_always_among_the_first() {
        let library = Library::default();
        for picked in ["Limora Dark", "Vesper", "Paper"] {
            let few = first(&library, false, picked);
            assert_eq!(few.len(), FIRST);
            let picked = few.iter().filter(|shown| shown.theme.name == picked);
            assert_eq!(picked.count(), 1);
        }
        assert_eq!(first(&library, false, "Gone").len(), FIRST);
    }

    #[test]
    fn themes_are_found_by_name_author_and_mode() {
        let library = Library::default();
        let names = |query| -> Vec<&str> {
            let found = search(&library, query);
            found
                .iter()
                .map(|shown| shown.theme.name.as_str())
                .collect()
        };
        assert_eq!(names("tokyo NIGHT")[0], "Tokyo Night");
        assert_eq!(names("sven GREB")[0], "Nord");
        assert!(names("catppuccin dark").contains(&"Catppuccin Mocha"));
        assert!(!names("catppuccin dark").contains(&"Catppuccin Latte"));
        assert!(names("rose pine").contains(&"Rosé Pine"));
        assert_eq!(names("rosé"), names("rose"));
        assert!(names("").is_empty());
        assert!(names("zzz").is_empty());
    }
}
