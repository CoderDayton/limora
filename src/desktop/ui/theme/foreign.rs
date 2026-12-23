//! Theme files of other programs: VS Code, Windows Terminal, Ghostty, kitty,
//! Alacritty, Warp and base16. The text says which one it is, not its name.
use super::{
    file::{self, ANSI, Entry, clean_name},
    palette::{Draft, Slot, mix},
};
use anyhow::{Result, bail};
use serde_json::Value;
use std::collections::HashMap;

/// Every theme in a file, Limora's own format included. `stem` is the file's
/// name without its extension.
pub fn parse(text: &str, stem: &str) -> Result<Vec<Entry>> {
    let text = text.trim_start_matches('\u{feff}');
    if strip_comments(text).trim_start().starts_with('{') {
        let value = file::json_of(text)?;
        if value.get("tokenColors").is_some() || value.get("colors").is_some() {
            return Ok(vec![named(vscode(&value), stem)?]);
        }
        if value.get("brightBlack").is_some() {
            return Ok(vec![named(windows_terminal(&value), stem)?]);
        }
        return file::parse(&value, stem);
    }
    let draft = [ghostty, base16, warp, alacritty, kitty]
        .into_iter()
        .map(|read| read(text))
        .find(|draft| !draft.is_empty())
        .unwrap_or_default();
    Ok(vec![named(draft, stem)?])
}

fn named(mut draft: Draft, stem: &str) -> Result<Entry> {
    if draft.is_empty() {
        bail!("no colors found");
    }
    draft.name = clean_name(&draft.name);
    if draft.name.is_empty() {
        draft.name = clean_name(stem);
    }
    draft.author = clean_name(&draft.author);
    Ok(draft.into())
}

/// `#rrggbb`, `rrggbb`, `0xrrggbb` or `#rgb`, quoted or not.
pub fn hex(value: &str) -> Option<u32> {
    let value = value.trim().trim_matches(['"', '\'']);
    let digits = value
        .strip_prefix('#')
        .or_else(|| value.strip_prefix("0x"))
        .unwrap_or(value);
    if !digits.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let number = u32::from_str_radix(digits, 16).ok()?;
    match digits.len() {
        6 => Some(number),
        3 => {
            let (r, g, b) = ((number >> 8) & 0xf, (number >> 4) & 0xf, number & 0xf);
            Some(((r * 17) << 16) | ((g * 17) << 8) | (b * 17))
        }
        _ => None,
    }
}

/// JSON without the comments and trailing commas VS Code allows, every
/// character left on its line so errors still point at it.
pub fn strip_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    // Where the last comma is, while only blanks follow it.
    let mut comma = None;
    while let Some(char) = chars.next() {
        match (char, chars.peek()) {
            ('"', _) => {
                comma = None;
                out.push(char);
                while let Some(char) = chars.next() {
                    out.push(char);
                    match char {
                        '\\' => out.extend(chars.next()),
                        '"' => break,
                        _ => {}
                    }
                }
            }
            ('/', Some('/')) => while chars.next_if(|char| *char != '\n').is_some() {},
            ('/', Some('*')) => {
                chars.next();
                let mut last = ' ';
                for char in chars.by_ref() {
                    if char == '\n' {
                        out.push('\n');
                    }
                    if last == '*' && char == '/' {
                        break;
                    }
                    last = char;
                }
            }
            (',', _) => {
                comma = Some(out.len());
                out.push(char);
            }
            _ => {
                if matches!(char, '}' | ']')
                    && let Some(at) = comma
                {
                    out.replace_range(at..=at, " ");
                }
                if !char.is_whitespace() {
                    comma = None;
                }
                out.push(char);
            }
        }
    }
    out
}

