use super::{Block, Inline, Mark, highlight};

pub(super) fn parse(markdown: &str, language: &str) -> Vec<Block> {
    let mut blocks = Blocks::default();
    let mut lines = markdown.lines();
    while let Some(line) = lines.next() {
        if let Some((mark, info)) = fence(line) {
            let body: Vec<&str> = lines
                .by_ref()
                .take_while(|line| !line.trim_start().starts_with(mark))
                .collect();
            let language = info.split_whitespace().next().unwrap_or(language);
            blocks.code(&body.join("\n"), language);
        } else if line.trim().is_empty() {
            blocks.end_paragraph();
        } else if is_rule(line) {
            blocks.rule();
        } else if let Some(title) = heading(line) {
            blocks.push(Block::Heading(inline(title)));
        } else if let Some((marker, rest)) = item(line) {
            blocks.push(Block::Item {
                marker,
                text: inline(rest.trim()),
            });
        } else if !(line.starts_with(' ') && blocks.continue_item(line)) {
            blocks.paragraph_line(line);
        }
    }
    blocks.finish()
}

#[derive(Default)]
struct Blocks {
    done: Vec<Block>,
    paragraph: String,
}

impl Blocks {
    fn push(&mut self, block: Block) {
        self.end_paragraph();
        self.done.push(block);
    }

    fn code(&mut self, text: &str, language: &str) {
        self.end_paragraph();
        if !text.trim().is_empty() {
            self.done
                .push(Block::Code(highlight(text.trim_end(), language)));
        }
    }

    fn rule(&mut self) {
        self.end_paragraph();
        if !matches!(self.done.last(), None | Some(Block::Rule)) {
            self.done.push(Block::Rule);
        }
    }

    fn continue_item(&mut self, line: &str) -> bool {
        let Some(Block::Item { text, .. }) = self.done.last_mut() else {
            return false;
        };
        if !self.paragraph.is_empty() {
            return false;
        }
        let more = inline(line.trim());
        let offset = text.text.len() + 1;
        text.text.push(' ');
        text.text.push_str(&more.text);
        text.marks.extend(
            more.marks
                .into_iter()
                .map(|(range, mark)| (range.start + offset..range.end + offset, mark)),
        );
        text.links.extend(
            more.links
                .into_iter()
                .map(|(range, url)| (range.start + offset..range.end + offset, url)),
        );
        true
    }

    fn paragraph_line(&mut self, line: &str) {
        let hard_break = line.ends_with("  ") || line.ends_with('\\');
        let line = line.trim_end().trim_end_matches('\\').trim_start();
        if !self.paragraph.is_empty() && !self.paragraph.ends_with('\n') {
            self.paragraph.push(' ');
        }
        self.paragraph.push_str(line);
        if hard_break {
            self.paragraph.push('\n');
        }
    }

    fn end_paragraph(&mut self) {
        let text = self.paragraph.trim();
        if !text.is_empty() {
            self.done.push(Block::Paragraph(inline(text)));
        }
        self.paragraph.clear();
    }

    fn finish(mut self) -> Vec<Block> {
        self.end_paragraph();
        while matches!(self.done.last(), Some(Block::Rule)) {
            self.done.pop();
        }
        self.done
    }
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
    if !(1..4).contains(&digits) {
        return None;
    }
    let (number, rest) = trimmed.split_at(digits);
    [". ", ") "]
        .iter()
        .find_map(|mark| rest.strip_prefix(mark))
        .map(|rest| (format!("{number}."), rest))
}

pub(super) fn inline(source: &str) -> Inline {
    InlineParser {
        chars: source.chars().collect(),
        index: 0,
        mark: Mark::default(),
        out: Inline::default(),
    }
    .run()
}

struct InlineParser {
    chars: Vec<char>,
    index: usize,
    mark: Mark,
    out: Inline,
}

impl InlineParser {
    fn run(mut self) -> Inline {
        while let Some(&ch) = self.chars.get(self.index) {
            match ch {
                '\\' if self.peek(1).is_some_and(|c| c.is_ascii_punctuation()) => {
                    self.emit(&self.chars[self.index + 1].to_string(), self.mark);
                    self.index += 2;
                }
                '`' => self.code_span(),
                '*' | '_' if self.peek(1) == Some(ch) => self.bold(ch),
                '*' | '_' => self.italic(ch),
                '[' => self.link(),
                _ => self.text(),
            }
        }
        self.out
    }

    fn peek(&self, ahead: usize) -> Option<char> {
        self.chars.get(self.index + ahead).copied()
    }

    fn find(&self, from: usize, pattern: &[char]) -> Option<usize> {
        (from..=self.chars.len().saturating_sub(pattern.len()))
            .find(|&at| self.chars[at..].starts_with(pattern))
    }

    fn emit(&mut self, text: &str, mark: Mark) {
        if text.is_empty() {
            return;
        }
        let start = self.out.text.len();
        self.out.text.push_str(text);
        let end = self.out.text.len();
        match self.out.marks.last_mut() {
            Some((range, last)) if *last == mark && range.end == start => range.end = end,
            _ => self.out.marks.push((start..end, mark)),
        }
    }

    fn collect(&self, range: std::ops::Range<usize>) -> String {
        self.chars[range].iter().collect()
    }

    fn code_span(&mut self) {
        let ticks = self.chars[self.index..]
            .iter()
            .take_while(|c| **c == '`')
            .count();
        let fence = vec!['`'; ticks];
        let body = self.index + ticks;
        match self.find(body, &fence) {
            Some(end) => {
                let code = self.collect(body..end);
                self.emit(
                    code.trim(),
                    Mark {
                        code: true,
                        ..self.mark
                    },
                );
                self.index = end + ticks;
            }
            None => {
                self.emit(&self.collect(self.index..body), self.mark);
                self.index = body;
            }
        }
    }

