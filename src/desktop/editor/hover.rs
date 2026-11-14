use super::core::{
    LineType, Rope,
    syntax::{Limits, SyntaxCache, Token},
};
use std::ops::Range;

const MAX_CODE_LINES: usize = 200;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mark {
    pub code: bool,
    pub bold: bool,
    pub italic: bool,
    pub link: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Inline {
    pub text: String,
    pub marks: Vec<(Range<usize>, Mark)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodeLine {
    pub text: String,
    pub tokens: Vec<(Range<usize>, Token)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Block {
    Code(Vec<CodeLine>),
    Rule,
    Heading(Inline),
    Paragraph(Inline),
    Item { marker: String, text: Inline },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Content {
    Docs(Vec<Block>),
    Problems(Vec<(lsp_types::DiagnosticSeverity, String)>),
}

pub fn docs(markdown: &str, language: &str) -> Option<Content> {
    let blocks = parse(markdown, language);
    (!blocks.is_empty()).then_some(Content::Docs(blocks))
}

pub fn code(text: &str, language: &str) -> Content {
    Content::Docs(vec![Block::Code(highlight(text, language))])
}

fn fence(line: &str) -> Option<(&str, &str)> {
    let trimmed = line.trim_start();
    ["```", "~~~"]
        .into_iter()
        .find(|mark| trimmed.starts_with(mark))
        .map(|mark| (mark, trimmed[mark.len()..].trim()))
}

fn is_rule(line: &str) -> bool {
    let compact: String = line.chars().filter(|c| !c.is_whitespace()).collect();
    compact.len() >= 3
        && ['-', '*', '_']
            .iter()
            .any(|mark| compact.chars().all(|c| c == *mark))
}

fn heading(line: &str) -> Option<&str> {
    let hashes = line.chars().take_while(|c| *c == '#').count();
    let rest = &line[hashes..];
    ((1..=6).contains(&hashes) && (rest.is_empty() || rest.starts_with(' ')))
        .then(|| rest.trim().trim_end_matches('#').trim())
}

fn item(line: &str) -> Option<(String, &str)> {
    let trimmed = line.trim_start();
    if let Some(rest) = ["- ", "* ", "+ "]
        .iter()
        .find_map(|mark| trimmed.strip_prefix(mark))
    {
        return Some(("•".into(), rest));
    }
    let digits = trimmed.chars().take_while(char::is_ascii_digit).count();
    let rest = &trimmed[digits..];
    (digits > 0 && digits < 4)
        .then(|| {
            [". ", ") "]
                .iter()
                .find_map(|mark| rest.strip_prefix(mark))
                .map(|rest| (format!("{}.", &trimmed[..digits]), rest))
        })
        .flatten()
}

fn parse(markdown: &str, language: &str) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut paragraph = String::new();
    let mut lines = markdown.lines();
    let flush = |paragraph: &mut String, blocks: &mut Vec<Block>| {
        if !paragraph.trim().is_empty() {
            blocks.push(Block::Paragraph(inline(paragraph.trim())));
        }
        paragraph.clear();
    };
    while let Some(line) = lines.next() {
        if let Some((mark, info)) = fence(line) {
            flush(&mut paragraph, &mut blocks);
            let body: Vec<&str> = lines
                .by_ref()
                .take_while(|line| !line.trim_start().starts_with(mark))
                .collect();
            let language = info.split_whitespace().next().unwrap_or(language);
            let text = body.join("\n");
            if !text.trim().is_empty() {
                blocks.push(Block::Code(highlight(text.trim_end(), language)));
            }
        } else if line.trim().is_empty() {
            flush(&mut paragraph, &mut blocks);
        } else if is_rule(line) {
            flush(&mut paragraph, &mut blocks);
            if !matches!(blocks.last(), None | Some(Block::Rule)) {
                blocks.push(Block::Rule);
            }
        } else if let Some(title) = heading(line) {
            flush(&mut paragraph, &mut blocks);
            blocks.push(Block::Heading(inline(title)));
        } else if let Some((marker, rest)) = item(line) {
            flush(&mut paragraph, &mut blocks);
            blocks.push(Block::Item {
                marker,
                text: inline(rest.trim()),
            });
        } else if let Some(Block::Item { text, .. }) = blocks.last_mut()
            && paragraph.is_empty()
            && line.starts_with(' ')
        {
            let more = inline(line.trim());
            let offset = text.text.len() + 1;
            text.text.push(' ');
            text.text.push_str(&more.text);
            text.marks.extend(
                more.marks
                    .into_iter()
                    .map(|(range, mark)| (range.start + offset..range.end + offset, mark)),
            );
        } else {
            let hard = line.ends_with("  ") || line.ends_with('\\');
            let line = line.trim_end().trim_end_matches('\\');
            if !paragraph.is_empty() && !paragraph.ends_with('\n') {
                paragraph.push(' ');
            }
            paragraph.push_str(line.trim_start());
            if hard {
                paragraph.push('\n');
            }
        }
    }
    flush(&mut paragraph, &mut blocks);
    while matches!(blocks.last(), Some(Block::Rule)) {
        blocks.pop();
    }
    blocks
}

fn inline(source: &str) -> Inline {
    let chars: Vec<char> = source.chars().collect();
    let mut out = Inline::default();
    let mut mark = Mark::default();
    let mut index = 0;
    let push = |out: &mut Inline, text: &str, mark: Mark| {
        if text.is_empty() {
            return;
        }
        let start = out.text.len();
        out.text.push_str(text);
        match out.marks.last_mut() {
            Some((range, last)) if *last == mark && range.end == start => {
                range.end = out.text.len()
            }
            _ => out.marks.push((start..out.text.len(), mark)),
        }
    };
    let closes = |from: usize, pattern: &[char]| {
        (from..chars.len().saturating_sub(pattern.len() - 1))
            .find(|&at| chars[at..at + pattern.len()] == *pattern)
    };
    while index < chars.len() {
        let ch = chars[index];
        if ch == '\\'
            && chars
                .get(index + 1)
                .is_some_and(|c| c.is_ascii_punctuation())
        {
            push(&mut out, &chars[index + 1].to_string(), mark);
            index += 2;
        } else if ch == '`' {
            let ticks = chars[index..].iter().take_while(|c| **c == '`').count();
            let pattern = vec!['`'; ticks];
            match closes(index + ticks, &pattern) {
                Some(end) => {
                    let code: String = chars[index + ticks..end].iter().collect();
                    let code = code.trim();
                    push(&mut out, code, Mark { code: true, ..mark });
                    index = end + ticks;
                }
                None => {
                    push(&mut out, &pattern.iter().collect::<String>(), mark);
                    index += ticks;
                }
            }
        } else if (ch == '*' || ch == '_') && chars.get(index + 1) == Some(&ch) {
            let open = !mark.bold;
            if open && closes(index + 2, &[ch, ch]).is_none() {
                push(&mut out, &format!("{ch}{ch}"), mark);
            } else {
                mark.bold = open;
            }
            index += 2;
        } else if ch == '*' || ch == '_' {
            let word_before = index > 0 && chars[index - 1].is_alphanumeric();
            let word_after = chars.get(index + 1).is_some_and(|c| c.is_alphanumeric());
            let open = !mark.italic;
            let usable = if ch == '_' {
                if open { !word_before } else { !word_after }
            } else {
                true
            };
            if usable && (!open || closes(index + 1, &[ch]).is_some()) {
                mark.italic = open;
            } else {
                push(&mut out, &ch.to_string(), mark);
            }
            index += 1;
        } else if ch == '[' {
            let label_end = closes(index + 1, &[']']);
            let link = label_end
                .filter(|&end| chars.get(end + 1) == Some(&'('))
                .and_then(|end| closes(end + 2, &[')']).map(|close| (end, close)));
            match link {
                Some((end, close)) => {
                    let label: String = chars[index + 1..end].iter().collect();
                    let inner = inline(&label);
                    for (range, inner_mark) in inner.marks {
                        let merged = Mark {
                            link: true,
                            bold: mark.bold || inner_mark.bold,
                            italic: mark.italic || inner_mark.italic,
                            code: inner_mark.code,
                        };
                        push(&mut out, &inner.text[range], merged);
                    }
                    index = close + 1;
                }
                None => {
                    push(&mut out, "[", mark);
                    index += 1;
                }
            }
        } else {
            let start = index;
            while index < chars.len() && !matches!(chars[index], '\\' | '`' | '*' | '_' | '[') {
                index += 1;
            }
            if index == start {
                index += 1;
            }
            let text: String = chars[start..index].iter().collect();
            push(&mut out, &text, mark);
        }
    }
    out
}

fn highlight(text: &str, language: &str) -> Vec<CodeLine> {
    let lines: Vec<&str> = text.lines().take(MAX_CODE_LINES).collect();
    let rope = Rope::from(lines.join("\n").as_str());
    let rows = rope.len_lines(LineType::LF);
    let runs = SyntaxCache::new(language, Limits::default())
        .render(&rope, 0..rows, || false)
        .unwrap_or_default();
    lines
        .iter()
        .enumerate()
        .map(|(row, line)| CodeLine {
            text: (*line).to_owned(),
            tokens: runs
                .iter()
                .find(|(at, _)| *at == row)
                .map(|(_, runs)| {
                    runs.iter()
                        .filter(|run| run.bytes.start < line.len())
                        .map(|run| (run.bytes.start..run.bytes.end.min(line.len()), run.token))
                        .collect()
                })
                .unwrap_or_default(),
        })
        .collect()
}

pub fn plain(text: &str) -> Option<Content> {
    let blocks: Vec<Block> = text
        .split("\n\n")
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(|part| {
            Block::Paragraph(Inline {
                text: part.to_owned(),
                marks: vec![(0..part.len(), Mark::default())],
            })
        })
        .collect();
    (!blocks.is_empty()).then_some(Content::Docs(blocks))
}

pub fn joined(parts: Vec<Content>) -> Option<Content> {
    let mut blocks = Vec::new();
    for part in parts {
        if let Content::Docs(more) = part {
            if !blocks.is_empty() {
                blocks.push(Block::Rule);
            }
            blocks.extend(more);
        }
    }
    (!blocks.is_empty()).then_some(Content::Docs(blocks))
}

pub struct Look<'a> {
    pub theme: &'a super::EditorTheme,
    pub code_font: gpui::SharedString,
    pub font_size: f32,
}

impl Look<'_> {
    fn unit(&self) -> f32 {
        self.font_size / 17.
    }

    fn text_size(&self) -> f32 {
        (self.font_size * 0.88).max(11.)
    }

    fn font(&self, mark: Mark) -> gpui::Font {
        let mut font = gpui::font(if mark.code {
            self.code_font.clone()
        } else {
            self.theme.popup_font.clone()
        });
        if mark.bold {
            font.weight = gpui::FontWeight::SEMIBOLD;
        }
        if mark.italic {
            font.style = gpui::FontStyle::Italic;
        }
        font
    }

    fn run(&self, len: usize, font: gpui::Font, color: gpui::Hsla) -> gpui::TextRun {
        gpui::TextRun {
            len,
            font,
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        }
    }

    fn prose(&self, inline: &Inline, color: gpui::Hsla, strong: bool) -> gpui::StyledText {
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
                let mut run = self.run(range.len(), self.font(mark), tint);
                if mark.code {
                    run.background_color = Some(theme.code_background);
                }
                run
            })
            .collect();
        gpui::StyledText::new(inline.text.clone()).with_runs(runs)
    }

    fn code_line(&self, line: &CodeLine) -> gpui::StyledText {
        let font = self.font(Mark {
            code: true,
            ..Mark::default()
        });
        let theme = self.theme;
        if line.text.is_empty() {
            return gpui::StyledText::new(" ").with_runs(vec![self.run(1, font, theme.foreground)]);
        }
        let mut runs = Vec::new();
        let mut at = 0;
        for (range, token) in &line.tokens {
            if range.start > at {
                runs.push(self.run(range.start - at, font.clone(), theme.foreground));
            }
            let start = range.start.max(at);
            if range.end > start {
                runs.push(self.run(
                    range.end - start,
                    super::token_font(&font, Some(*token)),
                    theme.token(*token),
                ));
                at = range.end;
            }
        }
        if at < line.text.len() {
            runs.push(self.run(line.text.len() - at, font, theme.foreground));
        }
        gpui::StyledText::new(line.text.clone()).with_runs(runs)
    }
}