/// `key = value` lines: `background`, `foreground`, `cursor-color`,
/// `selection-background` and `palette = N=#rrggbb`.
fn ghostty(text: &str) -> Draft {
    let mut draft = Draft::default();
    for line in text.lines().map(str::trim) {
        // A section is TOML, which also has `background = …` lines.
        if line.starts_with('[') {
            return Draft::default();
        }
        let Some((key, value)) = line.split_once('=').filter(|_| !line.starts_with('#')) else {
            continue;
        };
        let value = value.trim();
        match key.trim() {
            "palette" => {
                if let Some((index, color)) = value.split_once('=')
                    && let Ok(index @ 0..16) = index.trim().parse::<usize>()
                {
                    draft.ansi[index] = hex(color).or(draft.ansi[index]);
                }
            }
            "background" => draft.background = hex(value).or(draft.background),
            "foreground" => draft.foreground = hex(value).or(draft.foreground),
            "cursor-color" => draft.cursor = hex(value).or(draft.cursor),
            "selection-background" => draft.selection = hex(value).or(draft.selection),
            _ => {}
        }
    }
    draft
}

/// `key value` lines: `background`, `cursor`, `selection_background` and
/// `color0` to `color15`; `## name:` and `## author:` head shared themes.
fn kitty(text: &str) -> Draft {
    let mut draft = Draft::default();
    for line in text.lines().map(str::trim) {
        if let Some(about) = line.strip_prefix("##") {
            match about
                .split_once(':')
                .map(|(key, value)| (key.trim(), value))
            {
                Some(("name", name)) => draft.name = name.to_owned(),
                Some(("author", author)) => draft.author = author.to_owned(),
                _ => {}
            }
            continue;
        }
        let Some((key, value)) = line.split_once(char::is_whitespace) else {
            continue;
        };
        let Some(color) = hex(value) else {
            continue;
        };
        match key {
            "background" => draft.background = Some(color),
            "foreground" => draft.foreground = Some(color),
            "cursor" => draft.cursor = Some(color),
            "selection_background" => draft.selection = Some(color),
            _ => {
                if let Some(Ok(index @ 0..16)) = key.strip_prefix("color").map(str::parse::<usize>)
                {
                    draft.ansi[index] = Some(color);
                }
            }
        }
    }
    draft
}

/// `[colors.primary]`, `[colors.normal]` and the like.
fn alacritty(text: &str) -> Draft {
    let mut section = String::new();
    let mut values = HashMap::new();
    for line in text.lines().map(str::trim) {
        if let Some(name) = line
            .strip_prefix('[')
            .and_then(|line| line.split(']').next())
        {
            section = name.trim().to_owned();
        } else if let Some((key, value)) = line.split_once('=')
            && !line.starts_with('#')
            && let Some(quoted) = value.trim().split(['"', '\'']).nth(1)
        {
            values.insert(format!("{section}.{}", key.trim()), quoted.to_owned());
        }
    }
    let color = |key: &str| values.get(key).and_then(|value| hex(value));
    let mut draft = Draft {
        background: color("colors.primary.background"),
        foreground: color("colors.primary.foreground"),
        cursor: color("colors.cursor.cursor"),
        selection: color("colors.selection.background"),
        ..Draft::default()
    };
    for (index, ansi) in ANSI.iter().enumerate() {
        draft.ansi[index] = color(&format!("colors.normal.{ansi}"));
        draft.ansi[index + 8] = color(&format!("colors.bright.{ansi}"));
    }
    draft
}

/// Nested `key: value` lines as dotted paths, enough for theme files.
fn flat_yaml(text: &str) -> HashMap<String, String> {
    let mut path: Vec<(usize, String)> = Vec::new();
    let mut values = HashMap::new();
    for raw in text.lines() {
        let line = match raw.find(" #") {
            Some(at) => &raw[..at],
            None => raw,
        };
        let content = line.trim();
        if content.is_empty() || content.starts_with('#') || content == "---" {
            continue;
        }
        let indent = line.len() - line.trim_start().len();
        let Some((key, value)) = content.split_once(':') else {
            continue;
        };
        while path.last().is_some_and(|(depth, _)| *depth >= indent) {
            path.pop();
        }
        let key = key.trim().trim_matches(['"', '\'']).to_owned();
        let value = value.trim();
        if value.is_empty() {
            path.push((indent, key));
            continue;
        }
        let full = path
            .iter()
            .map(|(_, part)| part.as_str())
            .chain([key.as_str()])
            .collect::<Vec<_>>()
            .join(".");
        values.insert(full, value.trim_matches(['"', '\'']).to_owned());
    }
    values
}

