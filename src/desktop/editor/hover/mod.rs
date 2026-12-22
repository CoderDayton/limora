mod markdown;
mod render;
mod track;

pub use render::{Look, panel, prose};
pub(crate) use track::Tracker;

pub type Docs = Vec<Block>;

use super::core::{
    LineType, Rope,
    syntax::{Limits, SyntaxCache, Token},
};
use lsp_types::DiagnosticSeverity;
use std::ops::Range;

const MAX_CODE_LINES: usize = 200;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Block {
    Code(Vec<CodeLine>),
    Rule,
    Heading(Inline),
    Paragraph(Inline),
    Item { marker: String, text: Inline },
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Inline {
    pub text: String,
    pub marks: Vec<(Range<usize>, Mark)>,
    /// Where each link in the text goes.
    pub links: Vec<(Range<usize>, String)>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mark {
    pub code: bool,
    pub bold: bool,
    pub italic: bool,
    pub link: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodeLine {
    pub text: String,
    pub tokens: Vec<(Range<usize>, Token)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    pub severity: DiagnosticSeverity,
    pub message: String,
}

impl Problem {
    fn label(&self) -> &'static str {
        match self.severity {
            DiagnosticSeverity::ERROR => "Error",
            DiagnosticSeverity::WARNING => "Warning",
            DiagnosticSeverity::HINT => "Hint",
            _ => "Info",
        }
    }
}

impl Inline {
    fn plain(text: &str) -> Self {
        Self {
            text: text.to_owned(),
            marks: vec![(0..text.len(), Mark::default())],
            links: Vec::new(),
        }
    }
}

pub fn docs(markdown: &str, language: &str) -> Option<Docs> {
    non_empty(markdown::parse(markdown, language))
}

pub fn plain(text: &str) -> Option<Docs> {
    non_empty(
        text.split("\n\n")
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .map(|part| Block::Paragraph(Inline::plain(part)))
            .collect(),
    )
}

pub fn code(text: &str, language: &str) -> Option<Docs> {
    let text = text.trim_end();
    (!text.trim().is_empty()).then(|| vec![Block::Code(highlight(text, language))])
}

pub fn from_lsp(contents: lsp_types::HoverContents, language: &str) -> Option<Docs> {
    use lsp_types::{HoverContents, MarkupKind};
    match contents {
        HoverContents::Markup(m) => match m.kind {
            MarkupKind::Markdown => docs(&m.value, language),
            MarkupKind::PlainText => plain(&m.value),
        },
        HoverContents::Scalar(s) => marked(s, language),
        HoverContents::Array(a) => joined(a.into_iter().filter_map(|s| marked(s, language))),
    }
}

fn marked(s: lsp_types::MarkedString, language: &str) -> Option<Docs> {
    match s {
        lsp_types::MarkedString::String(s) => docs(&s, language),
        lsp_types::MarkedString::LanguageString(s) => code(&s.value, &s.language),
    }
}

pub fn joined(parts: impl IntoIterator<Item = Docs>) -> Option<Docs> {
    let mut blocks = Vec::new();
    for more in parts {
        if !blocks.is_empty() {
            blocks.push(Block::Rule);
        }
        blocks.extend(more);
    }
    non_empty(blocks)
}

fn non_empty(blocks: Vec<Block>) -> Option<Docs> {
    (!blocks.is_empty()).then_some(blocks)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_input_has_no_content() {
        assert_eq!(docs("\n\n---\n", "rs"), None);
        assert_eq!(plain("  \n\n "), None);
        assert_eq!(code(" \n", "rs"), None);
        assert_eq!(joined([]), None);
    }

    #[test]
    fn joined_parts_are_split_by_a_rule() {
        let parts = [plain("a"), code("fn f()", "rs")].into_iter().flatten();
        let Some(blocks) = joined(parts) else {
            unreachable!()
        };
        assert!(matches!(
            blocks.as_slice(),
            [Block::Paragraph(_), Block::Rule, Block::Code(_)]
        ));
    }
}
