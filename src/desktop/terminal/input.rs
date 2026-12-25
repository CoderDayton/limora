use super::*;
use crate::desktop::platform::keys::{MAC, held, keys};
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use std::ops::Range;

/// Up or Down once per row; empty when the program has just left the full
/// screen, so none reach the shell.
pub(super) fn arrow_keys(mirror: &Mirror, rows: isize) -> Result<Vec<u8>> {
    let Some(engine) = mirror.engine() else {
        return Ok(Vec::new());
    };
    if !engine.alternate_scroll()? {
        return Ok(Vec::new());
    }
    let code = if rows < 0 { KeyCode::Up } else { KeyCode::Down };
    let key = presentation::encode_key(engine, KeyEvent::new(code, KeyModifiers::NONE))?;
    Ok(key.repeat(rows.unsigned_abs()))
}

impl TerminalView {
    pub(crate) fn key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = &event.keystroke;
        // The app's shortcuts; a terminal program never sees them.
        let command = match shortcut(key, cx) {
            Some(Shortcut::Find) => {
                self.open_find(window, cx);
                cx.stop_propagation();
                return;
            }
            Some(Shortcut::Pane(command)) => Some(command),
            None => None,
        };
        // Ctrl+C is the program's, so elsewhere than on a Mac these take Shift.
        if command.is_none() && held(key.modifiers) && (MAC || key.modifiers.shift) {
            match key.key.as_str() {
                "c" | "C" => {
                    self.copy(cx);
                    cx.stop_propagation();
                    return;
                }
                "v" | "V" => {
                    self.paste(cx);
                    cx.stop_propagation();
                    return;
                }
                _ => {}
            }
        }
        // Legacy terminal encodings cannot carry Ctrl+Tab, so the app can own it.
        let command = command.or_else(|| next_tab(key).then_some(PaneCommand::CycleTab(1)));
        if let Some(command) = command {
            cx.emit(command);
            cx.stop_propagation();
            return;
        }
        // Cmd is never the program's.
        if MAC && key.modifiers.platform {
            return;
        }
        if key.modifiers.shift && matches!(key.key.as_str(), "pageup" | "pagedown") {
            let rows = self.frame.as_ref().map_or(24, |frame| frame.cells.len()) as isize;
            self.scroll_view(if key.key == "pageup" { -rows } else { rows });
            self.selection = None;
            cx.notify();
            cx.stop_propagation();
            return;
        }
        if !self.preedit.is_empty() {
            return;
        }
        let alt_escape = cx.try_global::<Keys>().is_none_or(|keys| keys.alt_escape);
        // Printable text is committed by the platform input handler, including
        // IME and the characters a Mac types with Option.
        if key
            .key_char
            .as_ref()
            .is_some_and(|text| text.chars().all(|ch| !ch.is_control()))
            && !key.modifiers.control
            && (!key.modifiers.alt || MAC && !alt_escape)
            && !key.modifiers.platform
        {
            return;
        }
        let code = match key.key.as_str() {
            "enter" => KeyCode::Enter,
            "backspace" => KeyCode::Backspace,
            "delete" => KeyCode::Delete,
            "escape" => KeyCode::Esc,
            "tab" => KeyCode::Tab,
            "space" => KeyCode::Char(' '),
            "left" => KeyCode::Left,
            "right" => KeyCode::Right,
            "up" => KeyCode::Up,
            "down" => KeyCode::Down,
            "home" => KeyCode::Home,
            "end" => KeyCode::End,
            "pageup" => KeyCode::PageUp,
            "pagedown" => KeyCode::PageDown,
            "insert" => KeyCode::Insert,
            value if value.starts_with('f') && value[1..].parse::<u8>().is_ok() => {
                KeyCode::F(value[1..].parse().unwrap())
            }
            value if value.chars().count() == 1 => KeyCode::Char(value.chars().next().unwrap()),
            _ => return,
        };
        let mut modifiers = KeyModifiers::NONE;
        if key.modifiers.control {
            modifiers |= KeyModifiers::CONTROL;
        }
        if key.modifiers.shift {
            modifiers |= KeyModifiers::SHIFT;
        }
        if key.modifiers.alt {
            modifiers |= KeyModifiers::ALT;
        }
        if key.modifiers.platform {
            modifiers |= KeyModifiers::SUPER;
        }
        let kind = if event.is_held {
            KeyEventKind::Repeat
        } else {
            KeyEventKind::Press
        };
        let event = KeyEvent::new_with_kind(code, modifiers, kind);
        self.send_with(
            move |mirror| match mirror.engine() {
                Some(engine) => presentation::encode_key_with(engine, event, alt_escape),
                None => Ok(Vec::new()),
            },
            cx,
        );
        cx.stop_propagation();
    }
}

