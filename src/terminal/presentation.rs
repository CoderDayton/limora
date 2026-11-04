//! Trusted host-terminal commands rendered from cells, never raw PTY output.

use super::Engine;
use anyhow::Result;
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::{
    cursor, queue,
    style::{
        Attribute, Color, Print, ResetColor, SetAttribute, SetBackgroundColor, SetForegroundColor,
    },
    terminal::{Clear, ClearType},
};
use ghostty_vt::{
    key,
    render::{CellIterator, RowIterator},
    screen::CellWide,
};
use std::io::Write;

pub(crate) fn draw(
    engine: Option<&Engine>,
    output: &mut impl Write,
    width: u16,
    height: u16,
    notice: &str,
) -> Result<()> {
    queue!(
        output,
        cursor::Hide,
        SetAttribute(Attribute::Reset),
        ResetColor,
        cursor::MoveTo(0, 0),
        Clear(ClearType::All)
    )?;
    if let Some(engine) = engine {
        let mut render = ghostty_vt::RenderState::new()?;
        let snapshot = render.update(&engine.terminal)?;
        let mut rows = RowIterator::new()?;
        let mut cells = CellIterator::new()?;
        let mut row_iter = rows.update(&snapshot)?;
        let mut y = 0;
        while let Some(row) = row_iter.next() {
            if y >= height.saturating_sub(1) {
                break;
            }
            let mut cell_iter = cells.update(row)?;
            let mut x = 0;
            while let Some(cell) = cell_iter.next() {
                if x >= width {
                    break;
                }
                let wide = cell.raw_cell()?.wide()?;
                if wide != CellWide::SpacerTail {
                    let mut text = String::new();
                    cell.graphemes_utf8(&mut text)?;
                    let text = safe_text(&text);
                    let text = if text.is_empty() { " " } else { &text };
                    let style = cell.style()?;
                    let fg = cell.fg_color()?.map_or(Color::Reset, |rgb| Color::Rgb {
                        r: rgb.r,
                        g: rgb.g,
                        b: rgb.b,
                    });
                    let bg = cell.bg_color()?.map_or(Color::Reset, |rgb| Color::Rgb {
                        r: rgb.r,
                        g: rgb.g,
                        b: rgb.b,
                    });
                    queue!(
                        output,
                        cursor::MoveTo(x, y),
                        SetAttribute(Attribute::Reset),
                        SetForegroundColor(fg),
                        SetBackgroundColor(bg)
                    )?;
                    for (enabled, attribute) in [
                        (style.bold, Attribute::Bold),
                        (style.italic, Attribute::Italic),
                        (style.faint, Attribute::Dim),
                        (style.inverse, Attribute::Reverse),
                        (style.invisible, Attribute::Hidden),
                        (style.strikethrough, Attribute::CrossedOut),
                    ] {
                        if enabled {
                            queue!(output, SetAttribute(attribute))?;
                        }
                    }
                    queue!(output, Print(text))?;
                }
                x += 1;
            }
            y += 1;
        }
        queue!(output, SetAttribute(Attribute::Reset), ResetColor)?;
        if snapshot.cursor_visible()?
            && let Some(position) = snapshot.cursor_viewport()?
            && position.x < width
            && position.y < height.saturating_sub(1)
        {
            queue!(output, cursor::MoveTo(position.x, position.y), cursor::Show)?;
        }
    }
    let footer: String = safe_text(notice).chars().take(width as usize).collect();
    queue!(
        output,
        cursor::SavePosition,
        cursor::MoveTo(0, height.saturating_sub(1)),
        SetAttribute(Attribute::Reset),
        ResetColor,
        Clear(ClearType::CurrentLine),
        Print(footer),
        cursor::RestorePosition
    )?;
    output.flush()?;
    Ok(())
}

fn safe_text(text: &str) -> String {
    text.chars()
        .filter(|character| !character.is_control())
        .collect()
}

