use super::{Block, CodeLine, Inline, Mark, Problem};
use crate::desktop::editor::{EditorOptions, EditorTheme, token_font};
use gpui::{
    AnyElement, Div, Font, FontStyle, FontWeight, Hsla, InteractiveElement, InteractiveText,
    IntoElement, ParentElement, Pixels, SharedString, Stateful, StatefulInteractiveElement, Styled,
    StyledText, TextRun, div, prelude::FluentBuilder as _, px,
};

const DESIGN_FONT_SIZE: f32 = 17.;
const TEXT_SCALE: f32 = 0.88;
const MIN_TEXT_SIZE: f32 = 11.;
const PROSE_LINE_HEIGHT: f32 = 1.5;
const CODE_LINE_HEIGHT: f32 = 1.45;

pub struct Look<'a> {
    theme: &'a EditorTheme,
    code_font: SharedString,
    font_size: f32,
}

impl<'a> Look<'a> {
    pub fn new(options: &'a EditorOptions) -> Self {
        Self {
            theme: &options.theme,
            code_font: options.font_family.clone().into(),
            font_size: options.font_size,
        }
    }

    pub fn space(&self, design_px: f32) -> Pixels {
        px(design_px * self.font_size / DESIGN_FONT_SIZE)
    }

    pub fn text_size(&self) -> Pixels {
        px((self.font_size * TEXT_SCALE).max(MIN_TEXT_SIZE))
    }

    pub fn frame(&self, id: &'static str) -> Stateful<Div> {
        let theme = self.theme;
        div()
            .id(id)
            .occlude()
            .flex()
            .flex_col()
            .bg(theme.popup)
            .border_1()
            .border_color(theme.popup_border)
            .rounded(self.space(10. * crate::desktop::ui::theme::look::corners()))
            .shadow_lg()
            .text_size(self.text_size())
            .font_family(theme.popup_font.clone())
            .text_color(theme.popup_text)
    }

    pub fn code_font(&self) -> SharedString {
        self.code_font.clone()
    }

    fn font(&self, mark: Mark) -> Font {
        let family = if mark.code {
            self.code_font.clone()
        } else {
            self.theme.popup_font.clone()
        };
        let mut font = gpui::font(family);
        if mark.bold {
            font.weight = FontWeight::SEMIBOLD;
        }
        if mark.italic {
            font.style = FontStyle::Italic;
        }
        font
    }

    fn prose(&self, inline: &Inline, color: Hsla, strong: bool) -> StyledText {
        let theme = self.theme;
        let runs = inline
            .marks
            .iter()
            .map(|(range, mark)| {
                let mark = Mark {
                    bold: mark.bold || strong,
                    ..*mark
                };
                let tint = if mark.link {
                    theme.link
                } else if mark.code || mark.bold {
                    theme.foreground
                } else {
                    color
                };
                TextRun {
                    background_color: mark.code.then_some(theme.code_background),
                    ..run(range.len(), self.font(mark), tint)
                }
            })
            .collect();
        StyledText::new(inline.text.clone()).with_runs(runs)
    }

    fn code_line(&self, line: &CodeLine) -> StyledText {
        let theme = self.theme;
        let font = self.font(Mark {
            code: true,
            ..Mark::default()
        });
        if line.text.is_empty() {
            return StyledText::new(" ").with_runs(vec![run(1, font, theme.foreground)]);
        }
        let mut runs = Vec::new();
        let mut at = 0;
        for (range, token) in &line.tokens {
            if range.start > at {
                runs.push(run(range.start - at, font.clone(), theme.foreground));
            }
            let start = range.start.max(at);
            if range.end > start {
                runs.push(run(
                    range.end - start,
                    token_font(&font, Some(*token)),
                    theme.token(*token),
                ));
                at = range.end;
            }
        }
        if at < line.text.len() {
            runs.push(run(line.text.len() - at, font, theme.foreground));
        }
        StyledText::new(line.text.clone()).with_runs(runs)
    }

    fn rule(&self) -> AnyElement {
        div()
            .flex_none()
            .h(px(1.))
            .bg(self.theme.popup_border)
            .into_any_element()
    }
}

fn run(len: usize, font: Font, color: Hsla) -> TextRun {
    TextRun {
        len,
        font,
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    }
}

pub fn panel(problems: &[Problem], docs: Option<&[Block]>, look: &Look) -> Stateful<Div> {
    look.frame("editor-hover")
        .min_w(look.space(220.))
        .max_w(look.space(580.))
        .max_h(look.space(420.))
        .overflow_y_scroll()
        .line_height(look.text_size() * PROSE_LINE_HEIGHT)
        .children(
            problems
                .iter()
                .enumerate()
                .map(|(index, found)| problem(index > 0, found, look)),
        )
        .when(!problems.is_empty() && docs.is_some(), |frame| {
            frame.child(look.rule())
        })
        .children(
            docs.map(|blocks| sections(blocks, look))
                .unwrap_or_default(),
        )
}

/// `text` with its web links opening on a click; `at` tells it from the others.
fn linked(at: usize, inline: &Inline, text: StyledText) -> AnyElement {
    let links = inline.links.iter();
    let (ranges, urls): (Vec<_>, Vec<_>) = links
        .filter(|(_, url)| url.starts_with("https://") || url.starts_with("http://"))
        .cloned()
        .unzip();
    if urls.is_empty() {
        return text.into_any_element();
    }
    InteractiveText::new(("prose", at), text)
        .on_click(ranges, move |link, _, cx| cx.open_url(&urls[link]))
        .into_any_element()
}