/// A recorded shortcut as it is shown and saved, such as `Ctrl+Shift+T`.
pub(crate) fn shortcut_text(keystroke: &gpui::Keystroke) -> String {
    let modifiers = keystroke.modifiers;
    let mut text = String::new();
    for (held, name) in [
        (modifiers.control, "Ctrl+"),
        (modifiers.alt, keys("Option+", "Alt+")),
        (modifiers.shift, "Shift+"),
        (modifiers.platform, keys("Cmd+", "Super+")),
    ] {
        if held {
            text.push_str(name);
        }
    }
    let mut chars = keystroke.key.chars();
    if let Some(first) = chars.next() {
        text.extend(first.to_uppercase());
        text.push_str(chars.as_str());
    }
    text
}

/// What a `keys.*` shortcut does.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Shortcut {
    Pane(PaneCommand),
    /// Find in the terminal; other panes have their own find.
    Find,
}

/// Every rebindable shortcut, by its settings key.
const SHORTCUTS: [(&str, Shortcut); 18] = [
    ("keys.new_tab", Shortcut::Pane(PaneCommand::NewTab)),
    (
        "keys.split_right",
        Shortcut::Pane(PaneCommand::Split { stacked: false }),
    ),
    (
        "keys.split_down",
        Shortcut::Pane(PaneCommand::Split { stacked: true }),
    ),
    ("keys.close_pane", Shortcut::Pane(PaneCommand::ClosePane)),
    (
        "keys.focus_previous",
        Shortcut::Pane(PaneCommand::CyclePane(-1)),
    ),
    ("keys.focus_next", Shortcut::Pane(PaneCommand::CyclePane(1))),
    (
        "keys.previous_tab",
        Shortcut::Pane(PaneCommand::CycleTab(-1)),
    ),
    ("keys.layout", Shortcut::Pane(PaneCommand::ToggleLayout)),
    ("keys.sidebar", Shortcut::Pane(PaneCommand::ToggleSidebar)),
    ("keys.files", Shortcut::Pane(PaneCommand::ToggleFiles)),
    ("keys.find", Shortcut::Find),
    ("keys.zoom_in", Shortcut::Pane(PaneCommand::ZoomIn)),
    ("keys.zoom_out", Shortcut::Pane(PaneCommand::ZoomOut)),
    ("keys.zoom_reset", Shortcut::Pane(PaneCommand::ZoomReset)),
    (
        "keys.terminal_zoom_in",
        Shortcut::Pane(PaneCommand::ZoomTerminal(Some(1))),
    ),
    (
        "keys.terminal_zoom_out",
        Shortcut::Pane(PaneCommand::ZoomTerminal(Some(-1))),
    ),
    (
        "keys.terminal_zoom_reset",
        Shortcut::Pane(PaneCommand::ZoomTerminal(None)),
    ),
    ("keys.settings", Shortcut::Pane(PaneCommand::OpenSettings)),
];

/// A shortcut as modifiers and a lowercase key. GPUI drops Shift from
/// shifted symbols (Ctrl+Shift+[ arrives as Ctrl+{), so those are stored as
/// Shift and the unshifted key, as on a US layout.
#[derive(Debug, PartialEq, Eq)]
struct Chord {
    control: bool,
    alt: bool,
    shift: bool,
    platform: bool,
    key: String,
}

impl Chord {
    fn new(modifiers: gpui::Modifiers, key: &str) -> Self {
        let shifted = "~!@#$%^&*()_+{}|:\"<>?";
        let plain = "`1234567890-=[]\\;',./";
        let mut chars = key.chars();
        let unshifted = match (chars.next(), chars.next()) {
            (Some(ch), None) => shifted.find(ch).and_then(|at| plain[at..].chars().next()),
            _ => None,
        };
        Self {
            control: modifiers.control,
            alt: modifiers.alt,
            shift: modifiers.shift || unshifted.is_some(),
            platform: modifiers.platform,
            key: unshifted.map_or_else(|| key.to_lowercase(), String::from),
        }
    }

    /// A saved shortcut such as `Ctrl+Shift+[` or `Ctrl++`.
    fn parse(text: &str) -> Option<Self> {
        let mut modifiers = gpui::Modifiers::default();
        let mut rest = text.trim();
        loop {
            let held = if let Some(after) = rest.strip_prefix("Ctrl+") {
                modifiers.control = true;
                after
            } else if let Some(after) = rest
                .strip_prefix("Alt+")
                .or_else(|| rest.strip_prefix("Option+"))
            {
                modifiers.alt = true;
                after
            } else if let Some(after) = rest.strip_prefix("Shift+") {
                modifiers.shift = true;
                after
            } else if let Some(after) = rest
                .strip_prefix("Super+")
                .or_else(|| rest.strip_prefix("Cmd+"))
            {
                modifiers.platform = true;
                after
            } else {
                break;
            };
            rest = held;
        }
        (!rest.is_empty()).then(|| Self::new(modifiers, rest))
    }
}

