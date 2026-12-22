//! GitHub's markdown, brought down to what the app's own reader knows.

/// Tags dropped while their text stays. Anything else in angle brackets, such
/// as `Vec<T>`, is text.
const TAGS: [&str; 35] = [
    "a",
    "b",
    "br",
    "blockquote",
    "center",
    "code",
    "details",
    "div",
    "em",
    "font",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "hr",
    "i",
    "img",
    "kbd",
    "li",
    "ol",
    "p",
    "picture",
    "pre",
    "source",
    "span",
    "strong",
    "sub",
    "summary",
    "sup",
    "table",
    "td",
    "tr",
    "ul",
];

/// Comments and tags gone, task boxes, tables and quotes as plain lines, bare
/// addresses as links. A line break stays one, as it does on GitHub.
pub(super) fn clean(source: &str) -> String {
    let source = without_comments(source);
    let mut out = String::with_capacity(source.len());
    let mut fence: Option<&str> = None;
    for line in source.lines() {
        let start = line.trim_start();
        let mark = ["```", "~~~"].into_iter().find(|m| start.starts_with(m));
        match (fence, mark) {
            (Some(open), Some(mark)) if open == mark => fence = None,
            (None, Some(mark)) => fence = Some(mark),
            (Some(_), _) => {}
            (None, None) => {
                if let Some(line) = plain_line(line) {
                    out.push_str(&line);
                    out.push_str("  \n");
                }
                continue;
            }
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

fn without_comments(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    let mut rest = source;
    while let Some((before, after)) = rest.split_once("<!--") {
        out.push_str(before);
        rest = after.split_once("-->").map_or("", |(_, after)| after);
    }
    out.push_str(rest);
    out
}

/// `None` for a line that only carried markup.
fn plain_line(line: &str) -> Option<String> {
    if line.trim().is_empty() {
        return Some(String::new());
    }
    let indent = &line[..line.len() - line.trim_start().len()];
    let mut body = line.trim();
    let mut quote = String::new();
    while let Some(rest) = body.strip_prefix('>') {
        quote = "│ ".into();
        body = rest.trim_start();
    }
    if body.starts_with('|') && body.len() > 1 {
        let row = body.trim_matches('|');
        if row.chars().all(|c| matches!(c, '-' | ':' | '|' | ' ')) {
            return None;
        }
        let cells: Vec<String> = row.split('|').map(|cell| spans(cell.trim())).collect();
        return Some(format!("{indent}{quote}{}", cells.join("  ·  ")));
    }
    for (mark, shown) in [("[ ] ", "☐ "), ("[x] ", "☑ "), ("[X] ", "☑ ")] {
        for bullet in ["- ", "* ", "+ "] {
            if let Some(task) = body.strip_prefix(bullet).and_then(|b| b.strip_prefix(mark)) {
                return Some(format!("{indent}{quote}- {shown}{}", spans(task)));
            }
        }
    }
    let mut text = spans(body);
    // Icons beside text are noise, a picture on its own is not.
    if text.trim().is_empty() && body.contains("<img") {
        text = "(image)".into();
    }
    (!text.trim().is_empty()).then(|| format!("{indent}{quote}{text}"))
}

/// The first line of text in `source`, without its marks.
pub(super) fn gist(source: &str) -> String {
    let text = clean(source);
    let line = text
        .lines()
        .map(str::trim)
        .find(|line| line.chars().any(char::is_alphanumeric) && !line.starts_with("```"));
    let mut out = String::new();
    let mut rest = line.unwrap_or_default().trim_start_matches(['#', '-', ' ']);
    while let Some((before, after)) = rest.split_once("](") {
        out.push_str(before);
        rest = after.split_once(')').map_or("", |(_, after)| after);
    }
    out.push_str(rest);
    out.retain(|c| !matches!(c, '*' | '`' | '[' | '\\'));
    out
}

/// One line's text outside `code`.
fn spans(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    for (at, part) in line.split('`').enumerate() {
        if at > 0 {
            out.push('`');
        }
        if at % 2 == 1 {
            out.push_str(part);
        } else {
            linked(&untagged(part), &mut out);
        }
    }
    out
}

fn untagged(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('<') {
        out.push_str(&rest[..at]);
        let inside = &rest[at + 1..];
        let Some(end) = inside.find('>') else {
            rest = &rest[at..];
            break;
        };
        let tag = &inside[..end];
        let name: String = tag
            .trim_start_matches('/')
            .chars()
            .take_while(char::is_ascii_alphanumeric)
            .collect::<String>()
            .to_ascii_lowercase();
        if tag.starts_with("https://") {
            out.push_str(tag);
        } else if !TAGS.contains(&name.as_str()) {
            out.push_str(&rest[at..at + end + 2]);
        }
        rest = &inside[end + 1..];
    }
    out.push_str(rest);
    out
}

/// Pictures read as links to them, and bare addresses become links.
fn linked(text: &str, out: &mut String) {
    let text = text.replace("![](", "[image](").replace("![", "[");
    let mut rest = text.as_str();
    while let Some(at) = rest.find("https://") {
        let before = rest[..at].chars().next_back();
        let after = &rest[at..];
        let end = after
            .find(|c: char| c.is_whitespace() || matches!(c, ')' | ']' | '>' | '"' | '*'))
            .unwrap_or(after.len());
        let url = after[..end].trim_end_matches(['.', ',', ';', ':', '!', '?']);
        out.push_str(&rest[..at]);
        if matches!(before, Some('(' | '[' | '"' | '\'')) {
            out.push_str(url);
        } else {
            out.push_str(&format!("[{}]({url})", url.replace('_', "\\_")));
        }
        rest = &after[url.len()..];
    }
    out.push_str(rest);
}

#[cfg(test)]
mod tests {
    use super::{clean, gist};

    fn lines(source: &str) -> Vec<String> {
        clean(source)
            .lines()
            .map(|line| line.trim_end().to_owned())
            .collect()
    }

    #[test]
    fn markup_goes_and_its_text_stays() {
        assert_eq!(
            lines("a <!-- fill\nthis in --> b\n<details>\n<b>Why</b> Vec<T>\n> said\n- [x] done"),
            ["a  b", "Why Vec<T>", "│ said", "- ☑ done"]
        );
        assert_eq!(
            lines("| a | b |\n|---|:-:|\n| 1 | 2 |"),
            ["a  ·  b", "1  ·  2"]
        );
    }

    #[test]
    fn a_note_in_one_line() {
        let note = "<p><img src=x></p>\n\n**Bug:** see [the `cache`](https://a.io/b).\nMore";
        assert_eq!(lines(note)[0], "(image)");
        assert_eq!(gist(&note[20..]), "Bug: see the cache.");
        assert_eq!(lines("<img src=x> High"), [" High"]);
        assert_eq!(gist(""), "");
    }

    #[test]
    fn code_is_left_alone() {
        let code = "```html\n<b>x</b> <!-- no\n```";
        assert_eq!(lines("`<b>` <b>y</b>"), ["`<b>` y"]);
        // An open comment inside a fence still ends the text, never crashes.
        assert_eq!(lines(code)[0], "```html");
        assert_eq!(lines("```\n<b>x</b>\n```"), ["```", "<b>x</b>", "```"]);
    }

    #[test]
    fn addresses_become_links_once() {
        assert_eq!(
            lines("see https://a.io/x_y. and [b](https://b.io) ![](https://c.io/p.png)"),
            [
                r"see [https://a.io/x\_y](https://a.io/x_y). and [b](https://b.io) [image](https://c.io/p.png)"
            ]
        );
    }
}
