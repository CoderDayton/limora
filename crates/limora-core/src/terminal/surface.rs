//! Owned cell frames and view-only navigation for native clients.
use super::{Engine, placeholders};
use anyhow::Result;
use ghostty_vt::{
    RenderState,
    render::{CellIterator, CursorVisualStyle, Dirty, RowId, RowIterator},
    screen::CellWide,
    style::{RgbColor, Style, StyleColor},
};
use std::{collections::HashMap, sync::Arc};

#[derive(Clone, Debug)]
pub struct Cell {
    pub text: String,
    pub width: u16,
    pub foreground: RgbColor,
    pub background: RgbColor,
    pub style: Style,
    /// The cell's OSC 8 hyperlink; neighbours on one link share it.
    pub link: Option<Arc<[u8]>>,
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
    /// Bold text in one of the eight base colours uses its bright twin.
    bold_bright: bool,
}

impl Surface {
    pub fn new() -> Result<Self> {
        Ok(Self {
            render: RenderState::new()?,
            rows: RowIterator::new()?,
            cells: CellIterator::new()?,
            previous: HashMap::new(),
            bold_bright: false,
        })
    }

    pub fn reset(&mut self) -> Result<()> {
        let bold_bright = self.bold_bright;
        *self = Self::new()?;
        self.bold_bright = bold_bright;
        Ok(())
    }

    /// Change how bold base colours draw; every row is rebuilt.
    pub fn set_bold_bright(&mut self, on: bool) -> Result<()> {
        if on != self.bold_bright {
            self.bold_bright = on;
            self.reset()?;
        }
        Ok(())
    }

    pub fn capture(&mut self, engine: &Engine) -> Result<Frame> {
        self.capture_rows(engine, usize::MAX)
    }

    /// The line just above the view, for a view stopped between two rows.
    /// The view is left where it was; the next capture rebuilds its rows.
    pub fn capture_above(&mut self, engine: &mut Engine) -> Result<Option<Arc<Vec<Cell>>>> {
        if !engine.can_scroll(-1) {
            return Ok(None);
        }
        let active = engine.terminal.is_viewport_active()?;
        engine.scroll_view(-1);
        let above = self.capture_rows(engine, 1);
        if active {
            engine.follow_output();
        } else {
            engine.scroll_view(1);
        }
        Ok(above?.cells.pop())
    }

