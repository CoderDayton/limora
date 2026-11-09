//! Owned cell frames and view-only navigation for native clients.
use super::Engine;
use anyhow::Result;
use ghostty_vt::{
    RenderState,
    render::{CellIterator, CursorVisualStyle, Dirty, RowId, RowIterator},
    screen::CellWide,
    style::{RgbColor, Style},
};
use std::{collections::HashMap, sync::Arc};

#[derive(Clone, Debug)]
pub struct Cell {
    pub text: String,
    pub width: u16,
    pub foreground: RgbColor,
    pub background: RgbColor,
    pub style: Style,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Position {
    pub row: usize,
    pub col: usize,
}

/// A cell position that follows its row as output scrolls it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Anchor {
    pub row: RowId,
    pub col: usize,
}

#[derive(Clone, Copy, Debug)]
pub struct Selection {
    pub anchor: Position,
    pub head: Position,
}
impl Selection {
    pub fn contains(self, row: usize, col: usize) -> bool {
        let (start, end) = self.ordered();
        let point = Position { row, col };
        point >= start && point <= end
    }
    fn ordered(self) -> (Position, Position) {
        (self.anchor.min(self.head), self.anchor.max(self.head))
    }
}

#[derive(Clone, Debug)]
pub struct Frame {
    pub cells: Vec<Arc<Vec<Cell>>>,
    pub wraps: Vec<bool>,
    pub ids: Vec<RowId>,
    pub background: RgbColor,
    pub cursor: Option<(u16, u16, CursorVisualStyle)>,
    pub cursor_color: RgbColor,
}

/// Render state kept across frames so unchanged rows are not rebuilt.
/// Reset it whenever the engine is replaced: row ids are per terminal.
pub struct Surface {
    render: RenderState,
    rows: RowIterator,
    cells: CellIterator,
    previous: HashMap<RowId, Arc<Vec<Cell>>>,
}

impl Surface {
    pub fn new() -> Result<Self> {
        Ok(Self {
            render: RenderState::new()?,
            rows: RowIterator::new()?,
            cells: CellIterator::new()?,
            previous: HashMap::new(),
        })
    }

    pub fn reset(&mut self) -> Result<()> {
        *self = Self::new()?;
        Ok(())
    }

    pub fn capture(&mut self, engine: &Engine) -> Result<Frame> {
        let Self {
            render,
            rows,
            cells,
            previous,
        } = self;
        let snapshot = render.update(&engine.terminal)?;
        let full = snapshot.dirty()? == Dirty::Full;
        let colors = snapshot.colors()?;
        let mut result = Frame {
            cells: Vec::new(),
            wraps: Vec::new(),
            ids: Vec::new(),
            background: colors.background,
            cursor: None,
            cursor_color: colors.cursor.unwrap_or(colors.foreground),
        };
        let mut iter = rows.update(&snapshot)?;
        while let Some(row) = iter.next() {
            let id = row.id()?;
            result.ids.push(id);
            result.wraps.push(row.raw_row()?.is_wrapped()?);
            if !full
                && !row.dirty()?
                && let Some(line) = previous.get(&id)
            {
                result.cells.push(Arc::clone(line));
                continue;
            }
            row.set_dirty(false)?;
            let mut iter = cells.update(row)?;
            let mut line = Vec::new();
            while let Some(cell) = iter.next() {
                let mut text = String::new();
                cell.graphemes_utf8(&mut text)?;
                text.retain(|ch| !ch.is_control());
                let style = cell.style()?;
                let mut foreground = cell.fg_color()?.unwrap_or(colors.foreground);
                let mut background = cell.bg_color()?.unwrap_or(colors.background);
                if style.inverse {
                    std::mem::swap(&mut foreground, &mut background);
                }
                let width = match cell.raw_cell()?.wide()? {
                    CellWide::SpacerTail | CellWide::SpacerHead => 0,
                    CellWide::Wide => 2,
                    _ => 1,
                };
                line.push(Cell {
                    text,
                    width,
                    foreground,
                    background,
                    style,
                });
            }
            result.cells.push(Arc::new(line));
        }
        if engine.terminal.is_viewport_active()?
            && snapshot.cursor_visible()?
            && let Some(cursor) = snapshot.cursor_viewport()?
        {
            result.cursor = Some((cursor.x, cursor.y, snapshot.cursor_visual_style()?));
        }
        snapshot.set_dirty(Dirty::Clean)?;
        *previous = result
            .ids
            .iter()
            .copied()
            .zip(result.cells.iter().cloned())
            .collect();
        Ok(result)
    }
}

impl Frame {
    pub fn capture(engine: &Engine) -> Result<Self> {
        Surface::new()?.capture(engine)
    }

    pub fn anchor(&self, position: Position) -> Option<Anchor> {
        self.ids.get(position.row).map(|&row| Anchor {
            row,
            col: position.col,
        })
    }

    /// Where an anchor's row is now, if it is still on screen.
    pub fn locate(&self, anchor: Anchor) -> Option<Position> {
        let row = self.ids.iter().position(|&id| id == anchor.row)?;
        Some(Position {
            row,
            col: anchor.col,
        })
    }

