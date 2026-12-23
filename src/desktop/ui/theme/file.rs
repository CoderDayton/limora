//! Limora's theme files, which built-in themes use too. `docs/themes.md`
//! describes the format.
use super::{
    foreign::{hex, strip_comments},
    palette::{Draft, Slot, Theme},
};
use anyhow::{Context as _, Result, anyhow, bail};
use serde_json::{Map, Value, json};

const NAME_MAX: usize = 60;
/// Themes in one file.
const FAMILY_MAX: usize = 64;
pub const ANSI: [&str; 8] = [
    "black", "red", "green", "yellow", "blue", "magenta", "cyan", "white",
];

/// One theme of a file, and the theme it extends.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub draft: Draft,
    pub extends: Option<String>,
}

impl From<Draft> for Entry {
    fn from(draft: Draft) -> Self {
        Self {
            draft,
            extends: None,
        }
    }
}

/// A name fit for a card: one line, no control characters, not too long.
pub fn clean_name(name: &str) -> String {
    name.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .filter(|char| !char.is_control())
        .take(NAME_MAX)
        .collect()
}

pub fn json_of(text: &str) -> Result<Value> {
    serde_json::from_str(&strip_comments(text)).map_err(|error| anyhow!("{error}"))
}

/// The themes in a Limora theme file. `stem` names one that names itself not.
pub fn parse(value: &Value, stem: &str) -> Result<Vec<Entry>> {
    let file = value
        .as_object()
        .context("a theme file is one { … } object")?;
    let Some(themes) = file.get("themes") else {
        return Ok(vec![entry(file, "", stem)?]);
    };
    let themes = themes.as_array().context("“themes” is a list")?;
    if themes.len() > FAMILY_MAX {
        bail!("more than {FAMILY_MAX} themes in one file");
    }
    let author = text(file, "author")?.unwrap_or_default();
    for key in file.keys() {
        if !["themes", "author", "$schema"].contains(&key.as_str()) {
            bail!("“{key}” belongs inside a theme when the file has a “themes” list");
        }
    }
    themes
        .iter()
        .enumerate()
        .map(|(index, theme)| {
            let theme = theme
                .as_object()
                .with_context(|| format!("theme {} is not an object", index + 1))?;
            let name =
                text(theme, "name")?.with_context(|| format!("theme {} has no name", index + 1))?;
            entry(theme, author, name).with_context(|| format!("“{}”", clean_name(name)))
        })
        .collect()
}

fn entry(theme: &Map<String, Value>, author: &str, stem: &str) -> Result<Entry> {
    let name = clean_name(text(theme, "name")?.unwrap_or(stem));
    if name.is_empty() {
        bail!("the theme has no name");
    }
    let mut draft = Draft {
        name,
        author: clean_name(text(theme, "author")?.unwrap_or(author)),
        ..Draft::default()
    };
    let mut extends = None;
    for (key, value) in theme {
        match key.as_str() {
            "name" | "author" | "$schema" => {}
            "extends" => extends = text(theme, "extends")?.map(clean_name),
            "background" => draft.background = Some(color(key, value)?),
            "foreground" => draft.foreground = Some(color(key, value)?),
            "accent" => draft.accent = Some(color(key, value)?),
            "cursor" => draft.cursor = Some(color(key, value)?),
            "selection" => draft.selection = Some(color(key, value)?),
            "ansi" => draft.ansi = ansi(value)?,
            "ui" | "syntax" => {
                let colors = value
                    .as_object()
                    .with_context(|| format!("“{key}” is an object"))?;
                for (name, value) in colors {
                    let path = format!("{key}.{name}");
                    let (slot, ..) = Slot::ALL
                        .iter()
                        .find(|(_, section, slot)| section == key && slot == name)
                        .with_context(|| format!("“{path}” is not a color Limora has"))?;
                    draft.set(*slot, Some(color(&path, value)?));
                }
            }
            _ => bail!("“{key}” is not a theme setting"),
        }
    }
    if draft.is_empty() && extends.is_none() {
        bail!("no colors found");
    }
    Ok(Entry { draft, extends })
}

fn text<'a>(object: &'a Map<String, Value>, key: &str) -> Result<Option<&'a str>> {
    object
        .get(key)
        .map(|value| value.as_str().with_context(|| format!("“{key}” is text")))
        .transpose()
}

fn color(key: &str, value: &Value) -> Result<u32> {
    value
        .as_str()
        .and_then(hex)
        .with_context(|| format!("“{key}” is not a color like #1d1e22"))
}

