use super::*;
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use std::ops::Range;

impl TerminalView {
    pub(super) fn key_down(
        &mut self,
        event: &KeyDownEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = &event.keystroke;
        if let Some(command) = close_pane(key, cx) {
            cx.emit(command);
            cx.stop_propagation();
            return;
        }
        // The window zooms on these; a terminal program never sees them.
        if let Some(command) = zoom_command(key) {
            cx.emit(command);
            cx.stop_propagation();
            return;
        }
        if key.modifiers.control && key.modifiers.shift {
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
                key => {
                    if let Some(command) = pane_command(key) {
                        cx.emit(command);
                        cx.stop_propagation();
                        return;
                    }
                }
            }
        }
        if let Some(command) = cycle_pane(key) {
            cx.emit(command);
            cx.stop_propagation();
            return;
        }
        // Legacy terminal encodings cannot carry Ctrl+Tab, so the app can own it.
        if key.modifiers.control && !key.modifiers.shift && key.key == "tab" {
            cx.emit(PaneCommand::CycleTab(1));
            cx.stop_propagation();
            return;
        }
        if key.modifiers.shift && matches!(key.key.as_str(), "pageup" | "pagedown") {
            let rows = self.frame.as_ref().map_or(24, |frame| frame.cells.len()) as isize;
            if let Some(engine) = self.client.engine_mut() {
                engine.scroll_view(if key.key == "pageup" { -rows } else { rows });
            }
            self.selection = None;
            self.stale = true;
            cx.notify();
            cx.stop_propagation();
            return;
        }
        if !self.preedit.is_empty() {
            return;
        }
        // Printable text is committed by the platform input handler, including IME.
        if key
            .key_char
            .as_ref()
            .is_some_and(|text| text.chars().all(|ch| !ch.is_control()))
            && !key.modifiers.control
            && !key.modifiers.alt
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
        if let Some(engine) = self.client.engine() {
            let kind = if event.is_held {
                KeyEventKind::Repeat
            } else {
                KeyEventKind::Press
            };
            match presentation::encode_key(engine, KeyEvent::new_with_kind(code, modifiers, kind)) {
                Ok(bytes) => self.send(bytes, cx),
                Err(error) => {
                    self.error = Some(error.to_string());
                    cx.notify();
                }
            }
        }
        cx.stop_propagation();
    }
}

/// Ctrl+=, Ctrl+- and Ctrl+0 zoom the window in, out and back. With Shift
/// they zoom only the terminal text; shifted keys can arrive as `+`, `_`
/// and `)`.
pub(super) fn zoom_command(key: &gpui::Keystroke) -> Option<PaneCommand> {
    if !key.modifiers.control || key.modifiers.alt {
        return None;
    }
    let shift = key.modifiers.shift;
    Some(match key.key.as_str() {
        "+" => PaneCommand::ZoomTerminal(Some(1)),
        "_" => PaneCommand::ZoomTerminal(Some(-1)),
        ")" => PaneCommand::ZoomTerminal(None),
        "=" if shift => PaneCommand::ZoomTerminal(Some(1)),
        "-" if shift => PaneCommand::ZoomTerminal(Some(-1)),
        "0" if shift => PaneCommand::ZoomTerminal(None),
        "=" => PaneCommand::ZoomIn,
        "-" => PaneCommand::ZoomOut,
        "0" => PaneCommand::ZoomReset,
        _ => return None,
    })
}

/// A recorded shortcut as it is shown and saved, such as `Ctrl+Shift+T`.
pub(crate) fn shortcut_text(keystroke: &gpui::Keystroke) -> String {
    let modifiers = keystroke.modifiers;
    let mut text = String::new();
    for (held, name) in [
        (modifiers.control, "Ctrl+"),
        (modifiers.alt, "Alt+"),
        (modifiers.shift, "Shift+"),
        (modifiers.platform, "Super+"),
    ] {
        if held {
            text.push_str(name);
        }
    }
    let key = &keystroke.key;
    let mut chars = key.chars();
    match (chars.next(), chars.next()) {
        (Some(only), None) => text.extend(only.to_uppercase()),
        _ => {
            let mut chars = key.chars();
            if let Some(first) = chars.next() {
                text.extend(first.to_uppercase());
                text.push_str(chars.as_str());
            }
        }
    }
    text
}

/// The shortcut that closes the focused pane, as the settings hold it.
struct CloseKey(String);

impl gpui::Global for CloseKey {}

pub(crate) fn set_close_key(shortcut: String, cx: &mut App) {
    cx.set_global(CloseKey(shortcut));
}

/// Close-pane when `key` is its shortcut. Every pane kind asks this before
/// its own keys, so it works in terminals, files and diffs alike.
pub(super) fn close_pane(key: &gpui::Keystroke, cx: &App) -> Option<PaneCommand> {
    let shortcut = cx.try_global::<CloseKey>()?;
    (shortcut_text(key) == shortcut.0).then_some(PaneCommand::ClosePane)
}

/// The workspace shortcut on Ctrl+Shift+`key`.
/// Ctrl+Shift+[ and ]. GPUI folds Shift into bracket keys, so they arrive
/// as Ctrl+{ and Ctrl+}.
pub(super) fn cycle_pane(key: &gpui::Keystroke) -> Option<PaneCommand> {
    let step = match key.key.as_str() {
        "{" => -1,
        "}" => 1,
        _ => return None,
    };
    (key.modifiers.control && !key.modifiers.alt).then_some(PaneCommand::CyclePane(step))
}

pub(super) fn pane_command(key: &str) -> Option<PaneCommand> {
    Some(match key.to_lowercase().as_str() {
        "t" => PaneCommand::NewTab,
        "b" => PaneCommand::ToggleSidebar,
        "e" => PaneCommand::ToggleFiles,
        "tab" => PaneCommand::CycleTab(-1),
        "d" => PaneCommand::Split { stacked: false },
        "s" => PaneCommand::Split { stacked: true },
        "l" => PaneCommand::ToggleLayout,
        _ => return None,
    })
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
}