/// `background`, `foreground`, `accent` and
/// `terminal_colors: {normal: {black..white}, bright: {...}}`.
fn warp(text: &str) -> Draft {
    let values = flat_yaml(text);
    let color = |key: &str| values.get(key).and_then(|value| hex(value));
    let accent = color("accent");
    let mut draft = Draft {
        name: values.get("name").cloned().unwrap_or_default(),
        background: color("background"),
        foreground: color("foreground"),
        accent,
        cursor: color("cursor").or(accent),
        selection: color("selection"),
        ..Draft::default()
    };
    for (index, ansi) in ANSI.iter().enumerate() {
        draft.ansi[index] = color(&format!("terminal_colors.normal.{ansi}"));
        draft.ansi[index + 8] = color(&format!("terminal_colors.bright.{ansi}"));
    }
    draft
}

/// `base00` to `base0F`, at the top or under `palette:`.
fn base16(text: &str) -> Draft {
    let values = flat_yaml(text);
    let base = |slot: &str| {
        [format!("base{slot}"), format!("palette.base{slot}")]
            .iter()
            .find_map(|key| values.get(key).and_then(|value| hex(value)))
    };
    let of = |keys: [&str; 2]| keys.iter().find_map(|key| values.get(*key)).cloned();
    if base("00").is_none() || base("05").is_none() {
        return Draft::default();
    }
    let normal = ["00", "08", "0B", "0A", "0D", "0E", "0C", "05"].map(base);
    let mut draft = Draft {
        name: of(["name", "scheme"]).unwrap_or_default(),
        author: values.get("author").cloned().unwrap_or_default(),
        background: base("00"),
        foreground: base("05"),
        accent: base("0D"),
        cursor: base("05"),
        selection: base("02"),
        ..Draft::default()
    };
    for (index, color) in normal.into_iter().enumerate() {
        draft.ansi[index] = color;
        draft.ansi[index + 8] = color;
    }
    draft.ansi[8] = base("03");
    draft.ansi[15] = base("07");
    for (slot, key) in [
        (Slot::Str, "0B"),
        (Slot::Number, "09"),
        (Slot::Constant, "09"),
        (Slot::Keyword, "0E"),
        (Slot::Function, "0D"),
        (Slot::TypeName, "0A"),
    ] {
        draft.set(slot, base(key));
    }
    draft
}

/// A scheme from Windows Terminal's settings, whose magenta is `purple`.
fn windows_terminal(value: &Value) -> Draft {
    let text = |key: &str| value.get(key).and_then(Value::as_str);
    let color = |key: &str| text(key).and_then(hex);
    let mut draft = Draft {
        name: text("name").unwrap_or_default().to_owned(),
        background: color("background"),
        foreground: color("foreground"),
        cursor: color("cursorColor"),
        selection: color("selectionBackground"),
        ..Draft::default()
    };
    for (index, ansi) in ANSI.iter().enumerate() {
        let ansi = if *ansi == "magenta" { "purple" } else { ansi };
        draft.ansi[index] = color(ansi);
        draft.ansi[index + 8] = color(&format!("bright{}{}", ansi[..1].to_uppercase(), &ansi[1..]));
    }
    draft
}