pub fn panel(content: &Content, look: &Look) -> gpui::Stateful<gpui::Div> {
    use gpui::{InteractiveElement, ParentElement, StatefulInteractiveElement, Styled, div, px};
    let unit = look.unit();
    let theme = look.theme;
    let shell = div()
        .id("editor-hover")
        .occlude()
        .flex()
        .flex_col()
        .min_w(px(220. * unit))
        .max_w(px(580. * unit))
        .max_h(px(420. * unit))
        .overflow_y_scroll()
        .bg(theme.popup)
        .border_1()
        .border_color(theme.popup_border)
        .rounded(px(10. * unit))
        .shadow_lg()
        .text_size(px(look.text_size()))
        .line_height(px(look.text_size() * 1.5))
        .font_family(theme.popup_font.clone())
        .text_color(theme.popup_text);
    match content {
        Content::Docs(blocks) => shell.children(docs_sections(blocks, look)),
        Content::Problems(problems) => shell.children(
            problems
                .iter()
                .enumerate()
                .map(|(index, (severity, message))| problem(index, *severity, message, look)),
        ),
    }
}

fn rule(look: &Look) -> gpui::AnyElement {
    use gpui::{IntoElement, Styled, div, px};
    div()
        .flex_none()
        .h(px(1.))
        .bg(look.theme.popup_border)
        .into_any_element()
}

