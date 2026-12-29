use super::{glyphs, *};
use crate::{
    desktop::ui::{
        fonts,
        theme::{contrast, luminance, terminal_selection},
    },
    terminal::surface::Cell,
};
use ghostty_vt::{
    render::CursorVisualStyle,
    style::{RgbColor, Underline},
};
use gpui::Font;
use std::sync::Arc;

pub(crate) struct Prepared {
    background: Hsla,
    quads: Vec<PaintQuad>,
    lines: Vec<(Point<Pixels>, ShapedLine)>,
    /// Box-drawing and similar cells, drawn to fill the cell.
    glyphs: Vec<(char, Bounds<Pixels>, Hsla)>,
    stroke: f32,
    font_size: f32,
    line_height: f32,
    font: Font,
    bold: FontWeight,
    /// Letter spacing is on, so every cell is shaped at its own origin.
    per_cell: bool,
    images: Vec<super::images::Shown>,
    /// How far down everything is drawn while the view is between rows.
    shift: Pixels,
}

fn single_char(text: &str) -> Option<char> {
    let mut chars = text.chars();
    chars.next().filter(|_| chars.next().is_none())
}

fn color(color: RgbColor) -> Hsla {
    rgb((u32::from(color.r) << 16) | (u32::from(color.g) << 8) | u32::from(color.b)).into()
}