/// Eight or sixteen colours in order, or by name (`red`, `bright_red`).
fn ansi(value: &Value) -> Result<[Option<u32>; 16]> {
    let mut ansi = [None; 16];
    match value {
        Value::Array(colors) => {
            if ![8, 16].contains(&colors.len()) {
                bail!("“ansi” lists 8 or 16 colors, not {}", colors.len());
            }
            for (index, value) in colors.iter().enumerate() {
                ansi[index] = Some(color(&format!("ansi {index}"), value)?);
            }
        }
        Value::Object(colors) => {
            for (name, value) in colors {
                let (plain, bright) = match name.strip_prefix("bright_") {
                    Some(plain) => (plain, 8),
                    None => (name.as_str(), 0),
                };
                let index = ANSI
                    .iter()
                    .position(|known| *known == plain)
                    .with_context(|| format!("“ansi.{name}” is not a terminal color"))?;
                ansi[index + bright] = Some(color(&format!("ansi.{name}"), value)?);
            }
        }
        _ => bail!("“ansi” is a list or an object"),
    }
    Ok(ansi)
}

fn show(color: u32) -> Value {
    format!("#{color:06x}").into()
}

/// A theme file with what `entry` names.
pub fn write(entry: &Entry) -> String {
    let draft = &entry.draft;
    let mut file = Map::new();
    file.insert("name".into(), draft.name.clone().into());
    if let Some(base) = &entry.extends {
        file.insert("extends".into(), base.clone().into());
    }
    if !draft.author.is_empty() {
        file.insert("author".into(), draft.author.clone().into());
    }
    for (key, value) in [
        ("background", draft.background),
        ("foreground", draft.foreground),
        ("accent", draft.accent),
        ("cursor", draft.cursor),
        ("selection", draft.selection),
    ] {
        if let Some(value) = value {
            file.insert(key.into(), show(value));
        }
    }
    let named: Map<String, Value> = draft
        .ansi
        .iter()
        .enumerate()
        .filter_map(|(index, color)| {
            let bright = if index < 8 { "" } else { "bright_" };
            Some((format!("{bright}{}", ANSI[index % 8]), show((*color)?)))
        })
        .collect();
    if !named.is_empty() {
        file.insert("ansi".into(), named.into());
    }
    for section in ["ui", "syntax"] {
        let colors: Map<String, Value> = Slot::ALL
            .iter()
            .filter(|(_, own, _)| *own == section)
            .filter_map(|(slot, _, key)| {
                Some(((*key).to_owned(), show(draft.slots[*slot as usize]?)))
            })
            .collect();
        if !colors.is_empty() {
            file.insert(section.into(), colors.into());
        }
    }
    format!("{:#}\n", json!(file))
}

/// What a file must name to paint `theme` again. A colour that would be
/// worked out the same is left out, so it follows the ones it comes from.
pub fn draft_of(theme: &Theme, name: &str) -> Draft {
    let terminal = &theme.terminal;
    let mut draft = Draft {
        name: name.to_owned(),
        background: Some(terminal.background),
        foreground: Some(terminal.foreground),
        accent: Some(theme.get(Slot::Accent)),
        cursor: Some(terminal.cursor),
        selection: Some(terminal.selection),
        ansi: terminal.ansi.map(Some),
        ..Draft::default()
    };
    // Comments follow the muted text, so what is left out is settled twice.
    for _ in 0..2 {
        let built = draft.build();
        for &(slot, ..) in Slot::ALL {
            if built.get(slot) != theme.get(slot) {
                draft.set(slot, Some(theme.get(slot)));
            }
        }
    }
    draft
}

/// A new theme's file: `theme`'s colours, and what else can be set.
pub fn starter(theme: &Theme, name: &str) -> String {
    let mut text = String::from(
        "// Save this file to see a change. Colors left out are worked out from the rest.\n",
    );
    for section in ["ui", "syntax"] {
        let keys: Vec<&str> = Slot::ALL
            .iter()
            .filter(|(_, own, _)| *own == section)
            .map(|(.., key)| *key)
            .collect();
        for (index, keys) in keys.chunks(8).enumerate() {
            let lead = if index == 0 {
                format!("\"{section}\" can set")
            } else {
                "  ".into()
            };
            text += &format!("// {lead} {}\n", keys.join(", "));
        }
    }
    text + &write(&draft_of(theme, name).into())
}