fn docs_sections(blocks: &[Block], look: &Look) -> Vec<gpui::AnyElement> {
    use gpui::{IntoElement, ParentElement, Styled, div, px};
    let unit = look.unit();
    let mut out: Vec<gpui::AnyElement> = Vec::new();
    let mut prose: Vec<gpui::AnyElement> = Vec::new();
    let flush = |prose: &mut Vec<gpui::AnyElement>, out: &mut Vec<gpui::AnyElement>| {
        if prose.is_empty() {
            return;
        }
        if !out.is_empty() {
            out.push(rule(look));
        }
        out.push(
            div()
                .flex()
                .flex_col()
                .gap(px(6. * unit))
                .px(px(12. * unit))
                .py(px(10. * unit))
                .children(prose.drain(..))
                .into_any_element(),
        );
    };
    let mut after_item = false;
    for block in blocks {
        let follows_item = std::mem::replace(&mut after_item, matches!(block, Block::Item { .. }));
        match block {
            Block::Code(lines) => {
                flush(&mut prose, &mut out);
                if !out.is_empty() {
                    out.push(rule(look));
                }
                out.push(
                    div()
                        .flex()
                        .flex_col()
                        .px(px(12. * unit))
                        .py(px(9. * unit))
                        .bg(look.theme.code_background)
                        .line_height(px(look.text_size() * 1.45))
                        .children(lines.iter().map(|line| look.code_line(line)))
                        .into_any_element(),
                );
            }
            Block::Rule => flush(&mut prose, &mut out),
            Block::Heading(text) => prose.push(
                div()
                    .child(look.prose(text, look.theme.foreground, true))
                    .into_any_element(),
            ),
            Block::Paragraph(text) => prose.push(
                div()
                    .child(look.prose(text, look.theme.popup_text, false))
                    .into_any_element(),
            ),
            Block::Item { marker, text } => prose.push(
                div()
                    .flex()
                    .gap(px(8. * unit))
                    .when(follows_item, |row| row.mt(px(-4. * unit)))
                    .child(
                        div()
                            .flex_none()
                            .text_color(look.theme.muted)
                            .child(marker.clone()),
                    )
                    .child(div().flex_1().min_w_0().child(look.prose(
                        text,
                        look.theme.popup_text,
                        false,
                    )))
                    .into_any_element(),
            ),
        }
    }
    flush(&mut prose, &mut out);
    out
}