/// A VS Code colour theme: the editor's and terminal's colours, and the
/// token colours for the scopes Limora tells apart.
fn vscode(value: &Value) -> Draft {
    let colors = value.get("colors");
    let raw = |key: &str| colors.and_then(|colors| colors.get(key)?.as_str());
    let light = value
        .get("type")
        .and_then(Value::as_str)
        .map(|kind| kind.contains("light"));
    // VS Code's own editor, under a background with an alpha.
    let plain = if light == Some(true) {
        0xffffff
    } else {
        0x1e1e1e
    };
    let background = raw("editor.background").and_then(|value| blended(value, plain));
    // Colours with an alpha are painted over the editor.
    let over = background.unwrap_or(plain);
    let color = |key: &str| blended(raw(key)?, over);
    let text = |key: &str| {
        let text = value.get(key).and_then(Value::as_str);
        text.unwrap_or_default().to_owned()
    };
    let mut draft = Draft {
        name: text("name"),
        author: text("author"),
        light,
        background,
        foreground: color("editor.foreground").or_else(|| color("foreground")),
        accent: [
            "activityBarBadge.background",
            "focusBorder",
            "button.background",
        ]
        .iter()
        .find_map(|key| color(key)),
        cursor: color("editorCursor.foreground"),
        selection: color("editor.selectionBackground"),
        ..Draft::default()
    };
    for (index, ansi) in ANSI.iter().enumerate() {
        let name = format!("{}{}", ansi[..1].to_uppercase(), &ansi[1..]);
        draft.ansi[index] = color(&format!("terminal.ansi{name}"));
        draft.ansi[index + 8] = color(&format!("terminal.ansiBright{name}"));
    }
    let tokens = value.get("tokenColors").and_then(Value::as_array);
    let scope = |wanted: &[&str]| {
        wanted.iter().find_map(|wanted| {
            // A later rule for the same scope wins.
            tokens?.iter().rev().find_map(|rule| {
                let scopes: Vec<&str> = match rule.get("scope")? {
                    Value::String(scopes) => scopes.split(',').map(str::trim).collect(),
                    Value::Array(scopes) => scopes.iter().filter_map(Value::as_str).collect(),
                    _ => return None,
                };
                let color = rule.get("settings")?.get("foreground")?.as_str()?;
                scopes
                    .contains(wanted)
                    .then(|| blended(color, over))
                    .flatten()
            })
        })
    };
    for (slot, scopes) in [
        (Slot::Comment, &["comment"][..]),
        (Slot::Str, &["string", "string.quoted"]),
        (Slot::Number, &["constant.numeric", "constant"]),
        (Slot::Keyword, &["keyword", "keyword.control", "storage"]),
        (
            Slot::Function,
            &["entity.name.function", "support.function", "entity.name"],
        ),
        (
            Slot::TypeName,
            &[
                "entity.name.type",
                "support.type",
                "support.class",
                "storage.type",
            ],
        ),
        (Slot::Constant, &["constant.language", "constant"]),
    ] {
        draft.set(slot, scope(scopes));
    }
    // A theme without terminal colours still has these in its syntax.
    for (index, slot) in [
        (2, Slot::Str),
        (3, Slot::Number),
        (4, Slot::Function),
        (5, Slot::Keyword),
        (6, Slot::TypeName),
    ] {
        draft.ansi[index] = draft.ansi[index].or(draft.slots[slot as usize]);
    }
    // The kept file has no `type`; its background says it is light.
    if light == Some(true) && !draft.is_empty() {
        draft.background = Some(over);
    }
    draft
}

