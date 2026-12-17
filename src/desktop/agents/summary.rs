//! What a desktop notification says of an agent's message, which arrives whole
//! and in Markdown.

const LIMIT: usize = 160;
const SENTENCES: usize = 2;

/// The opening sentence or two of `message` as plain text.
pub(super) fn summary(message: &str) -> String {
    let text = plain(message);
    let mut end = 0;
    let mut count = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        let closes = matches!(c, '.' | '!' | '?') && chars.peek().is_none_or(|(_, n)| *n == ' ');
        let next = text[at + c.len_utf8()..].trim_start().chars().next();
        if closes && !next.is_some_and(char::is_lowercase) {
            let stop = at + c.len_utf8();
            if text[..stop].chars().count() > LIMIT {
                break;
            }
            end = stop;
            count += 1;
            if count == SENTENCES {
                break;
            }
        }
    }
    if end > 0 {
        return text[..end].to_owned();
    }
    let Some((cut, _)) = text.char_indices().nth(LIMIT) else {
        return text;
    };
    let head = &text[..cut];
    let head = head.rsplit_once(' ').map_or(head, |(words, _)| words);
    format!("{}…", head.trim_end_matches([',', ';', ':', ' ']))
}

/// `message` on one line without Markdown, up to its first code block or table.
fn plain(message: &str) -> String {
    let mut rest = message.trim();
    for block in ["```", "|--", "| --", "|:-"] {
        if let Some((before, _)) = rest.split_once(block)
            && !before.trim().is_empty()
        {
            // A table's header row comes before its rule.
            rest = match before.split_once(" |") {
                Some((prose, _)) if block != "```" => prose,
                _ => before,
            };
        }
    }
    let mut text = String::new();
    while let Some(open) = rest.find('[') {
        let link = rest[open + 1..]
            .split_once("](")
            .and_then(|(label, after)| {
                let (_, after) = after.split_once(')')?;
                (!label.contains('[')).then_some((label, after))
            });
        let before = &rest[..open];
        text.push_str(
            before
                .strip_suffix('!')
                .filter(|_| link.is_some())
                .unwrap_or(before),
        );
        match link {
            Some((label, after)) => {
                text.push_str(label);
                rest = after;
            }
            None => {
                text.push('[');
                rest = &rest[open + 1..];
            }
        }
    }
    text.push_str(rest);
    let text = text.replace("**", "").replace("__", "").replace('`', "");
    let words: Vec<&str> = text
        .split_whitespace()
        .filter(|word| !matches!(*word, "-" | "*" | ">" | "|") && !word.chars().all(|c| c == '#'))
        .collect();
    words.join(" ")
}

#[cfg(test)]
mod tests {
    use super::summary;

    #[test]
    fn markdown_becomes_the_opening_sentences() {
        assert_eq!(
            summary(
                "I fixed the **notification click** in `sound.rs`. It reads the token now. \
                 To test: restart and click one."
            ),
            "I fixed the notification click in sound.rs. It reads the token now."
        );
        assert_eq!(
            summary("## Result See [the docs](https://example.com/a) for details."),
            "Result See the docs for details."
        );
    }

    #[test]
    fn code_and_tables_are_left_out() {
        assert_eq!(summary("Run this: ```sh cargo test ```"), "Run this:");
        assert_eq!(
            summary("Both pass now | Test | Result | |---|---| | a | ok |"),
            "Both pass now"
        );
    }

    #[test]
    fn a_long_sentence_is_cut_between_words() {
        let long = "word ".repeat(100);
        let short = summary(&long);
        assert!(short.ends_with("word…"));
        assert!(short.chars().count() <= 161);
        assert_eq!(summary("Apply?"), "Apply?");
    }
}