fn problem(
    index: usize,
    severity: lsp_types::DiagnosticSeverity,
    message: &str,
    look: &Look,
) -> gpui::AnyElement {
    use gpui::{IntoElement, ParentElement, Styled, div, px};
    let unit = look.unit();
    let tint = look.theme.severity(severity);
    let label = match severity {
        lsp_types::DiagnosticSeverity::ERROR => "Error",
        lsp_types::DiagnosticSeverity::WARNING => "Warning",
        lsp_types::DiagnosticSeverity::HINT => "Hint",
        _ => "Info",
    };
    div()
        .flex()
        .flex_col()
        .gap(px(4. * unit))
        .px(px(12. * unit))
        .py(px(10. * unit))
        .when(index > 0, |row| {
            row.border_t_1().border_color(look.theme.popup_border)
        })
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(7. * unit))
                .text_size(px(look.text_size() * 0.85))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(tint)
                .child(
                    div()
                        .flex_none()
                        .size(px(7. * unit))
                        .rounded_full()
                        .bg(tint),
                )
                .child(label),
        )
        .child(
            div()
                .text_color(look.theme.foreground)
                .child(message.trim().to_owned()),
        )
        .into_any_element()
}

use gpui::prelude::FluentBuilder as _;

#[cfg(test)]
mod tests {
    use super::*;