/// Blocks as running text on a page, without the hover's bands and padding.
/// Its parent needs an id, so links in two texts are not taken for one.
pub fn prose(blocks: &[Block], look: &Look) -> Div {
    let mut after_item = false;
    let parts: Vec<AnyElement> = blocks
        .iter()
        .enumerate()
        .map(|(at, block)| {
            let previous = std::mem::replace(&mut after_item, matches!(block, Block::Item { .. }));
            match block {
                Block::Code(lines) => div()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .px(look.space(12.))
                    .py(look.space(9.))
                    .rounded(look.space(8. * crate::desktop::ui::theme::look::corners()))
                    .bg(look.theme.code_background)
                    .line_height(look.text_size() * CODE_LINE_HEIGHT)
                    .children(lines.iter().map(|line| look.code_line(line)))
                    .into_any_element(),
                Block::Rule => look.rule(),
                Block::Heading(text) => div()
                    .child(linked(
                        at,
                        text,
                        look.prose(text, look.theme.foreground, true),
                    ))
                    .into_any_element(),
                Block::Paragraph(text) => div()
                    .child(linked(
                        at,
                        text,
                        look.prose(text, look.theme.popup_text, false),
                    ))
                    .into_any_element(),
                Block::Item { marker, text } => {
                    let styled = look.prose(text, look.theme.popup_text, false);
                    item(marker, linked(at, text, styled), previous, look)
                }
            }
        })
        .collect();
    div()
        .flex()
        .flex_col()
        .gap(look.space(10.))
        .font_family(look.theme.popup_font.clone())
        .text_size(look.text_size())
        .line_height(look.text_size() * PROSE_LINE_HEIGHT)
        .children(parts)
}

fn sections(blocks: &[Block], look: &Look) -> Vec<AnyElement> {
    let mut sections = Sections {
        look,
        done: Vec::new(),
        prose: Vec::new(),
    };
    let mut previous_was_item = false;
    for block in blocks {
        let after_item =
            std::mem::replace(&mut previous_was_item, matches!(block, Block::Item { .. }));
        match block {
            Block::Code(lines) => sections.code(lines),
            Block::Rule => sections.end_prose(),
            Block::Heading(text) => sections.prose.push(
                div()
                    .child(look.prose(text, look.theme.foreground, true))
                    .into_any_element(),
            ),
            Block::Paragraph(text) => sections.prose.push(
                div()
                    .child(look.prose(text, look.theme.popup_text, false))
                    .into_any_element(),
            ),
            Block::Item { marker, text } => {
                let text = look.prose(text, look.theme.popup_text, false);
                sections
                    .prose
                    .push(item(marker, text.into_any_element(), after_item, look))
            }
        }
    }
    sections.end_prose();
    sections.done
}

struct Sections<'a, 'b> {
    look: &'a Look<'b>,
    done: Vec<AnyElement>,
    prose: Vec<AnyElement>,
}

impl Sections<'_, '_> {
    fn add(&mut self, section: AnyElement) {
        if !self.done.is_empty() {
            self.done.push(self.look.rule());
        }
        self.done.push(section);
    }

    fn end_prose(&mut self) {
        if self.prose.is_empty() {
            return;
        }
        let look = self.look;
        let prose = div()
            .flex()
            .flex_col()
            .gap(look.space(6.))
            .px(look.space(12.))
            .py(look.space(10.))
            .children(self.prose.drain(..))
            .into_any_element();
        self.add(prose);
    }

    fn code(&mut self, lines: &[CodeLine]) {
        self.end_prose();
        let look = self.look;
        let band = div()
            .flex()
            .flex_col()
            .px(look.space(12.))
            .py(look.space(9.))
            .bg(look.theme.code_background)
            .line_height(look.text_size() * CODE_LINE_HEIGHT)
            .children(lines.iter().map(|line| look.code_line(line)))
            .into_any_element();
        self.add(band);
    }
}

fn item(marker: &str, text: AnyElement, after_item: bool, look: &Look) -> AnyElement {
    div()
        .flex()
        .gap(look.space(8.))
        .when(after_item, |row| row.mt(-look.space(4.)))
        .child(
            div()
                .flex_none()
                .text_color(look.theme.muted)
                .child(marker.to_owned()),
        )
        .child(div().flex_1().min_w_0().child(text))
        .into_any_element()
}

fn problem(divided: bool, problem: &Problem, look: &Look) -> AnyElement {
    let tint = look.theme.severity(problem.severity);
    div()
        .flex()
        .flex_col()
        .gap(look.space(4.))
        .px(look.space(12.))
        .py(look.space(10.))
        .when(divided, |row| {
            row.border_t_1().border_color(look.theme.popup_border)
        })
        .child(
            div()
                .flex()
                .items_center()
                .gap(look.space(7.))
                .text_size(look.text_size() * 0.85)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(tint)
                .child(
                    div()
                        .flex_none()
                        .size(look.space(7.))
                        .rounded_full()
                        .bg(tint),
                )
                .child(problem.label()),
        )
        .child(
            div()
                .text_color(look.theme.foreground)
                .child(problem.message.trim().to_owned()),
        )
        .into_any_element()
}