fn flush_fill(result: &mut Prepared, run: Option<(usize, usize, Hsla)>, cell_width: f32) {
    if let Some((start, end, background)) = run
        && background != result.background
    {
        result.quads.push(fill(
            Bounds::new(
                point(px(start as f32 * cell_width), px(0.)),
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

/// `foreground`, moved toward white or black (whichever its background
/// allows more of) until it reaches `min` contrast. 0 leaves it alone.
fn lift(foreground: RgbColor, background: RgbColor, min: f32) -> RgbColor {
    if min <= 0. || contrast(foreground, background) >= min {
        return foreground;
    }
    let toward: u8 = if luminance(background) < 0.5 { 255 } else { 0 };
    let mix = |from: u8, step: f32| {
        (f32::from(from) + (f32::from(toward) - f32::from(from)) * step).round() as u8
    };
    let mut lifted = foreground;
    for step in 1..=10 {
        let step = step as f32 / 10.;
        lifted = RgbColor {
            r: mix(foreground.r, step),
            g: mix(foreground.g, step),
            b: mix(foreground.b, step),
        };
        if contrast(lifted, background) >= min {
            break;
        }
    }
    lifted
}

/// The last colour pair lifted: neighbouring cells nearly always share one,
/// and lifting costs several `powf` calls.
#[derive(Default)]
struct Lifts(Option<(RgbColor, RgbColor, RgbColor)>);

impl Lifts {
    fn get(&mut self, foreground: RgbColor, background: RgbColor, min: f32) -> RgbColor {
        if let Some((f, b, lifted)) = self.0
            && f == foreground
            && b == background
        {
            return lifted;
        }
        let lifted = lift(foreground, background, min);
        self.0 = Some((foreground, background, lifted));
        lifted
    }
}

impl CellStyle {
    /// `selected` is the text colour on a selected cell.
    fn new(cell: &Cell, selected: Option<Hsla>, min_contrast: f32, lifts: &mut Lifts) -> Self {
        let mut foreground = selected
            .unwrap_or_else(|| color(lifts.get(cell.foreground, cell.background, min_contrast)));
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

    fn run(self, len: usize, base: &Font, bold: FontWeight) -> TextRun {
        let mut font = base.clone();
        if self.bold {
            font.weight = bold;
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
            .map(|(style, len)| style.run(len, &result.font, result.bold))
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

/// One row's paint at y = 0.
#[derive(Default)]
struct RowPaint {
    quads: Vec<PaintQuad>,
    lines: Vec<(Point<Pixels>, ShapedLine)>,
    glyphs: Vec<(char, Bounds<Pixels>, Hsla)>,
}

/// What every row's paint depends on besides its own cells.
#[derive(Clone, PartialEq)]
struct Look {
    cell_width: f32,
    line_height: f32,
    font_size: f32,
    font: Font,
    bold: FontWeight,
    per_cell: bool,
    contrast: f32,
    background: Hsla,
    width: f32,
}

/// Rows painted in earlier frames, by screen row. The core hands over the
/// same `Arc` for a row that did not change, so a row is reused while its
/// `Arc` and the [`Look`] stay the same. Rows under the selection or a solid
/// cursor are always painted afresh.
#[derive(Default)]
pub(crate) struct RowCache {
    look: Option<Look>,
    rows: Vec<Option<(Arc<Vec<Cell>>, RowPaint)>>,
    /// The line above the screen, while the view is between rows.
    above: Option<(Arc<Vec<Cell>>, RowPaint)>,
}

impl Prepared {
    /// Images are laid out at the terminal's own size.
    pub(super) fn scale_images(&mut self, scale: f32) {
        for shown in &mut self.images {
            for bounds in [&mut shown.bounds, &mut shown.clip] {
                bounds.origin *= scale;
                bounds.size = bounds.size.map(|side| side * scale);
            }
        }
    }

    /// Add a row's paint `y` down.
    fn add_row(&mut self, paint: &RowPaint, y: f32) {
        let down = point(px(0.), px(y));
        self.quads.extend(paint.quads.iter().map(|quad| {
            let mut quad = quad.clone();
            quad.bounds.origin += down;
            quad
        }));
        self.lines.extend(
            paint
                .lines
                .iter()
                .map(|(origin, line)| (*origin + down, line.clone())),
        );
        self.glyphs.extend(
            paint
                .glyphs
                .iter()
                .map(|&(ch, cell, color)| (ch, Bounds::new(cell.origin + down, cell.size), color)),
        );
    }
}

pub(crate) fn prepare(view: &TerminalView, cache: &mut RowCache, window: &mut Window) -> Prepared {
    let mut result = Prepared {
        background: crate::desktop::ui::theme::token::pane(),
        quads: Vec::new(),
        lines: Vec::new(),
        glyphs: Vec::new(),
        stroke: glyphs::stroke(view.font_size),
        font_size: view.font_size,
        line_height: view.line_height,
        font: view.text.font(),
        bold: FontWeight(view.text.bold),
        per_cell: view.text.spacing != 0.,
        images: view.images.shown.clone(),
        shift: view.shift(),
    };
    let line_height = view.line_height;
    let Some(frame) = &view.frame else {
        return result;
    };
    result.background = color(frame.background);
    let look = Look {
        cell_width: view.cell_width,
        line_height,
        font_size: view.font_size,
        font: result.font.clone(),
        bold: result.bold,
        per_cell: result.per_cell,
        contrast: view.text.contrast,
        background: result.background,
        width: f32::from(view.bounds.size.width),
    };
    if cache.look.as_ref() != Some(&look) {
        cache.rows.clear();
        cache.above = None;
        cache.look = Some(look);
    }
    cache.rows.resize_with(frame.cells.len(), || None);
    // A solid block cursor draws its character in the background colour.
    let solid = cursor_shape(view, frame)
        .filter(|&(_, _, style)| style == CursorVisualStyle::Block && solid_block(view, window))
        .map(|(col, row, _)| (usize::from(row), usize::from(col)));
    let selected = view.selection.map(|selection| {
        let (a, b) = (selection.anchor.row, selection.head.row);
        a.min(b)..=a.max(b)
    });
    for (row, cells) in frame.cells.iter().enumerate() {
        let y = row as f32 * line_height;
        if y >= f32::from(view.bounds.size.height) {
            break;
        }
        let fresh = solid.is_some_and(|(at, _)| at == row)
            || selected.as_ref().is_some_and(|rows| rows.contains(&row));
        match &cache.rows[row] {
            Some((kept, paint)) if !fresh && Arc::ptr_eq(kept, cells) => result.add_row(paint, y),
            _ => {
                let paint = prepare_row(view, &result, cells, row, solid, window);
                result.add_row(&paint, y);
                cache.rows[row] = (!fresh).then(|| (cells.clone(), paint));
            }
        }
    }
    if let Some(cells) = view.above.as_ref().filter(|_| result.shift > px(0.)) {
        let kept = cache
            .above
            .take()
            .filter(|(kept, _)| Arc::ptr_eq(kept, cells));
        let (_, paint) = cache.above.insert(kept.unwrap_or_else(|| {
            let paint = prepare_row(view, &result, cells, usize::MAX, None, window);
            (cells.clone(), paint)
        }));
        result.add_row(paint, -line_height);
    }
    find_highlights(view, frame, &mut result);
    link_underline(view, &mut result);
    cursor(view, frame, &mut result, window);
    result
}

fn find_highlights(view: &TerminalView, frame: &Frame, result: &mut Prepared) {
    let Some(found) = view.found() else {
        return;
    };
    let tone = crate::desktop::ui::theme::token::Tone::Warm;
    for span in &found.spans {
        let width = frame.cells.get(span.row).map_or(0, |cells| cells.len());
        let (from, to) = (span.cols.0, span.cols.1.min(width));
        if to <= from {
            continue;
        }
        let bounds = Bounds::new(
            point(
                px(from as f32 * view.cell_width),
                px(span.row as f32 * view.line_height),
            ),
            size(
                px((to - from) as f32 * view.cell_width),
                px(view.line_height),
            ),
        );
        result.quads.push(if span.current {
            quad(
                bounds,
                px(2.),
                tone.solid().opacity(0.4),
                px(1.),
                tone.solid(),
                Default::default(),
            )
        } else {
            fill(bounds, tone.tint_strong())
        });
    }
}

/// One row's backgrounds, text and symbols, at y = 0.
fn prepare_row(
    view: &TerminalView,
    base: &Prepared,
    cells: &[Cell],
    row: usize,
    solid: Option<(usize, usize)>,
    window: &mut Window,
) -> RowPaint {
    let mut result = Prepared {
        background: base.background,
        quads: Vec::new(),
        lines: Vec::new(),
        glyphs: Vec::new(),
        stroke: base.stroke,
        font_size: base.font_size,
        line_height: base.line_height,
        font: base.font.clone(),
        bold: base.bold,
        per_cell: base.per_cell,
        images: Vec::new(),
        shift: px(0.),
    };
    let width = f32::from(view.bounds.size.width);
    let at = |col: usize| point(px(col as f32 * view.cell_width), px(0.));
    let mut lifts = Lifts::default();
    let (selection_fill, selection_text) = terminal_selection();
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
            selection_fill
        } else {
            color(cell.background)
        };
        let span = usize::from(cell.width);
        match &mut fill_run {
            Some((_, end, current)) if *end == col && *current == background => *end += span,
            _ => {
                flush_fill(&mut result, fill_run.take(), view.cell_width);
                fill_run = Some((col, col + span, background));
            }
        }
        if cell.text.is_empty()
            || cell.style.invisible
            || cell
                .text
                .starts_with(crate::terminal::placeholders::PLACEHOLDER)
        {
            text.flush(&mut result, window, at);
            continue;
        }
        let mut style = CellStyle::new(
            cell,
            selected.then_some(selection_text),
            view.text.contrast,
            &mut lifts,
        );
        if solid == Some((row, col)) {
            style.foreground = result.background;
        }
        if cell.style.overline {
            result.quads.push(fill(
                Bounds::new(at(col), size(px(view.cell_width * span as f32), px(1.))),
                style.foreground,
            ));
        }
        if let Some(ch) = single_char(&cell.text).filter(|&ch| is_symbol(ch, style)) {
            text.flush(&mut result, window, at);
            let extent = size(px(view.cell_width * span as f32), px(base.line_height));
            place_symbol(&mut result, ch, style, Bounds::new(at(col), extent), window);
            continue;
        }
        if span == 1 && cell.text.len() == 1 && cell.text.is_ascii() && !result.per_cell {
            text.push(col, &cell.text, style);
        } else {
            text.flush(&mut result, window, at);
            text.push(col, &cell.text, style);
            text.flush(&mut result, window, at);
        }
    }
    text.flush(&mut result, window, at);
    flush_fill(&mut result, fill_run, view.cell_width);
    RowPaint {
        quads: result.quads,
        lines: result.lines,
        glyphs: result.glyphs,
    }
}
/// A line under the hovered link's cells.
fn link_underline(view: &TerminalView, result: &mut Prepared) {
    let Some((link, _)) = &view.hover else {
        return;
    };
    let tint = crate::desktop::ui::theme::token::Tone::Accent.solid();
    for &(row, col) in &link.cells {
        let origin = point(
            px(col as f32 * view.cell_width),
            px((row + 1) as f32 * view.line_height - 2.),
        );
        result.quads.push(fill(
            Bounds::new(origin, size(px(view.cell_width), px(1.))),
            tint,
        ));
    }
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
    let icons = font(crate::desktop::ui::theme::ICONS);
    let mut run = style.run(ch.len_utf8(), &icons, FontWeight::BOLD);
    run.font = icons;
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

/// Where the cursor is and its shape, or `None` without a live program, so a
/// saved screen never looks interactive. A block is the terminal's default,
/// so the setting picks the shape then.
fn cursor_shape(view: &TerminalView, frame: &Frame) -> Option<(u16, u16, CursorVisualStyle)> {
    let (col, row, style) = frame
        .cursor
        .filter(|_| view.client.connected() && view.blink_shown)?;
    let style = match (style, view.text.cursor.as_str()) {
        (CursorVisualStyle::Block, "bar") => CursorVisualStyle::Bar,
        (CursorVisualStyle::Block, "underline") => CursorVisualStyle::Underline,
        (style, _) => style,
    };
    Some((col, row, style))
}

/// A focused pane's block cursor is filled; an unfocused one is an outline
/// unless the hollow setting is off.
fn solid_block(view: &TerminalView, window: &Window) -> bool {
    view.focused(window) || !view.text.hollow
}

/// The cursor and any IME preedit text at it.
fn cursor(view: &TerminalView, frame: &Frame, result: &mut Prepared, window: &mut Window) {
    let line_height = view.line_height;
    if let Some((col, row, style)) = cursor_shape(view, frame) {
        let origin = point(
            px(f32::from(col) * view.cell_width),
            px(f32::from(row) * line_height),
        );
        let bounds = Bounds::new(origin, size(px(view.cell_width), px(line_height)));
        let color = color(frame.cursor_color);
        let cursor = match style {
            CursorVisualStyle::Block if solid_block(view, window) => fill(bounds, color),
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
                font: result.font.clone(),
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

pub(crate) fn draw(bounds: Bounds<Pixels>, prepared: Prepared, window: &mut Window, cx: &mut App) {
    let origin = bounds.origin + point(px(0.), prepared.shift);
    window.with_content_mask(Some(ContentMask { bounds }), |window| {
        // The default background is left unpainted, so what is behind shows through.
        for mut quad in prepared.quads {
            quad.bounds.origin += origin;
            window.paint_quad(quad);
        }
        paint_images(bounds, origin, &prepared.images, false, window);
        for (ch, mut cell, color) in prepared.glyphs {
            cell.origin += origin;
            glyphs::paint(ch, cell, color, prepared.stroke, window);
        }
        for (at, line) in prepared.lines {
            let _ = line.paint(
                origin + at,
                px(prepared.line_height),
                gpui::TextAlign::Left,
                None,
                window,
                cx,
            );
        }
        paint_images(bounds, origin, &prepared.images, true, window);
    });
}

/// Kitty images under the text, or over it.
fn paint_images(
    bounds: Bounds<Pixels>,
    origin: Point<Pixels>,
    images: &[super::images::Shown],
    above: bool,
    window: &mut Window,
) {
    for shown in images.iter().filter(|shown| shown.above == above) {
        let offset = |mut rect: Bounds<Pixels>| {
            rect.origin += origin;
            rect
        };
        let _ = window.paint_image(
            offset(shown.clip).intersect(&bounds),
            offset(shown.bounds),
            gpui::Corners::default(),
            shown.image.clone(),
            0,
            false,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{RgbColor, contrast, lift};

    #[test]
    fn dim_text_is_lifted_to_the_minimum_contrast() {
        let dark = RgbColor {
            r: 30,
            g: 30,
            b: 34,
        };
        let dim = RgbColor {
            r: 50,
            g: 50,
            b: 56,
        };
        assert!(contrast(dim, dark) < 3.);
        assert!(contrast(lift(dim, dark, 3.), dark) >= 3.);
        // Readable text and contrast off are left alone.
        let white = RgbColor {
            r: 240,
            g: 240,
            b: 240,
        };
        assert_eq!(lift(white, dark, 4.5), white);
        assert_eq!(lift(dim, dark, 0.), dim);
    }
}