pub(crate) fn encode_key(engine: &Engine, event: KeyEvent) -> Result<Vec<u8>> {
    use key::Key;
    let mut encoder = key::Encoder::new()?;
    encoder.set_options_from_terminal(&engine.terminal);
    let mut key_event = key::Event::new()?;
    let mut mods = key::Mods::empty();
    for (modifier, flag) in [
        (KeyModifiers::CONTROL, key::Mods::CTRL),
        (KeyModifiers::SHIFT, key::Mods::SHIFT),
        (KeyModifiers::ALT, key::Mods::ALT),
        (KeyModifiers::SUPER, key::Mods::SUPER),
    ] {
        if event.modifiers.contains(modifier) {
            mods |= flag;
        }
    }
    let key = match event.code {
        KeyCode::Char(character) => {
            key_event
                .set_utf8(Some(character.to_string()))
                .set_unshifted_codepoint(character.to_ascii_lowercase());
            if character.is_ascii_alphabetic() {
                const LETTERS: [Key; 26] = [
                    Key::A,
                    Key::B,
                    Key::C,
                    Key::D,
                    Key::E,
                    Key::F,
                    Key::G,
                    Key::H,
                    Key::I,
                    Key::J,
                    Key::K,
                    Key::L,
                    Key::M,
                    Key::N,
                    Key::O,
                    Key::P,
                    Key::Q,
                    Key::R,
                    Key::S,
                    Key::T,
                    Key::U,
                    Key::V,
                    Key::W,
                    Key::X,
                    Key::Y,
                    Key::Z,
                ];
                LETTERS[(character.to_ascii_lowercase() as u8 - b'a') as usize]
            } else {
                match character {
                    ' ' => Key::Space,
                    ']' => Key::BracketRight,
                    '[' => Key::BracketLeft,
                    '\\' => Key::Backslash,
                    _ => Key::Unidentified,
                }
            }
        }
        KeyCode::Enter => Key::Enter,
        KeyCode::Backspace => Key::Backspace,
        KeyCode::Tab | KeyCode::BackTab => Key::Tab,
        KeyCode::Esc => Key::Escape,
        KeyCode::Left => Key::ArrowLeft,
        KeyCode::Right => Key::ArrowRight,
        KeyCode::Up => Key::ArrowUp,
        KeyCode::Down => Key::ArrowDown,
        KeyCode::Home => Key::Home,
        KeyCode::End => Key::End,
        KeyCode::Delete => Key::Delete,
        KeyCode::Insert => Key::Insert,
        KeyCode::PageUp => Key::PageUp,
        KeyCode::PageDown => Key::PageDown,
        KeyCode::F(number) => match number {
            1 => Key::F1,
            2 => Key::F2,
            3 => Key::F3,
            4 => Key::F4,
            5 => Key::F5,
            6 => Key::F6,
            7 => Key::F7,
            8 => Key::F8,
            9 => Key::F9,
            10 => Key::F10,
            11 => Key::F11,
            12 => Key::F12,
            _ => Key::Unidentified,
        },
        _ => Key::Unidentified,
    };
    if event.code == KeyCode::BackTab {
        mods |= key::Mods::SHIFT;
    }
    key_event
        .set_key(key)
        .set_mods(mods)
        .set_action(match event.kind {
            KeyEventKind::Press => key::Action::Press,
            KeyEventKind::Repeat => key::Action::Repeat,
            KeyEventKind::Release => key::Action::Release,
        });
    let mut bytes = Vec::new();
    encoder.encode_to_vec(&key_event, &mut bytes)?;
    Ok(bytes)
}

pub(crate) fn encode_paste(engine: &Engine, text: &str) -> Result<Vec<u8>> {
    let mut bytes = text.as_bytes().to_vec();
    if engine
        .terminal
        .mode(ghostty_vt::terminal::Mode::BRACKETED_PASTE)?
    {
        bytes = [b"\x1b[200~".as_slice(), &bytes, b"\x1b[201~"].concat();
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::{Event, Size};
    #[test]
    fn rendering_and_encoding_do_not_replay_host_effects() -> Result<()> {
        let mut engine = Engine::new(Size::new(20, 4)?)?;
        engine.apply(&Event::Output(
            b"hello\x1b]52;c;aGk=\x07\x1b[6n\x1b[?1h".to_vec(),
        ))?;
        let mut output = Vec::new();
        draw(Some(&engine), &mut output, 20, 5, "safe\x1b]52;c;evil\x07")?;
        assert!(!output.windows(4).any(|bytes| bytes == b"\x1b]52"));
        assert_eq!(
            encode_key(&engine, KeyEvent::new(KeyCode::Up, KeyModifiers::NONE))?,
            b"\x1bOA"
        );
        assert_eq!(
            encode_key(
                &engine,
                KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)
            )?,
            [3]
        );
        assert_eq!(
            encode_key(
                &engine,
                KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE)
            )?,
            b"h"
        );
        assert_eq!(
            encode_key(&engine, KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))?,
            b"\r"
        );
        Ok(())
    }
}
