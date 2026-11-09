use super::{fonts, glyphs, *};
use ghostty_vt::{
    render::CursorVisualStyle,
    style::{RgbColor, Underline},
};

pub(super) struct Prepared {
    background: Hsla,
    quads: Vec<PaintQuad>,
    lines: Vec<(Point<Pixels>, ShapedLine)>,
    /// Box-drawing and similar cells, drawn to fill the cell.
    glyphs: Vec<(char, Bounds<Pixels>, Hsla)>,
    stroke: f32,
    font_size: f32,
    line_height: f32,
}

fn single_char(text: &str) -> Option<char> {
    let mut chars = text.chars();
    chars.next().filter(|_| chars.next().is_none())
}

fn color(color: RgbColor) -> Hsla {
    rgb((u32::from(color.r) << 16) | (u32::from(color.g) << 8) | u32::from(color.b)).into()
}

fn flush_fill(result: &mut Prepared, run: Option<(usize, usize, Hsla)>, cell_width: f32, y: f32) {
    if let Some((start, end, background)) = run
        && background != result.background
    {
        result.quads.push(fill(
            Bounds::new(
                point(px(start as f32 * cell_width), px(y)),
                size(
                    px((end - start) as f32 * cell_width),
                    px(result.line_height),
                ),
            ),
            background,
        ));
    }
}

#[derive(Clone, Copy, PartialEq)]
struct CellStyle {
    bold: bool,
    italic: bool,
    underline: Underline,
    strikethrough: bool,
    foreground: Hsla,
}

impl CellStyle {
    fn new(cell: &crate::terminal::surface::Cell, selected: bool) -> Self {
        let mut foreground: Hsla = if selected {
            rgb(0xf0f5fa).into()
        } else {
            color(cell.foreground)
        };
        if cell.style.faint {
            foreground.a *= 0.6;
        }
        Self {
            bold: cell.style.bold,
            italic: cell.style.italic,
            underline: cell.style.underline,
            strikethrough: cell.style.strikethrough,
            foreground,
        }
    }

    fn run(self, len: usize) -> TextRun {
        let mut font = font(FONT);
        if self.bold {
            font.weight = FontWeight::BOLD;
        }
        if self.italic {
            font.style = FontStyle::Italic;
        }
        TextRun {
            len,
            font,
            color: self.foreground,
            background_color: None,
            underline: (self.underline != Underline::None).then_some(UnderlineStyle {
                thickness: px(1.),
                color: Some(self.foreground),
                wavy: self.underline == Underline::Curly,
            }),
            strikethrough: self.strikethrough.then_some(StrikethroughStyle {
                thickness: px(1.),
                color: Some(self.foreground),
            }),
        }
    }
}

/// Contiguous cells waiting to be shaped as one line.
#[derive(Default)]
struct Text {
    start: usize,
    string: String,
    runs: Vec<(CellStyle, usize)>,
}

impl Text {
    fn push(&mut self, col: usize, text: &str, style: CellStyle) {
        if self.string.is_empty() {
            self.start = col;
        }
        self.string.push_str(text);
        match self.runs.last_mut() {
            Some((current, len)) if *current == style => *len += text.len(),
            _ => self.runs.push((style, text.len())),
        }
    }

    fn flush(
        &mut self,
        result: &mut Prepared,
        window: &mut Window,
        at: impl Fn(usize) -> Point<Pixels>,
    ) {
        if self.string.is_empty() {
            return;
        }
        let runs: Vec<_> = self
            .runs
            .drain(..)
            .map(|(style, len)| style.run(len))
            .collect();
        let line = window.text_system().shape_line(
            std::mem::take(&mut self.string).into(),
            px(result.font_size),
            &runs,
            None,
        );
        result.lines.push((at(self.start), line));
    }
}

pub(super) fn prepare(view: &TerminalView, window: &mut Window) -> Prepared {
    let mut result = Prepared {
        background: super::theme::color(super::theme::PANE),
        quads: Vec::new(),
        lines: Vec::new(),
        glyphs: Vec::new(),
        stroke: glyphs::stroke(view.font_size),
        font_size: view.font_size,
        line_height: view.line_height,
    };
    let line_height = view.line_height;
    let Some(frame) = &view.frame else {
        return result;
    };
    result.background = color(frame.background);
    let width = f32::from(view.bounds.size.width);
    for (row, cells) in frame.cells.iter().enumerate() {
        let y = row as f32 * line_height;
        if y >= f32::from(view.bounds.size.height) {
            break;
        }
        let at = |col: usize| point(px(col as f32 * view.cell_width), px(y));
        // Backgrounds merge across equal neighbours; the frame colour is already painted.
        let mut fill_run: Option<(usize, usize, Hsla)> = None;
        // Single-width ASCII shapes as one line per run so the grid stays aligned;
        // anything else is shaped per cell at its own origin.
        let mut text = Text::default();
        for (col, cell) in cells.iter().enumerate() {
            if cell.width == 0 {
                continue;
            }
            if col as f32 * view.cell_width >= width {
                break;
            }
            let selected = view
                .selection
                .is_some_and(|selection| selection.contains(row, col));
            let background = if selected {
                super::theme::color(super::theme::SELECTION)
            } else {
                color(cell.background)
            };
            let span = usize::from(cell.width);
            match &mut fill_run {
                Some((_, end, current)) if *end == col && *current == background => *end += span,
                _ => {
                    flush_fill(&mut result, fill_run.take(), view.cell_width, y);
                    fill_run = Some((col, col + span, background));
                }
            }
            if cell.text.is_empty() || cell.style.invisible {
                text.flush(&mut result, window, at);
                continue;
            }
            let style = CellStyle::new(cell, selected);
            if cell.style.overline {
                result.quads.push(fill(
                    Bounds::new(at(col), size(px(view.cell_width * span as f32), px(1.))),
                    style.foreground,
                ));
            }
            if let Some(ch) = single_char(&cell.text).filter(|&ch| is_symbol(ch, style)) {
                text.flush(&mut result, window, at);
                let extent = size(px(view.cell_width * span as f32), px(line_height));
                place_symbol(&mut result, ch, style, Bounds::new(at(col), extent), window);
                continue;
            }
            if span == 1 && cell.text.len() == 1 && cell.text.is_ascii() {
                text.push(col, &cell.text, style);
            } else {
                text.flush(&mut result, window, at);
                text.push(col, &cell.text, style);
                text.flush(&mut result, window, at);
            }
        }
        text.flush(&mut result, window, at);
        flush_fill(&mut result, fill_run, view.cell_width, y);
    }
    cursor(view, frame, &mut result, window);
    result
}