    pub fn selected_text(&self, selection: Selection) -> String {
        let (start, end) = selection.ordered();
        let mut result = String::new();
        for row in start.row..=end.row.min(self.cells.len().saturating_sub(1)) {
            let Some(line) = self.cells.get(row) else {
                break;
            };
            let from = if row == start.row { start.col } else { 0 };
            let to = if row == end.row {
                end.col.saturating_add(1).min(line.len())
            } else {
                line.len()
            };
            let mut text = String::new();
            for cell in line.iter().take(to).skip(from) {
                if cell.width == 0 {
                    continue;
                }
                if cell.text.is_empty() {
                    text.push(' ');
                } else {
                    text.push_str(&cell.text);
                }
            }
            result.push_str(if self.wraps[row] {
                &text
            } else {
                text.trim_end()
            });
            if row < end.row && !self.wraps[row] {
                result.push('\n');
            }
        }
        result
    }
}

/// Local default colours for a viewer. They never reach the worker, so query
/// replies and recordings are unaffected; OSC colour changes still override them.
#[derive(Clone, Copy, Debug)]
pub struct Colors {
    pub foreground: RgbColor,
    pub background: RgbColor,
    pub cursor: RgbColor,
    pub ansi: [RgbColor; 16],
}

impl Engine {
    pub fn set_default_colors(&mut self, colors: &Colors) -> Result<()> {
        let mut palette = self.terminal.default_color_palette()?;
        palette.0[..16].copy_from_slice(&colors.ansi);
        self.terminal
            .set_default_color_palette(Some(palette))?
            .set_default_fg_color(Some(colors.foreground))?
            .set_default_bg_color(Some(colors.background))?
            .set_default_cursor_color(Some(colors.cursor))?;
        Ok(())
    }

    /// The directory reported through OSC 7, if the shell reports one.
    pub fn reported_directory(&self) -> Option<std::path::PathBuf> {
        osc7_path(self.terminal.pwd().ok()?)
    }

    pub fn title(&self) -> Option<String> {
        let title = self.terminal.title().ok()?;
        (!title.is_empty()).then(|| title.to_owned())
    }

    pub fn scroll_view(&mut self, rows: isize) {
        self.terminal
            .scroll_viewport(ghostty_vt::terminal::ScrollViewport::Delta(rows));
    }
    /// Whether the view can move `rows` further (positive is down, toward the
    /// newest output) without hitting an end.
    pub fn can_scroll(&self, rows: isize) -> bool {
        let Ok(bar) = self.terminal.scrollbar() else {
            return false;
        };
        if rows < 0 {
            bar.offset > 0
        } else {
            bar.offset + bar.len < bar.total
        }
    }
    pub fn follow_output(&mut self) {
        self.terminal
            .scroll_viewport(ghostty_vt::terminal::ScrollViewport::Bottom);
    }
    pub fn mouse_tracking(&self) -> Result<bool> {
        Ok(self.terminal.is_mouse_tracking()?)
    }
    pub fn encode_mouse(
        &self,
        encoder: &mut ghostty_vt::mouse::Encoder,
        event: &ghostty_vt::mouse::Event,
        geometry: ghostty_vt::mouse::EncoderSize,
        pressed: bool,
    ) -> Result<Vec<u8>> {
        encoder
            .set_options_from_terminal(&self.terminal)
            .set_size(geometry)
            .set_any_button_pressed(pressed);
        let mut bytes = Vec::new();
        encoder.encode_to_vec(event, &mut bytes)?;
        Ok(bytes)
    }
}