/// The `keys.*` settings, applied at launch and on every change.
struct Keys {
    bindings: Vec<(Chord, Shortcut)>,
    alt_escape: bool,
}

impl gpui::Global for Keys {}

pub(crate) fn set_keys(settings: &settings::Settings, cx: &mut App) {
    let bindings = SHORTCUTS
        .iter()
        .filter_map(|&(name, action)| Some((Chord::parse(&settings.text(name))?, action)))
        .collect();
    cx.set_global(Keys {
        bindings,
        alt_escape: settings.flag("keys.alt_escape"),
    });
}

/// The shortcut bound to `key`. Every pane kind asks this before its own
/// keys, so the shortcuts work in terminals, files and diffs alike.
pub(crate) fn shortcut(key: &gpui::Keystroke, cx: &App) -> Option<Shortcut> {
    let chord = Chord::new(key.modifiers, &key.key);
    let keys = cx.try_global::<Keys>()?;
    keys.bindings
        .iter()
        .find(|(bound, _)| *bound == chord)
        .map(|&(_, action)| action)
}

/// The fixed key for the next tab: Ctrl+Tab, or Cmd+Shift+] on a Mac, where
/// Ctrl is the program's.
fn next_tab(key: &gpui::Keystroke) -> bool {
    if MAC {
        Chord::parse("Cmd+Shift+]") == Some(Chord::new(key.modifiers, &key.key))
    } else {
        key.modifiers.control && !key.modifiers.shift && key.key == "tab"
    }
}

pub(crate) fn pane_shortcut(key: &gpui::Keystroke, cx: &App) -> Option<PaneCommand> {
    match shortcut(key, cx) {
        Some(Shortcut::Pane(command)) => Some(command),
        Some(Shortcut::Find) => None,
        None => (!key.modifiers.alt && next_tab(key)).then_some(PaneCommand::CycleTab(1)),
    }
}

impl EntityInputHandler for TerminalView {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let bytes = utf8_range(&self.preedit, range);
        let start = self.preedit[..bytes.start].encode_utf16().count();
        let end = self.preedit[..bytes.end].encode_utf16().count();
        *actual = Some(start..end);
        Some(self.preedit[bytes].into())
    }
    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.preedit_selection.clone(),
            reversed: false,
        })
    }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        (!self.preedit.is_empty()).then(|| 0..self.preedit.encode_utf16().count())
    }
    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.preedit.clear();
        self.preedit_selection = 0..0;
        cx.notify();
    }
    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let committed = replace_preedit(&self.preedit, range, text);
        self.preedit.clear();
        self.preedit_selection = 0..0;
        self.send(committed.into_bytes(), cx);
    }
    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selection: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let start = range.as_ref().map_or(0, |range| range.start);
        self.preedit = replace_preedit(&self.preedit, range, text);
        let len = self.preedit.encode_utf16().count();
        self.preedit_selection = selection
            .map(|range| {
                start.saturating_add(range.start).min(len)..start.saturating_add(range.end).min(len)
            })
            .unwrap_or(len..len);
        cx.notify();
    }
    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let (col, row, _) = self.frame.as_ref()?.cursor?;
        Some(Bounds::new(
            self.bounds.origin
                + point(
                    px(f32::from(col) * self.cell_width),
                    px(f32::from(row) * self.line_height),
                ),
            size(px(self.cell_width), px(self.line_height)),
        ))
    }
    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        Some(0)
    }
}

// IME ranges use UTF-16. Snap ranges to Unicode scalar boundaries, including
// surrogate pairs, without replacing valid text with replacement characters.
fn utf8_range(text: &str, range: Range<usize>) -> Range<usize> {
    fn offset(text: &str, utf16: usize, round_up: bool) -> usize {
        let mut consumed = 0;
        for (byte, ch) in text.char_indices() {
            if consumed >= utf16 {
                return byte;
            }
            consumed += ch.len_utf16();
            if consumed > utf16 {
                return if round_up { byte + ch.len_utf8() } else { byte };
            }
        }
        text.len()
    }
    let start = offset(text, range.start, false);
    let end = offset(text, range.end.max(range.start), true);
    start..end
}