    /// The first `limit` rows of the view.
    fn capture_rows(&mut self, engine: &Engine, limit: usize) -> Result<Frame> {
        let Self {
            render,
            rows,
            cells,
            previous,
            bold_bright,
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
        let mut buffer = Vec::new();
        let cols = usize::from(engine.terminal.cols()?);
        let mut y = 0u16;
        while result.cells.len() < limit
            && let Some(row) = iter.next()
        {
            let at = y;
            y = y.saturating_add(1);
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
            let mut line: Vec<Cell> = Vec::with_capacity(cols);
            while let Some(cell) = iter.next() {
                let mut text = String::new();
                cell.graphemes_utf8(&mut text)?;
                text.retain(|ch| !ch.is_control());
                let style = cell.style()?;
                let mut foreground = match style.fg_color {
                    StyleColor::Palette(index) if *bold_bright && style.bold && index.0 < 8 => {
                        colors.palette[usize::from(index.0) + 8]
                    }
                    _ => cell.fg_color()?.unwrap_or(colors.foreground),
                };
                let mut background = cell.bg_color()?.unwrap_or(colors.background);
                if style.inverse {
                    std::mem::swap(&mut foreground, &mut background);
                }
                let raw = cell.raw_cell()?;
                let link =
                    if raw.has_hyperlink()? {
                        engine.hyperlink_at(line.len() as u16, at, &mut buffer).map(
                            |uri| match line.last().and_then(|cell| cell.link.as_ref()) {
                                Some(last) if &last[..] == uri => Arc::clone(last),
                                _ => Arc::from(uri),
                            },
                        )
                    } else {
                        None
                    };
                let width = match raw.wide()? {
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
                    link,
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

/// One Kitty image placement on screen.
#[derive(Clone, Debug)]
pub struct Placement {
    pub id: u32,
    pub generation: u64,
    pub z: i32,
    /// The top-left cell; the row is negative once it scrolled above.
    pub col: i32,
    pub row: i32,
    pub offset: (u32, u32),
    /// The size to draw at, in the session's cell pixels.
    pub width: u32,
    pub height: u32,
    /// The part of the image to draw: x, y, width, height in image pixels.
    pub source: (f32, f32, f32, f32),
    pub image_size: (u32, u32),
    /// RGBA, when the caller did not already hold this image.
    pub pixels: Option<std::sync::Arc<[u8]>>,
}

/// An image's pixels as 8-bit RGBA.
fn rgba(image: &ghostty_vt::kitty::graphics::Image<'_>) -> Result<Vec<u8>> {
    use ghostty_vt::kitty::graphics::{Compression, ImageFormat};
    let data = image.data()?;
    let data = match image.compression()? {
        Compression::ZlibDeflate => {
            let mut out = Vec::new();
            std::io::Read::read_to_end(&mut flate2::read::ZlibDecoder::new(data), &mut out)?;
            out
        }
        _ => data.to_vec(),
    };
    let channels = match image.format()? {
        ImageFormat::Rgba | ImageFormat::Png => 4,
        ImageFormat::Rgb => 3,
        ImageFormat::GrayAlpha => 2,
        ImageFormat::Gray => 1,
        other => anyhow::bail!("unsupported image format {other:?}"),
    };
    to_rgba(&data, channels, (image.width()? * image.height()?) as usize)
}

/// `pixels` pixels of `channels` bytes each, widened to RGBA.
fn to_rgba(data: &[u8], channels: usize, pixels: usize) -> Result<Vec<u8>> {
    anyhow::ensure!(data.len() >= pixels * channels, "image data is short");
    let mut out = Vec::with_capacity(pixels * 4);
    for pixel in data.chunks_exact(channels).take(pixels) {
        out.extend_from_slice(&match *pixel {
            [r, g, b, a] => [r, g, b, a],
            [r, g, b] => [r, g, b, 255],
            [v, a] => [v, v, v, a],
            [v] => [v, v, v, 255],
            _ => unreachable!("chunks_exact gives 1 to 4 bytes"),
        });
    }
    Ok(out)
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

/// Local default colours for a viewer; OSC colour changes still override them.
/// The worker is told only the text and background ([`super::Ground`]), which
/// its query replies use. Recordings are unaffected.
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

    /// Kitty image placements on screen, in drawing order. Pixels come only
    /// for images `known` does not already hold, keyed by id and generation.
    pub fn kitty_placements(
        &self,
        rows: &[Arc<Vec<Cell>>],
        known: &dyn Fn(u32, u64) -> bool,
    ) -> Result<Vec<Placement>> {
        use ghostty_vt::kitty::graphics::PlacementIterator;
        let graphics = self.terminal.kitty_graphics()?;
        let mut iterator = PlacementIterator::new()?;
        let mut iteration = iterator.update(&graphics)?;
        let mut placements = Vec::new();
        let mut virtuals = Vec::new();
        let mut decoded: HashMap<u32, Option<Arc<[u8]>>> = HashMap::new();
        let mut pixels = |image: &ghostty_vt::kitty::graphics::Image<'_>| -> Result<_> {
            let (id, generation) = (image.id()?, image.generation()?);
            if known(id, generation) {
                return Ok(None);
            }
            if let Some(pixels) = decoded.get(&id) {
                return Ok(pixels.clone());
            }
            let pixels: Option<Arc<[u8]>> = Some(rgba(image)?.into());
            decoded.insert(id, pixels.clone());
            Ok(pixels)
        };
        while let Some(placement) = iteration.next() {
            let Some(image) = graphics.image(placement.image_id()?) else {
                continue;
            };
            if placement.is_virtual()? {
                let grid = placement.grid_size(&image, &self.terminal)?;
                let source = placement.source_rect(&image)?;
                virtuals.push(placeholders::Virtual {
                    image: image.id()?,
                    placement: placement.placement_id()?,
                    z: placement.z()?,
                    grid: (grid.cols, grid.rows),
                    source: (source.x, source.y, source.width, source.height),
                });
                continue;
            }
            let info = placement.placement_render_info(&image, &self.terminal)?;
            if !info.viewport_visible || info.pixel_width == 0 || info.pixel_height == 0 {
                continue;
            }
            placements.push(Placement {
                id: image.id()?,
                generation: image.generation()?,
                z: placement.z()?,
                col: info.viewport_col,
                row: info.viewport_row,
                offset: (0, 0),
                width: info.pixel_width,
                height: info.pixel_height,
                source: (
                    info.source_x as f32,
                    info.source_y as f32,
                    info.source_width as f32,
                    info.source_height as f32,
                ),
                image_size: (image.width()?, image.height()?),
                pixels: pixels(&image)?,
            });
        }
        if !virtuals.is_empty() {
            for part in placeholders::resolve(rows, &virtuals, self.cell) {
                let Some(image) = graphics.image(part.image) else {
                    continue;
                };
                placements.push(Placement {
                    id: part.image,
                    generation: image.generation()?,
                    z: part.z,
                    col: part.col,
                    row: part.row,
                    offset: part.offset,
                    width: part.width,
                    height: part.height,
                    source: part.source,
                    image_size: (image.width()?, image.height()?),
                    pixels: pixels(&image)?,
                });
            }
        }
        placements.sort_by_key(|placement| placement.z);
        Ok(placements)
    }

    /// The OSC 8 hyperlink on the visible cell at `col`, `row`, if any.
    /// `buffer` is reused across calls, so scanning a row allocates once.
    pub fn hyperlink_at<'b>(
        &self,
        col: u16,
        row: u16,
        buffer: &'b mut Vec<u8>,
    ) -> Option<&'b [u8]> {
        use ghostty_vt::terminal::{Point, PointCoordinate};
        let cell = self
            .terminal
            .grid_ref(Point::Viewport(PointCoordinate {
                x: col,
                y: row.into(),
            }))
            .ok()?;
        buffer.resize(4096, 0);
        let length = cell.hyperlink_uri(buffer).ok()?;
        (length > 0).then(|| &buffer[..length.min(buffer.len())])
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
    /// Where the view is in the scrollback, in rows.
    pub fn scrollbar(&self) -> Option<ghostty_vt::terminal::Scrollbar> {
        self.terminal.scrollbar().ok()
    }
    pub fn follow_output(&mut self) {
        self.terminal
            .scroll_viewport(ghostty_vt::terminal::ScrollViewport::Bottom);
    }
    pub fn mouse_tracking(&self) -> Result<bool> {
        Ok(self.terminal.is_mouse_tracking()?)
    }
    /// Whether the wheel stands for the arrow keys: a full-screen program
    /// that takes no mouse and left alternate scroll (mode 1007) on.
    pub fn alternate_scroll(&self) -> Result<bool> {
        use ghostty_vt::{screen::Screen, terminal::Mode};
        Ok(self.terminal.active_screen()? == Screen::Alternate
            && self.terminal.mode(Mode::ALT_SCROLL)?
            && !self.mouse_tracking()?)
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
    fn image_pixels_widen_to_rgba() -> Result<()> {
        assert_eq!(to_rgba(&[1, 2, 3], 3, 1)?, [1, 2, 3, 255]);
        assert_eq!(to_rgba(&[9, 128], 2, 1)?, [9, 9, 9, 128]);
        assert!(to_rgba(&[1, 2], 3, 1).is_err());
        Ok(())
    }

    #[test]
    fn a_frame_carries_each_cells_hyperlink() -> Result<()> {
        use crate::terminal::{Event, Size};
        let mut engine = Engine::new(Size::new(20, 2)?)?;
        engine.apply(&Event::Output(
            b"\x1b]8;;https://x.io\x1b\\link\x1b]8;;\x1b\\ plain".to_vec(),
        ))?;
        let frame = Surface::new()?.capture(&engine)?;
        let line = &frame.cells[0];
        for cell in &line[..4] {
            assert_eq!(cell.link.as_deref(), Some(&b"https://x.io"[..]));
        }
        // One link is one allocation, however many cells it covers.
        assert!(Arc::ptr_eq(
            line[0].link.as_ref().unwrap(),
            line[3].link.as_ref().unwrap()
        ));
        assert!(line[4].link.is_none() && line[6].link.is_none());
        Ok(())
    }

    #[test]
    fn a_kitty_image_is_placed_at_the_cursor() -> Result<()> {
        let mut engine = Engine::new(Size::new(20, 4)?)?;
        engine.set_cell_pixels(10, 20)?;
        // A 2x1 RGB image, red then green, transmitted and shown at once.
        engine.apply(&crate::terminal::Event::Output(
            b"ab\x1b_Gf=24,s=2,v=1,a=T;/wAAAP8A\x1b\\".to_vec(),
        ))?;
        let placements = engine.kitty_placements(&[], &|_, _| false)?;
        let [placement] = placements.as_slice() else {
            panic!("one placement, got {placements:?}");
        };
        assert_eq!((placement.col, placement.row), (2, 0));
        assert_eq!(placement.image_size, (2, 1));
        assert_eq!(
            placement.pixels.as_deref(),
            Some(&[255, 0, 0, 255, 0, 255, 0, 255][..])
        );
        // Known images come back without their pixels.
        assert!(
            engine.kitty_placements(&[], &|_, _| true)?[0]
                .pixels
                .is_none()
        );
        Ok(())
    }

    #[test]
    fn a_sixel_image_is_placed_at_the_cursor_and_the_cursor_moves_below_it() -> Result<()> {
        let mut engine = Engine::new(Size::new(20, 6)?)?;
        engine.set_cell_pixels(10, 20)?;
        engine.apply(&Event::Output(
            b"ab\x1bPq#1;2;100;0;0#2;2;0;100;0#1~~#2~~-#1~~#2~~\x1b\\after".to_vec(),
        ))?;
        let placements = engine.kitty_placements(&[], &|_, _| false)?;
        let [placement] = placements.as_slice() else {
            panic!("one placement, got {placements:?}");
        };
        assert_eq!((placement.col, placement.row), (2, 0));
        assert_eq!(placement.image_size, (4, 12));
        let pixels = placement.pixels.as_deref().expect("pixels");
        assert_eq!(
            &pixels[..16],
            &[
                255, 0, 0, 255, 255, 0, 0, 255, 0, 255, 0, 255, 0, 255, 0, 255
            ]
        );
        let text = engine.view()?.text;
        assert_eq!(text.lines().nth(1), Some("  after"), "{text:?}");
        Ok(())
    }

    #[test]
    fn a_kitty_image_sent_as_a_file_path_is_placed() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("pixels.rgb");
        std::fs::write(&file, [255, 0, 0, 0, 255, 0])?;
        let path = file.to_str().expect("utf-8 path").as_bytes();
        let encoded: String = path
            .chunks(3)
            .flat_map(|group| {
                let n = group
                    .iter()
                    .enumerate()
                    .fold(0u32, |n, (i, &b)| n | u32::from(b) << (16 - 8 * i));
                (0..4).map(move |i| match i <= group.len() {
                    true => {
                        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/"
                            [(n >> (18 - 6 * i) & 63) as usize] as char
                    }
                    false => '=',
                })
            })
            .collect();
        let mut engine = Engine::new(Size::new(20, 4)?)?;
        engine.set_cell_pixels(10, 20)?;
        engine.apply(&Event::Output(
            format!("\x1b_Ga=T,t=f,f=24,s=2,v=1,q=2;{encoded}\x1b\\").into_bytes(),
        ))?;
        let placements = engine.kitty_placements(&[], &|_, _| false)?;
        assert_eq!(placements.len(), 1, "{placements:?}");
        assert_eq!(
            placements[0].pixels.as_deref(),
            Some(&[255, 0, 0, 255, 0, 255, 0, 255][..])
        );
        Ok(())
    }

    #[test]
    fn device_attributes_offer_sixel() -> Result<()> {
        let mut engine = Engine::new(Size::new(20, 6)?)?;
        let live = engine.apply_live(&Event::Output(b"\x1b[c".to_vec()))?;
        assert_eq!(live.replies, [b"\x1b[?62;4;22c".to_vec()]);
        Ok(())
    }

    #[test]
    fn a_sixel_split_across_outputs_is_still_drawn() -> Result<()> {
        let mut engine = Engine::new(Size::new(20, 6)?)?;
        engine.set_cell_pixels(10, 20)?;
        for part in [
            &b"\x1bP0;1"[..],
            b";0q\"1;1;2;6#0;2;0;0;100",
            b"#0!2~\x1b",
            b"\\",
        ] {
            engine.apply(&Event::Output(part.to_vec()))?;
        }
        let placements = engine.kitty_placements(&[], &|_, _| false)?;
        assert_eq!(placements.len(), 1, "{placements:?}");
        assert_eq!(placements[0].image_size, (2, 6));
        assert!(!engine.view()?.text.contains('~'));
        Ok(())
    }

    #[test]
    fn unicode_placeholders_draw_their_virtual_image() -> Result<()> {
        let mut engine = Engine::new(Size::new(20, 4)?)?;
        engine.set_cell_pixels(10, 20)?;
        engine.apply(&crate::terminal::Event::Output(
            "\x1b_Gf=24,s=2,v=1,a=T,i=7,U=1,c=2,r=1,q=2;/wAAAP8A\x1b\\\
             \x1b[38;5;7m\u{10EEEE}\u{0305}\u{0305}\u{10EEEE}\x1b[m"
                .as_bytes()
                .to_vec(),
        ))?;
        let frame = Surface::new()?.capture(&engine)?;
        let placements = engine.kitty_placements(&frame.cells, &|_, _| false)?;
        let [placement] = placements.as_slice() else {
            panic!("one placement, got {placements:?}");
        };
        assert_eq!((placement.id, placement.col, placement.row), (7, 0, 0));
        assert_eq!(placement.offset, (0, 5));
        assert_eq!((placement.width, placement.height), (20, 10));
        assert_eq!(placement.source, (0., 0., 2., 1.));
        assert!(placement.pixels.is_some());
        Ok(())
    }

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
    fn the_row_above_is_read_without_moving_the_view() -> Result<()> {
        let mut engine = Engine::new(Size::new(20, 3)?)?;
        engine.apply(&Event::Output(
            b"one\r\ntwo\r\nthree\r\nfour\r\nfive".to_vec(),
        ))?;
        let mut surface = Surface::new()?;
        let text = |line: &[Cell]| -> String { line.iter().map(|cell| &cell.text[..]).collect() };
        let above = surface.capture_above(&mut engine)?.unwrap();
        assert_eq!(text(&above), "two");
        let frame = surface.capture(&engine)?;
        assert_eq!(
            frame.cells.iter().map(|l| text(l)).collect::<Vec<_>>(),
            ["three", "four", "five"]
        );
        // Still on the active screen, so new output is followed.
        assert!(frame.cursor.is_some());
        engine.apply(&Event::Output(b"\r\nsix".to_vec()))?;
        assert_eq!(text(&surface.capture(&engine)?.cells[2]), "six");
        engine.scroll_view(-1);
        let above = surface.capture_above(&mut engine)?.unwrap();
        assert_eq!(text(&above), "two");
        assert_eq!(text(&surface.capture(&engine)?.cells[0]), "three");
        engine.scroll_view(-10);
        assert!(surface.capture_above(&mut engine)?.is_none());
        Ok(())
    }

    #[test]
    fn the_wheel_is_arrow_keys_only_in_a_full_screen_program_without_the_mouse() -> Result<()> {
        let mut engine = Engine::new(Size::new(20, 4)?)?;
        let mut after = |bytes: &[u8]| -> Result<bool> {
            engine.apply(&Event::Output(bytes.to_vec()))?;
            engine.alternate_scroll()
        };
        assert!(!after(b"shell")?);
        assert!(after(b"\x1b[?1049h")?);
        assert!(!after(b"\x1b[?1000h")?);
        assert!(after(b"\x1b[?1000l")?);
        assert!(!after(b"\x1b[?1007l")?);
        assert!(after(b"\x1b[?1007h")?);
        assert!(!after(b"\x1b[?1049l")?);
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