/// `#rgb`, `#rrggbb`, or either with an alpha, painted on `over`.
fn blended(value: &str, over: u32) -> Option<u32> {
    let digits = value.trim().strip_prefix('#')?;
    if !digits.is_ascii() {
        return None;
    }
    let (color, alpha) = match digits.len() {
        4 => (&digits[..3], digits[3..].repeat(2)),
        8 => (&digits[..6], digits[6..].to_owned()),
        _ => (digits, "ff".to_owned()),
    };
    let alpha = u8::from_str_radix(&alpha, 16).ok()?;
    Some(mix(over, hex(color)?, f32::from(alpha) / 255.))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(text: &str) -> Draft {
        let mut entries = parse(text, "file").unwrap();
        assert_eq!(entries.len(), 1);
        entries.remove(0).draft
    }

    #[test]
    fn reads_a_ghostty_config() {
        let draft = one(
            "# theme\nfont-size = 13\nbackground = #1d1f21\nforeground=c5c8c6\n\
             cursor-color = #fff\nselection-background = #373b41\n\
             palette = 0=#282a2e\npalette = 15 = #eaeaea\npalette = 16=#000000\n",
        );
        assert_eq!(draft.name, "file");
        assert_eq!(draft.background, Some(0x1d1f21));
        assert_eq!(draft.foreground, Some(0xc5c8c6));
        assert_eq!(draft.cursor, Some(0xffffff));
        assert_eq!(draft.selection, Some(0x373b41));
        assert_eq!(draft.ansi[0], Some(0x282a2e));
        assert_eq!(draft.ansi[15], Some(0xeaeaea));
        assert!(parse("font-size = 13\n", "x").is_err());
    }

    #[test]
    fn reads_a_kitty_theme() {
        let draft = one(
            "## name: Kitty Night\n## author: Someone\n# a comment\nbackground   #101112\n\
             foreground #ddd\nselection_background #334455\ncolor1 #ff0000\ncolor12 #0000ff\n\
             color16 #123456\nfont_size 12\n",
        );
        assert_eq!(
            (draft.name.as_str(), draft.author.as_str()),
            ("Kitty Night", "Someone")
        );
        assert_eq!(draft.background, Some(0x101112));
        assert_eq!(draft.foreground, Some(0xdddddd));
        assert_eq!(draft.selection, Some(0x334455));
        assert_eq!(
            (draft.ansi[1], draft.ansi[12]),
            (Some(0xff0000), Some(0x0000ff))
        );
    }

    #[test]
    fn reads_an_alacritty_theme() {
        let draft = one(
            "[colors.primary]\nbackground = '#101112' # night\nforeground = \"0xdddddd\"\n\
             [colors.normal]\nred = \"#ff0000\"\n[colors.bright]\nred = \"#ff8888\"\n\
             [colors.selection]\nbackground = \"#334455\"\n",
        );
        assert_eq!(draft.background, Some(0x101112));
        assert_eq!(draft.foreground, Some(0xdddddd));
        assert_eq!(
            (draft.ansi[1], draft.ansi[9]),
            (Some(0xff0000), Some(0xff8888))
        );
        assert_eq!(draft.selection, Some(0x334455));
    }

    #[test]
    fn reads_a_warp_theme() {
        let draft = one("\
name: Solarized   # a comment
accent: '#268bd2'
background: \"#002b36\"
foreground: '#839496'
details: darker
terminal_colors:
  bright:
    black: '#073642'
    white: '#fdf6e3'
  normal:
    black: '#002b36'
    red: '#dc322f'
    white: '#eee8d5'
");
        assert_eq!(draft.name, "Solarized");
        assert_eq!(draft.background, Some(0x002b36));
        assert_eq!(draft.foreground, Some(0x839496));
        assert_eq!(draft.cursor, Some(0x268bd2));
        assert_eq!(draft.ansi[0], Some(0x002b36));
        assert_eq!(draft.ansi[1], Some(0xdc322f));
        assert_eq!(draft.ansi[7], Some(0xeee8d5));
        assert_eq!(draft.ansi[8], Some(0x073642));
        assert_eq!(draft.ansi[15], Some(0xfdf6e3));
        assert!(parse("details: darker\n", "x").is_err());
    }

    #[test]
    fn reads_base16_old_and_new() {
        let old = one(
            "scheme: \"Old\"\nauthor: \"A\"\nbase00: \"181818\"\nbase05: \"d8d8d8\"\nbase08: \"ab4642\"\nbase0E: \"ba8baf\"\n",
        );
        assert_eq!((old.name.as_str(), old.background), ("Old", Some(0x181818)));
        assert_eq!((old.ansi[1], old.ansi[9]), (Some(0xab4642), Some(0xab4642)));
        assert_eq!(old.slots[Slot::Keyword as usize], Some(0xba8baf));
        let new = one("name: \"New\"\npalette:\n  base00: \"#181818\"\n  base05: \"#d8d8d8\"\n");
        assert_eq!((new.name.as_str(), new.foreground), ("New", Some(0xd8d8d8)));
    }

    #[test]
    fn reads_a_windows_terminal_scheme() {
        let draft = one(
            r##"{"name": "Campbell", "background": "#0C0C0C", "foreground": "#CCCCCC",
                "purple": "#881798", "brightPurple": "#B4009E", "brightBlack": "#767676"}"##,
        );
        assert_eq!(
            (draft.name.as_str(), draft.background),
            ("Campbell", Some(0x0c0c0c))
        );
        assert_eq!(
            (draft.ansi[5], draft.ansi[13]),
            (Some(0x881798), Some(0xb4009e))
        );
    }

    #[test]
    fn reads_a_vs_code_theme_with_comments_and_alpha() {
        let draft = one(r##"// A theme
            {
                "name": "Code", "type": "dark",
                "colors": {
                    "editor.background": "#000000", /* black */
                    "editor.foreground": "#eeeeee",
                    "editor.selectionBackground": "#ffffff80",
                    "terminal.ansiBrightRed": "#ff0000",
                },
                "tokenColors": [
                    {"scope": "comment, punctuation", "settings": {"foreground": "#777777"}},
                    {"scope": ["keyword"], "settings": {"foreground": "#aa00aa"}},
                    {"scope": "keyword", "settings": {"foreground": "#cc00cc"}},
                    {"settings": {"foreground": "#123456"}},
                ],
            }"##);
        assert_eq!((draft.name.as_str(), draft.background), ("Code", Some(0)));
        assert_eq!(draft.selection, Some(0x808080));
        assert_eq!(draft.ansi[9], Some(0xff0000));
        assert_eq!(draft.slots[Slot::Comment as usize], Some(0x777777));
        assert_eq!(draft.slots[Slot::Keyword as usize], Some(0xcc00cc));
        // Its keywords stand in for the magenta it leaves out.
        assert_eq!(draft.ansi[5], Some(0xcc00cc));
    }

    #[test]
    fn a_vs_code_background_may_have_an_alpha_or_be_left_out() {
        let of = |colors: &str| {
            one(&format!(
                "{{\"type\": \"light\", \"colors\": {{{colors}}}}}"
            ))
        };
        let solid = of(r##""editor.background": "#fdf6e3ff""##);
        assert_eq!(solid.background, Some(0xfdf6e3));
        let clear = of(r##""editor.background": "#0000""##);
        assert_eq!(clear.background, Some(0xffffff));
        let none = of(r##""focusBorder": "#0000ff""##);
        assert_eq!(none.background, Some(0xffffff));
    }

    #[test]
    fn comments_go_and_strings_stay() {
        let text = "{\"a\": \"// not, ]\", // gone\n \"b\": [1, 2,\n], /* two\nlines */ }";
        let clean = strip_comments(text);
        let value: Value = serde_json::from_str(&clean).unwrap();
        assert_eq!(value["a"], "// not, ]");
        assert_eq!(value["b"].as_array().map(Vec::len), Some(2));
        assert_eq!(clean.lines().count(), text.lines().count());
    }

    #[test]
    fn hostile_text_is_an_error_not_a_panic() {
        for text in [
            "",
            "{",
            "{}",
            "[]",
            "{\"colors\": 3}",
            "{\"themes\": {}}",
            "\u{0}\u{1}",
            "base00: é",
            "{\"colors\": {\"editor.background\": \"#é1\"}}",
            "{\"a\": \"\\",
            "/*",
            "{\"ansi\": [1]}",
        ] {
            assert!(parse(text, "x").is_err(), "{text:?}");
        }
    }
}