/// Parses `file://host/path` (percent-encoded) or a bare absolute path.
fn osc7_path(value: &str) -> Option<std::path::PathBuf> {
    let path = match value.strip_prefix("file://") {
        Some(rest) => &rest[rest.find('/')?..],
        None if value.starts_with('/') => value,
        None => return None,
    };
    let bytes = path.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && let Some(byte) = bytes
                .get(index + 1..index + 3)
                .and_then(|hex| std::str::from_utf8(hex).ok())
                .and_then(|hex| u8::from_str_radix(hex, 16).ok())
        {
            decoded.push(byte);
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    use std::os::unix::ffi::OsStringExt;
    Some(std::ffi::OsString::from_vec(decoded).into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn osc7_paths_decode_hosts_and_escapes() {
        assert_eq!(
            osc7_path("file://box/home/a%20b/x").unwrap(),
            std::path::PathBuf::from("/home/a b/x")
        );
        assert_eq!(osc7_path("/tmp").unwrap(), std::path::PathBuf::from("/tmp"));
        assert!(osc7_path("").is_none());
        assert!(osc7_path("relative").is_none());
    }

    #[test]
    fn default_colors_apply_until_a_program_overrides_them() -> Result<()> {
        let mut engine = Engine::new(Size::new(10, 2)?)?;
        let red = RgbColor { r: 1, g: 2, b: 3 };
        let background = RgbColor { r: 9, g: 9, b: 9 };
        let mut ansi = [RgbColor { r: 0, g: 0, b: 0 }; 16];
        ansi[1] = red;
        engine.set_default_colors(&Colors {
            foreground: red,
            background,
            cursor: red,
            ansi,
        })?;
        engine.apply(&Event::Output(b"\x1b[31mx".to_vec()))?;
        let frame = Frame::capture(&engine)?;
        assert_eq!(frame.background, background);
        assert_eq!(frame.cells[0][0].foreground, red);
        engine.apply(&Event::Output(b"\x1b]11;#ffffff\x07".to_vec()))?;
        assert_ne!(Frame::capture(&engine)?.background, background);
        Ok(())
    }
    use crate::terminal::{Event, Size};
    #[test]
    fn frames_preserve_wide_graphemes_styles_and_passive_effects() -> Result<()> {
        let mut engine = Engine::new(Size::new(20, 4)?)?;
        engine.apply(&Event::Output(
            "\x1b[31;1m界e\u{301}\x1b[0m\x1b]52;c;Y29weQ==\x07"
                .as_bytes()
                .to_vec(),
        ))?;
        let frame = Frame::capture(&engine)?;
        assert_eq!(frame.cells[0][0].width, 2);
        assert_eq!(frame.cells[0][1].width, 0);
        assert!(frame.cells[0][0].style.bold);
        assert_eq!(
            frame.selected_text(Selection {
                anchor: Position { row: 0, col: 0 },
                head: Position { row: 0, col: 3 }
            }),
            "界e\u{301}"
        );
        Ok(())
    }
    #[test]
    fn surface_reuses_clean_rows_and_rebuilds_changed_ones() -> Result<()> {
        let mut engine = Engine::new(Size::new(20, 4)?)?;
        engine.apply(&Event::Output(b"one\r\ntwo".to_vec()))?;
        let mut surface = Surface::new()?;
        let first = surface.capture(&engine)?;
        engine.apply(&Event::Output(b"!".to_vec()))?;
        let second = surface.capture(&engine)?;
        assert!(Arc::ptr_eq(&first.cells[0], &second.cells[0]));
        assert_eq!(second.cells[1][3].text, "!");
        Ok(())
    }

    #[test]
    fn anchors_follow_rows_as_output_scrolls() -> Result<()> {
        let mut engine = Engine::new(Size::new(20, 3)?)?;
        engine.apply(&Event::Output(b"one\r\ntwo\r\nthree".to_vec()))?;
        let mut surface = Surface::new()?;
        let before = surface.capture(&engine)?;
        let anchor = before.anchor(Position { row: 1, col: 2 }).unwrap();
        engine.apply(&Event::Output(b"\r\nfour".to_vec()))?;
        let after = surface.capture(&engine)?;
        assert_eq!(after.locate(anchor), Some(Position { row: 0, col: 2 }));
        engine.apply(&Event::Output(b"\r\nfive".to_vec()))?;
        assert_eq!(surface.capture(&engine)?.locate(anchor), None);
        Ok(())
    }

    #[test]
    fn scrolling_is_local_and_can_return_to_the_active_screen() -> Result<()> {
        let mut engine = Engine::new(Size::new(20, 3)?)?;
        engine.apply(&Event::Output(
            b"one\r\ntwo\r\nthree\r\nfour\r\nfive".to_vec(),
        ))?;
        engine.scroll_view(-10);
        let history = Frame::capture(&engine)?;
        assert!(history.cursor.is_none());
        assert_eq!(history.cells[0][0].text, "o");
        engine.follow_output();
        let active = Frame::capture(&engine)?;
        assert!(active.cursor.is_some());
        assert_eq!(active.cells[0][0].text, "t");
        Ok(())
    }

    #[test]
    fn mouse_reports_use_remote_modes_and_native_cell_geometry() -> Result<()> {
        use ghostty_vt::mouse;
        let mut engine = Engine::new(Size::new(20, 4)?)?;
        engine.apply(&Event::Output(b"\x1b[?1000h\x1b[?1006h".to_vec()))?;
        assert!(engine.mouse_tracking()?);
        let mut encoder = mouse::Encoder::new()?;
        let mut event = mouse::Event::new()?;
        event
            .set_action(mouse::Action::Press)
            .set_button(Some(mouse::Button::Left))
            .set_position(mouse::Position { x: 15., y: 25. });
        let geometry = mouse::EncoderSize {
            screen_width: 200,
            screen_height: 40,
            cell_width: 10,
            cell_height: 10,
            padding_top: 0,
            padding_bottom: 0,
            padding_left: 0,
            padding_right: 0,
        };
        assert_eq!(
            engine.encode_mouse(&mut encoder, &event, geometry, true)?,
            b"\x1b[<0;2;3M"
        );
        event.set_action(mouse::Action::Release);
        assert_eq!(
            engine.encode_mouse(&mut encoder, &event, geometry, true)?,
            b"\x1b[<0;2;3m"
        );
        Ok(())
    }
}