/// Box-drawing and Nerd Font icon cells, drawn on their own to fill or fit
/// the cell rather than shaped with the line. Decorated cells stay with the
/// font, which draws the decoration.
fn is_symbol(ch: char, style: CellStyle) -> bool {
    let plain = style.underline == Underline::None && !style.strikethrough;
    (plain && glyphs::handles(ch)) || fonts::is_icon(ch)
}

fn place_symbol(
    result: &mut Prepared,
    ch: char,
    style: CellStyle,
    cell: Bounds<Pixels>,
    window: &mut Window,
) {
    if !fonts::is_icon(ch) {
        result.glyphs.push((ch, cell, style.foreground));
        return;
    }
    let extent = f32::from(cell.size.width);
    if let Some((offset, line)) = icon(ch, style, extent, result.font_size, window) {
        result
            .lines
            .push((cell.origin + point(px(offset), px(0.)), line));
    }
}

/// A Nerd Font icon from the bundled symbols font, shrunk to fit its cells
/// and centred in them, with the horizontal offset to paint it at.
fn icon(
    ch: char,
    style: CellStyle,
    extent: f32,
    font_size: f32,
    window: &mut Window,
) -> Option<(f32, ShapedLine)> {
    let mut run = style.run(ch.len_utf8());
    run.font = font(super::theme::ICONS);
    let text_system = window.text_system();
    let id = text_system.resolve_font(&run.font);
    let advance = f32::from(text_system.advance(id, px(font_size), ch).ok()?.width);
    let fitted = if advance > extent {
        font_size * extent / advance
    } else {
        font_size
    };
    let line = text_system.shape_line(ch.to_string().into(), px(fitted), &[run], None);
    let offset = ((extent - f32::from(line.width)) / 2.).max(0.);
    Some((offset, line))
}

/// The cursor and any IME preedit text at it.
fn cursor(view: &TerminalView, frame: &Frame, result: &mut Prepared, window: &mut Window) {
    let line_height = view.line_height;
    // No cursor without a live program, so a saved screen never looks interactive.
    if let Some((col, row, style)) = frame.cursor.filter(|_| view.client.connected()) {
        let origin = point(
            px(f32::from(col) * view.cell_width),
            px(f32::from(row) * line_height),
        );
        let bounds = Bounds::new(origin, size(px(view.cell_width), px(line_height)));
        let color = color(frame.cursor_color);
        let cursor = match style {
            CursorVisualStyle::Bar => {
                fill(Bounds::new(origin, size(px(2.), px(line_height))), color)
            }
            CursorVisualStyle::Underline => fill(
                Bounds::new(
                    origin + point(px(0.), px(line_height - 2.)),
                    size(px(view.cell_width), px(2.)),
                ),
                color,
            ),
            _ => quad(
                bounds,
                px(0.),
                transparent_black(),
                px(1.),
                color,
                Default::default(),
            ),
        };
        result.quads.push(cursor);
        if !view.preedit.is_empty() {
            let run = TextRun {
                len: view.preedit.len(),
                font: font(FONT),
                color,
                background_color: Some(result.background),
                underline: Some(UnderlineStyle {
                    thickness: px(1.),
                    color: Some(color),
                    wavy: false,
                }),
                strikethrough: None,
            };
            result.lines.push((
                origin,
                window.text_system().shape_line(
                    view.preedit.clone().into(),
                    px(view.font_size),
                    &[run],
                    None,
                ),
            ));
        }
    }
}

pub(super) fn draw(bounds: Bounds<Pixels>, prepared: Prepared, window: &mut Window, cx: &mut App) {
    window.with_content_mask(Some(ContentMask { bounds }), |window| {
        // The default background is left unpainted, so what is behind shows through.
        for mut quad in prepared.quads {
            quad.bounds.origin += bounds.origin;
            window.paint_quad(quad);
        }
        for (ch, mut cell, color) in prepared.glyphs {
            cell.origin += bounds.origin;
            glyphs::paint(ch, cell, color, prepared.stroke, window);
        }
        for (origin, line) in prepared.lines {
            let _ = line.paint(
                bounds.origin + origin,
                px(prepared.line_height),
                gpui::TextAlign::Left,
                None,
                window,
                cx,
            );
        }
    });
}