fn replace_preedit(preedit: &str, range: Option<Range<usize>>, text: &str) -> String {
    let range = range
        .map(|range| utf8_range(preedit, range))
        .unwrap_or(0..preedit.len());
    format!(
        "{}{}{}",
        &preedit[..range.start],
        text,
        &preedit[range.end..]
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ime_updates_replace_utf16_ranges_without_splitting_surrogate_pairs() {
        assert_eq!(replace_preedit("a🙂b", Some(1..3), "界"), "a界b");
        assert_eq!(replace_preedit("a🙂b", Some(2..2), "界"), "a界b");
        assert_eq!(replace_preedit("partial", None, "確定"), "確定");
        assert_eq!(replace_preedit("a🙂", Some(99..100), "b"), "a🙂b");
    }

    fn pressed(modifiers: &str, key: &str) -> Chord {
        let modifiers = gpui::Modifiers {
            control: modifiers.contains('c'),
            alt: modifiers.contains('a'),
            shift: modifiers.contains('s'),
            platform: false,
            function: false,
        };
        Chord::new(modifiers, key)
    }

    #[test]
    fn saved_shortcuts_match_the_keys_gpui_reports() {
        let parse = |text| Chord::parse(text).unwrap();
        // GPUI drops Shift from shifted symbols and keeps it on letters.
        assert_eq!(parse("Ctrl+Shift+["), pressed("c", "{"));
        assert_eq!(parse("Ctrl+Shift+="), pressed("c", "+"));
        assert_eq!(parse("Ctrl+Shift+="), pressed("cs", "="));
        assert_eq!(parse("Ctrl+Shift+0"), pressed("c", ")"));
        assert_eq!(parse("Ctrl+Shift+T"), pressed("cs", "t"));
        assert_eq!(parse("Ctrl+Shift+Tab"), pressed("cs", "tab"));
        assert_eq!(parse("Ctrl++"), pressed("c", "+"));
        assert_eq!(parse("Ctrl+,"), pressed("c", ","));
        assert_eq!(parse("Alt+F5"), pressed("a", "f5"));
        assert_ne!(parse("Ctrl+="), pressed("c", "+"));
        assert_ne!(parse("Ctrl+Shift+T"), pressed("cas", "t"));
        assert_eq!(Chord::parse("Ctrl+"), None);
        assert_eq!(Chord::parse(""), None);
    }

    #[test]
    fn what_the_recorder_saves_matches_the_same_keys() {
        for (modifiers, key) in [("c", "{"), ("cs", "w"), ("c", "+"), ("cs", "tab")] {
            let chord = pressed(modifiers, key);
            let keystroke = gpui::Keystroke {
                modifiers: gpui::Modifiers {
                    control: chord.control,
                    alt: chord.alt,
                    shift: modifiers.contains('s'),
                    platform: false,
                    function: false,
                },
                key: key.into(),
                key_char: None,
            };
            assert_eq!(Chord::parse(&shortcut_text(&keystroke)), Some(chord));
        }
    }

    #[test]
    fn mac_key_names_are_read_too() {
        let parse = |text| Chord::parse(text).unwrap();
        assert_eq!(parse("Cmd+Option+F"), parse("Super+Alt+F"));
    }

    #[test]
    #[cfg(not(target_os = "macos"))]
    fn default_shortcuts_are_the_old_bindings() {
        use crate::desktop::settings::catalog;
        let bound = |name: &str| {
            let item = catalog::item(name).unwrap();
            let text = item.default.value();
            Chord::parse(text.as_str().unwrap()).unwrap()
        };
        let expect = [
            ("keys.new_tab", pressed("cs", "t")),
            ("keys.split_right", pressed("cs", "d")),
            ("keys.split_down", pressed("cs", "s")),
            ("keys.close_pane", pressed("cs", "w")),
            ("keys.focus_previous", pressed("c", "{")),
            ("keys.focus_next", pressed("c", "}")),
            ("keys.previous_tab", pressed("cs", "tab")),
            ("keys.layout", pressed("cs", "l")),
            ("keys.sidebar", pressed("cs", "b")),
            ("keys.files", pressed("cs", "e")),
            ("keys.find", pressed("cs", "f")),
            ("keys.zoom_in", pressed("c", "=")),
            ("keys.zoom_out", pressed("c", "-")),
            ("keys.zoom_reset", pressed("c", "0")),
            ("keys.terminal_zoom_in", pressed("c", "+")),
            ("keys.terminal_zoom_out", pressed("c", "_")),
            ("keys.terminal_zoom_reset", pressed("c", ")")),
            ("keys.settings", pressed("c", ",")),
        ];
        assert_eq!(expect.len(), SHORTCUTS.len());
        for ((name, chord), (listed, _)) in expect.into_iter().zip(SHORTCUTS) {
            assert_eq!(name, listed);
            assert_eq!(bound(name), chord, "{name}");
        }
    }
}