    fn bold(&mut self, ch: char) {
        let open = !self.mark.bold;
        if open && self.find(self.index + 2, &[ch, ch]).is_none() {
            self.emit(&format!("{ch}{ch}"), self.mark);
        } else {
            self.mark.bold = open;
        }
        self.index += 2;
    }

    fn italic(&mut self, ch: char) {
        let open = !self.mark.italic;
        let word_before = self.index > 0 && self.chars[self.index - 1].is_alphanumeric();
        let word_after = self.peek(1).is_some_and(char::is_alphanumeric);
        let flanking = match ch {
            '_' if open => !word_before,
            '_' => !word_after,
            _ => true,
        };
        if flanking && (!open || self.find(self.index + 1, &[ch]).is_some()) {
            self.mark.italic = open;
        } else {
            self.emit(&ch.to_string(), self.mark);
        }
        self.index += 1;
    }

    fn link(&mut self) {
        let label_end = self
            .find(self.index + 1, &[']'])
            .filter(|&end| self.chars.get(end + 1) == Some(&'('));
        let Some((end, close)) = label_end.and_then(|end| Some((end, self.find(end + 2, &[')'])?)))
        else {
            self.emit("[", self.mark);
            self.index += 1;
            return;
        };
        let label = inline(&self.collect(self.index + 1..end));
        let start = self.out.text.len();
        for (range, inner) in label.marks {
            let mark = Mark {
                link: true,
                bold: self.mark.bold || inner.bold,
                italic: self.mark.italic || inner.italic,
                code: inner.code,
            };
            self.emit(&label.text[range], mark);
        }
        let shown = start..self.out.text.len();
        self.out
            .links
            .push((shown, self.collect(end + 2..close).trim().to_owned()));
        self.index = close + 1;
    }

    fn text(&mut self) {
        let start = self.index;
        self.index += 1;
        while self
            .chars
            .get(self.index)
            .is_some_and(|c| !matches!(c, '\\' | '`' | '*' | '_' | '['))
        {
            self.index += 1;
        }
        self.emit(&self.collect(start..self.index), self.mark);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::editor::core::syntax::Token;

    const PLAIN: Mark = Mark {
        code: false,
        bold: false,
        italic: false,
        link: false,
    };

    fn spans(inline: &Inline) -> Vec<(&str, Mark)> {
        inline
            .marks
            .iter()
            .map(|(range, mark)| (&inline.text[range.clone()], *mark))
            .collect()
    }

    fn kind(block: &Block) -> &'static str {
        match block {
            Block::Code(_) => "code",
            Block::Rule => "rule",
            Block::Heading(_) => "heading",
            Block::Paragraph(_) => "paragraph",
            Block::Item { .. } => "item",
        }
    }

    #[test]
    fn inline_marks_and_escapes() {
        let code = Mark {
            code: true,
            ..PLAIN
        };
        let link = Mark {
            link: true,
            ..PLAIN
        };
        let text =
            inline(r"Returns `Option<T>` for **every** *item* in [the `docs`](https://x.io) a\_b");
        assert_eq!(
            text.text,
            "Returns Option<T> for every item in the docs a_b"
        );
        assert_eq!(
            spans(&text),
            vec![
                ("Returns ", PLAIN),
                ("Option<T>", code),
                (" for ", PLAIN),
                (
                    "every",
                    Mark {
                        bold: true,
                        ..PLAIN
                    }
                ),
                (" ", PLAIN),
                (
                    "item",
                    Mark {
                        italic: true,
                        ..PLAIN
                    }
                ),
                (" in ", PLAIN),
                ("the ", link),
                ("docs", Mark { link: true, ..code }),
                (" a_b", PLAIN),
            ]
        );
    }

    #[test]
    fn snake_case_and_lone_markers_stay_literal() {
        for source in ["my_var_name * 2", "a ` b", "[x] and [y](", "**open"] {
            let text = inline(source);
            assert_eq!(text.text, source);
            assert!(text.marks.iter().all(|(_, mark)| *mark == PLAIN));
        }
    }

    #[test]
    fn blocks_from_a_clangd_style_hover() {
        let markdown = "### function `foo`\n\n---\n→ `int`  \nParameters:\n- `int a`\n\nDoes a\nthing.\n\n---\n```cpp\n// In namespace x\nint foo(int a)\n```\n---\n";
        let blocks = parse(markdown, "rs");
        assert_eq!(
            blocks.iter().map(kind).collect::<Vec<_>>(),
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
        let [
            _,
            _,
            Block::Paragraph(first),
            _,
            Block::Paragraph(prose),
            _,
            Block::Code(code),
        ] = blocks.as_slice()
        else {
            unreachable!()
        };
        assert_eq!(first.text, "→ int\nParameters:");
        assert_eq!(prose.text, "Does a thing.");
        assert_eq!(code.len(), 2);
        assert!(
            code[1]
                .tokens
                .iter()
                .any(|(_, token)| *token == Token::Keyword)
        );
    }

    #[test]
    fn list_items_take_their_indented_continuation() {
        let blocks = parse("1. first\n   more\n2) second", "rs");
        let texts: Vec<(&str, &str)> = blocks
            .iter()
            .map(|block| match block {
                Block::Item { marker, text } => (marker.as_str(), text.text.as_str()),
                _ => unreachable!(),
            })
            .collect();
        assert_eq!(texts, [("1.", "first more"), ("2.", "second")]);
    }
}