    fn spans(inline: &Inline) -> Vec<(&str, Mark)> {
        inline
            .marks
            .iter()
            .map(|(range, mark)| (&inline.text[range.clone()], *mark))
            .collect()
    }

    const CODE: Mark = Mark {
        code: true,
        bold: false,
        italic: false,
        link: false,
    };

    #[test]
    fn inline_marks_and_escapes() {
        let text =
            inline(r"Returns `Option<T>` for **every** *item* in [the `docs`](https://x.io) a\_b");
        assert_eq!(
            text.text,
            "Returns Option<T> for every item in the docs a_b"
        );
        let plain = Mark::default();
        assert_eq!(
            spans(&text),
            vec![
                ("Returns ", plain),
                ("Option<T>", CODE),
                (" for ", plain),
                (
                    "every",
                    Mark {
                        bold: true,
                        ..plain
                    }
                ),
                (" ", plain),
                (
                    "item",
                    Mark {
                        italic: true,
                        ..plain
                    }
                ),
                (" in ", plain),
                (
                    "the ",
                    Mark {
                        link: true,
                        ..plain
                    }
                ),
                ("docs", Mark { link: true, ..CODE }),
                (" a_b", plain),
            ]
        );
    }

    #[test]
    fn snake_case_and_lone_stars_stay_literal() {
        let text = inline("my_var_name * 2");
        assert_eq!(text.text, "my_var_name * 2");
        assert!(text.marks.iter().all(|(_, mark)| *mark == Mark::default()));
    }

    #[test]
    fn blocks_from_a_clangd_style_hover() {
        let markdown = "### function `foo`\n\n---\n→ `int`  \nParameters:\n- `int a`\n\nDoes a\nthing.\n\n---\n```cpp\n// In namespace x\nint foo(int a)\n```\n---\n";
        let blocks = parse(markdown, "rs");
        let kinds: Vec<&str> = blocks
            .iter()
            .map(|block| match block {
                Block::Code(_) => "code",
                Block::Rule => "rule",
                Block::Heading(_) => "heading",
                Block::Paragraph(_) => "paragraph",
                Block::Item { .. } => "item",
            })
            .collect();
        assert_eq!(
            kinds,
            [
                "heading",
                "rule",
                "paragraph",
                "item",
                "paragraph",
                "rule",
                "code"
            ]
        );
        let Block::Paragraph(first) = &blocks[2] else {
            unreachable!()
        };
        assert_eq!(first.text, "→ int\nParameters:");
        let Block::Paragraph(prose) = &blocks[4] else {
            unreachable!()
        };
        assert_eq!(prose.text, "Does a thing.");
        let Block::Code(code) = &blocks[6] else {
            unreachable!()
        };
        assert_eq!(code.len(), 2);
        assert!(
            code[1]
                .tokens
                .iter()
                .any(|(_, token)| *token == Token::Keyword)
        );
    }

    #[test]
    fn empty_markdown_has_no_content() {
        assert_eq!(docs("\n\n---\n", "rs"), None);
    }
}
