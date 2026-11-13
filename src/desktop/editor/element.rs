//! Custom viewport element: only visible fixed-height rows are shaped and painted.
use gpui::{prelude::*, *};
use std::sync::Arc;

use super::{
    CodeEditor,
    core::{LineType, display::DisplayLine},
    overview::{
        self, Blocks, Extent, Layout, MINI_CHAR, MINI_ROW, MINIMAP_MIN_TEXT, MINIMAP_WIDTH,
        SCROLLBAR_WIDTH, THUMB_ACTIVE, THUMB_REST,
    },
    wrap::{WRAP_MAX_BYTES, WrapMap, line_source},
};
#[derive(Clone)]
pub(crate) struct RowLayout {
    pub row: usize,
    pub start: usize,
    pub source_len: usize,
    pub display: Arc<DisplayLine>,
    pub weight: usize,
    pub line: ShapedLine,
    pub number: ShapedLine,
    pub origin: Point<Pixels>,
    /// Where wrapped rows start, as display indices; empty unwrapped.
    pub breaks: Vec<usize>,
    /// The x each wrapped row starts at in `line`; the first is 0.
    pub break_x: Vec<Pixels>,
    /// The columns `breaks` were found for; `None` unwrapped.
    pub wrapped_at: Option<usize>,
}
impl RowLayout {
    /// Find where the line breaks at `columns`, or clear it unwrapped.
    fn wrap_to(&mut self, columns: Option<usize>) {
        self.wrapped_at = columns;
        match columns {
            Some(columns) => {
                self.breaks = self.display.wrap(columns);
                self.break_x = std::iter::once(px(0.))
                    .chain(self.breaks.iter().map(|&b| self.line.x_for_index(b)))
                    .collect();
            }
            None => {
                self.breaks.clear();
                self.break_x.clear();
            }
        }
    }
    /// Screen rows this line takes.
    pub fn rows(&self) -> usize {
        self.breaks.len() + 1
    }
    /// Which wrapped row a display index is drawn on.
    pub fn row_of(&self, display: usize) -> usize {
        self.breaks.partition_point(|&b| b <= display)
    }
    fn row_x(&self, row: usize) -> Pixels {
        self.break_x.get(row).copied().unwrap_or_default()
    }
    /// Where a display index is drawn, from `origin`.
    pub fn position(&self, display: usize, height: f32) -> Point<Pixels> {
        let row = self.row_of(display);
        point(
            self.line.x_for_index(display) - self.row_x(row),
            px(row as f32 * height),
        )
    }
    /// The display index nearest a point given from `origin`.
    pub fn index_at(&self, local: Point<Pixels>, height: f32) -> usize {
        let row = ((f32::from(local.y) / height).floor().max(0.) as usize).min(self.rows() - 1);
        let start = if row == 0 { 0 } else { self.breaks[row - 1] };
        let index = self.line.closest_index_for_x(local.x + self.row_x(row));
        match self.breaks.get(row) {
            // Past a wrapped row's end: before its last character, which
            // the next row's start would otherwise take.
            Some(&end) => {
                let mut last = end.saturating_sub(1).max(start);
                while last > start && !self.line.text.is_char_boundary(last) {
                    last -= 1;
                }
                index.clamp(start, last)
            }
            None => index.max(start),
        }
    }
    /// Rectangles from `origin` covering display `a..b`, one per wrapped
    /// row; `past_end` runs the last one on past the text.
    pub fn spans(&self, a: usize, b: usize, past_end: bool, height: f32) -> Vec<Bounds<Pixels>> {
        let (first, last) = (self.row_of(a), self.row_of(b));
        (first..=last)
            .map(|row| {
                let left = if row == first {
                    self.line.x_for_index(a)
                } else {
                    self.row_x(row)
                };
                let right = if row < last {
                    self.line.x_for_index(self.breaks[row])
                } else if past_end {
                    self.line.width + px(8.)
                } else {
                    self.line.x_for_index(b)
                };
                Bounds::new(
                    point(left - self.row_x(row), px(row as f32 * height)),
                    size((right - left).max(px(1.)), px(height)),
                )
            })
            .collect()
    }
}
pub(crate) struct EditorElement {
    pub editor: Entity<CodeEditor>,
}
pub(crate) struct Prepaint {
    rows: Vec<RowLayout>,
    gutter: f32,
    /// The width the minimap and scrollbar take at the right.
    reserved: f32,
    /// The minimap's lines, each with its text row.
    minimap: Vec<(usize, Blocks)>,
    hitbox: Hitbox,
}
impl IntoElement for EditorElement {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}
impl Element for EditorElement {
    type RequestLayoutState = ();
    type PrepaintState = Prepaint;
    fn id(&self) -> Option<ElementId> {
        Some("editor-viewport".into())
    }
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }
    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        (window.request_layout(style, [], cx), ())
    }
    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Prepaint {
        let focus = self.editor.read(cx).focus.clone();
        window.set_focus_handle(&focus, cx);
        self.editor.update(cx, |editor, editor_cx| {
            let height = editor.options.line_height;
            let count = editor.text().len_lines(LineType::LF);
            let viewport = f32::from(bounds.size.height);
            let gutter = (count.max(1).ilog10() + 1) as f32 * editor.options.font_size * 0.65 + 24.;
            let style = window.text_style();
            let font = style.font();
            let font_size = px(editor.options.font_size);
            let columns =
                (editor.options.word_wrap && editor.text().len() <= WRAP_MAX_BYTES).then(|| {
                    // A cell's width as text is drawn; GPUI caches the shape.
                    let probe = window.text_system().shape_line(
                        "0000000000".into(),
                        font_size,
                        &[TextRun {
                            len: 10,
                            font: font.clone(),
                            color: editor.options.theme.foreground,
                            background_color: None,
                            underline: None,
                            strikethrough: None,
                        }],
                        None,
                    );
                    let em = f32::from(probe.width) / 10.;
                    let width = f32::from(bounds.size.width) - gutter - SCROLLBAR_WIDTH - 12.;
                    ((width / em.max(1.)).floor() as usize).max(8)
                });
            let columns = editor.sync_wrap(columns, editor_cx);
            // Out of the editor while laying out, put back at the end.
            let wrap_map = editor.wrap.take();
            let wrap = wrap_map.as_ref();
            let top = |row: usize| wrap.map_or(row, |w| w.top(row));
            let total = wrap.map_or(count, WrapMap::total);
            let max_scroll = (total as f32 * height - viewport + height).max(0.);
            editor.scroll_y = editor.scroll_y.min(max_scroll);
            let caret = editor.buffer.primary().head;
            let caret_row = editor.text().byte_to_line_idx(caret, LineType::LF);
            if editor.reveal {
                let sub = columns.map_or(0, |columns| {
                    let start = editor.text().line_to_byte_idx(caret_row, LineType::LF);
                    let source = line_source(
                        editor.text(),
                        caret_row,
                        editor.options.max_rendered_line_bytes,
                    );
                    let display = DisplayLine::new(&source, editor.options.tab_size);
                    let at = display.to_display(caret - start);
                    display.wrap(columns).partition_point(|&b| b <= at)
                });
                let top = (top(caret_row) + sub) as f32 * height;
                let bottom = top + height;
                if top < editor.scroll_y {
                    editor.scroll_y = top;
                }
                if bottom > editor.scroll_y + viewport {
                    editor.scroll_y = (bottom - viewport).max(0.);
                }
            }
            let first_visual = (editor.scroll_y / height).floor().max(0.) as usize;
            let first = wrap.map_or(first_visual, |w| w.locate(first_visual).0);
            let bottom_visual = ((editor.scroll_y + viewport) / height).ceil() as usize + 1;
            let mut end = first;
            while end < count && top(end) <= bottom_visual {
                end += 1;
            }
            editor.syntax.viewport(first..end);
            let free = f32::from(bounds.size.width) - gutter - SCROLLBAR_WIDTH - MINIMAP_WIDTH;
            // The minimap draws whole lines, so it is hidden while wrapping.
            let show_minimap =
                columns.is_none() && editor.options.minimap && free >= MINIMAP_MIN_TEXT;
            let reserved = SCROLLBAR_WIDTH + if show_minimap { MINIMAP_WIDTH } else { 0. };
            if columns.is_some() {
                editor.scroll_x = 0.;
            }
            let tops: Vec<usize> = (first..end).map(top).collect();
            let mut rows = vec![];
            for row in first..end {
                let mut layout = if let Some(cached) = editor.cache.get(&row) {
                    editor.stats.shape_cache_hits += 1;
                    cached.clone()
                } else {
                    let start = editor.text().line_to_byte_idx(row, LineType::LF);
                    let slice = editor.text().line(row, LineType::LF);
                    let mut length = slice.len().min(editor.options.max_rendered_line_bytes);
                    while length > 0 && !slice.is_char_boundary(length) {
                        length -= 1;
                    }
                    let source = slice.slice(..length).to_string();
                    let source = source.trim_end_matches(['\r', '\n']);
                    let source_len = source.len();
                    let display = Arc::new(DisplayLine::new(source, editor.options.tab_size));
                    let syntax = editor.syntax.colours(row);
                    let diagnostics = editor.diagnostics.query(start..start + source_len.max(1));
                    let mut boundaries = vec![0, source_len];
                    if let Some(runs) = &syntax {
                        for run in runs.iter() {
                            boundaries.push(run.bytes.start.min(source_len));
                            boundaries.push(run.bytes.end.min(source_len));
                        }
                    }
                    for diagnostic in &diagnostics {
                        boundaries
                            .push(diagnostic.bytes.start.saturating_sub(start).min(source_len));
                        boundaries.push(diagnostic.bytes.end.saturating_sub(start).min(source_len));
                    }
                    if let Some(marked) = &editor.marked
                        && marked.start < start + source_len
                        && marked.end > start
                    {
                        boundaries.push(marked.start.saturating_sub(start).min(source_len));
                        boundaries.push(marked.end.saturating_sub(start).min(source_len));
                    }
                    boundaries.sort_unstable();
                    boundaries.dedup();
                    // Colours kept from before an edit can split a character.
                    boundaries.retain(|&at| source.is_char_boundary(at));
                    let mut runs = vec![];
                    let mut token_index = 0;
                    for pair in boundaries.windows(2) {
                        let a = pair[0];
                        let b = pair[1];
                        if a == b {
                            continue;
                        }
                        let token = syntax.as_ref().and_then(|runs| {
                            while token_index < runs.len() && runs[token_index].bytes.end <= a {
                                token_index += 1;
                            }
                            runs.get(token_index)
                                .filter(|run| run.bytes.contains(&a))
                                .map(|run| run.token)
                        });
                        let color = token.map_or(editor.options.theme.foreground, |t| {
                            editor.options.theme.token(t)
                        });
                        let diagnostic = diagnostics
                            .iter()
                            .filter(|d| d.bytes.start < start + b && d.bytes.end > start + a)
                            .min_by_key(|d| severity_rank(d.severity));
                        let marked = editor
                            .marked
                            .as_ref()
                            .is_some_and(|r| r.start < start + b && r.end > start + a);
                        let underline = diagnostic
                            .map(|d| UnderlineStyle {
                                color: Some(editor.options.theme.severity(d.severity)),
                                thickness: px(1.),
                                wavy: true,
                            })
                            .or_else(|| {
                                marked.then_some(UnderlineStyle {
                                    color: Some(editor.options.theme.foreground),
                                    thickness: px(1.),
                                    wavy: false,
                                })
                            });
                        runs.push(TextRun {
                            len: display.to_display(b) - display.to_display(a),
                            font: super::theme::token_font(&font, token),
                            color,
                            background_color: None,
                            underline,
                            strikethrough: None,
                        });
                    }
                    let line = window.text_system().shape_line(
                        display.text.clone().into(),
                        font_size,
                        &runs,
                        None,
                    );
                    let number_text = (row + 1).to_string();
                    let number = window.text_system().shape_line(
                        number_text.clone().into(),
                        font_size,
                        &[TextRun {
                            len: number_text.len(),
                            font: font.clone(),
                            color: editor.options.theme.muted,
                            background_color: None,
                            underline: None,
                            strikethrough: None,
                        }],
                        None,
                    );
                    let weight = display.estimated_bytes()
                        + line.text.len()
                        + line
                            .runs
                            .iter()
                            .map(|r| r.glyphs.capacity() * std::mem::size_of::<ShapedGlyph>())
                            .sum::<usize>()
                        + number.text.len();
                    let layout = RowLayout {
                        weight,
                        row,
                        start,
                        source_len,
                        display,
                        line,
                        number,
                        origin: bounds.origin,
                        breaks: Vec::new(),
                        break_x: Vec::new(),
                        wrapped_at: None,
                    };
                    editor.stats.shaped_lines += 1;
                    if weight <= editor.options.shaped_byte_limit {
                        if let Some((_, old)) = editor.cache.push(row, layout.clone()) {
                            editor.cache_bytes = editor.cache_bytes.saturating_sub(old.weight);
                        }
                        editor.cache_bytes += weight;
                        while editor.cache_bytes > editor.options.shaped_byte_limit {
                            if let Some((_, old)) = editor.cache.pop_lru() {
                                editor.cache_bytes = editor.cache_bytes.saturating_sub(old.weight);
                            } else {
                                break;
                            }
                        }
                    }
                    layout
                };
                layout.origin = point(
                    bounds.left() + px(gutter - editor.scroll_x),
                    bounds.top() + px(tops[row - first] as f32 * height - editor.scroll_y),
                );
                // Found once per line and width, then kept with the layout.
                if layout.wrapped_at != columns {
                    layout.wrap_to(columns);
                    if let Some(cached) = editor.cache.peek_mut(&row) {
                        cached.breaks.clone_from(&layout.breaks);
                        cached.break_x.clone_from(&layout.break_x);
                        cached.wrapped_at = columns;
                    }
                }
                rows.push(layout);
            }
            editor.wrap = wrap_map;
            if editor.reveal
                && columns.is_none()
                && let Some(row) = rows.iter().find(|r| r.row == caret_row)
            {
                let x = f32::from(
                    row.line
                        .x_for_index(row.display.to_display(caret - row.start)),
                );
                let width = (f32::from(bounds.size.width) - gutter - reserved - 12.).max(1.);
                let old = editor.scroll_x;
                if x < old {
                    editor.scroll_x = x;
                } else if x > old + width {
                    editor.scroll_x = x - width;
                }
                for row in &mut rows {
                    row.origin.x += px(old - editor.scroll_x);
                }
            }
            editor.reveal = false;
            let extent = Extent {
                rows: total,
                row_height: height,
                viewport: f32::from(bounds.size.height),
                scroll: editor.scroll_y,
            };
            let right = bounds.right();
            let strip = |left: f32, width: f32| {
                Bounds::new(
                    point(right - px(left), bounds.top()),
                    size(px(width), bounds.size.height),
                )
            };
            let minimap = show_minimap.then(|| strip(reserved, MINIMAP_WIDTH));
            let minimap_lines = if show_minimap {
                minimap_lines(editor, &extent, first..end)
            } else {
                Vec::new()
            };
            editor.overview = Some(Layout {
                extent,
                minimap,
                scrollbar: strip(SCROLLBAR_WIDTH, SCROLLBAR_WIDTH),
            });
            let hitbox = window.insert_hitbox(strip(reserved, reserved), HitboxBehavior::Normal);
            editor.bounds = Some(bounds);
            editor.rows = rows.clone();
            editor.stats.visible_rows = rows.len();
            Prepaint {
                rows,
                gutter,
                reserved,
                minimap: minimap_lines,
                hitbox,
            }
        })
    }
    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        prepaint: &mut Prepaint,
        window: &mut Window,
        cx: &mut App,
    ) {
        let editor = self.editor.read(cx);
        let theme = editor.options.theme.clone();
        let selections = editor.selections().to_vec();
        let focus = editor.focus.clone();
        let height = editor.options.line_height;
        let focused = focus.is_focused(window);
        let caret_on = editor.caret_on;
        let show_whitespace = editor.options.show_whitespace;
        let font_size = editor.options.font_size;
        let matches = editor.matches.clone();
        let diagnostic_index = editor.diagnostics.clone();
        let link = editor.link.clone();
        let underline = px((font_size * 0.07).max(1.));
        let overview = editor.overview;
        let watched = self.editor.clone();
        window.on_modifiers_changed(move |event, window, cx| {
            let at = window.mouse_position();
            let inside = bounds.contains(&at) && !overview.is_some_and(|o| o.contains(at));
            let at = (event.modifiers.control && inside).then_some(at);
            watched.update(cx, |editor, cx| editor.point_link(at, cx));
        });
        window.handle_input(
            &focus,
            ElementInputHandler::new(bounds, self.editor.clone()),
            cx,
        );
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            window.paint_quad(fill(bounds, theme.background));
            window.paint_quad(fill(
                Bounds::new(
                    bounds.origin,
                    size(px(prepaint.gutter - 6.), bounds.size.height),
                ),
                theme.gutter,
            ));
            for row in &prepaint.rows {
                if selections[0].head >= row.start
                    && selections[0].head <= row.start + row.source_len
                {
                    window.paint_quad(fill(
                        Bounds::new(
                            point(bounds.left() + px(prepaint.gutter), row.origin.y),
                            size(
                                (bounds.size.width - px(prepaint.gutter + prepaint.reserved))
                                    .max(px(0.)),
                                px(height * row.rows() as f32),
                            ),
                        ),
                        theme.active_line,
                    ));
                }
                let num_origin = point(
                    bounds.left() + px(prepaint.gutter - 16.) - row.number.width,
                    row.origin.y,
                );
                let _ = row
                    .number
                    .paint(num_origin, px(height), TextAlign::Left, None, window, cx);
                if let Some(d) = diagnostic_index
                    .query(row.start..row.start + row.source_len + 1)
                    .into_iter()
                    .min_by_key(|d| severity_rank(d.severity))
                {
                    window.paint_quad(fill(
                        Bounds::new(
                            point(bounds.left() + px(3.), row.origin.y + px(height * 0.35)),
                            size(px(4.), px(height * 0.3)),
                        ),
                        theme.severity(d.severity),
                    ));
                }
            }
            let text_bounds = Bounds::new(
                point(bounds.left() + px(prepaint.gutter), bounds.top()),
                size(
                    (bounds.size.width - px(prepaint.gutter + prepaint.reserved)).max(px(0.)),
                    bounds.size.height,
                ),
            );
            window.with_content_mask(
                Some(ContentMask {
                    bounds: text_bounds,
                }),
                |window| {
                    for row in &prepaint.rows {
                        let row_end = row.start + row.source_len;
                        let first = matches.partition_point(|m| m.end <= row.start);
                        for m in matches[first..].iter().take_while(|m| m.start <= row_end) {
                            let a = m.start.saturating_sub(row.start).min(row.source_len);
                            let b = m.end.saturating_sub(row.start).min(row.source_len);
                            let (a, b) = (row.display.to_display(a), row.display.to_display(b));
                            for span in row.spans(a, b, false, height) {
                                let width = span.size.width.max(px(2.));
                                window.paint_quad(fill(
                                    Bounds::new(
                                        row.origin + span.origin,
                                        size(width, span.size.height),
                                    ),
                                    theme.search,
                                ));
                            }
                        }
                        for selection in &selections {
                            let range = selection.range();
                            if range.is_empty()
                                || range.end <= row.start
                                || range.start > row.start + row.source_len
                            {
                                continue;
                            }
                            let a = range.start.saturating_sub(row.start).min(row.source_len);
                            let b = range.end.saturating_sub(row.start).min(row.source_len);
                            let past_end = range.end > row.start + row.source_len;
                            let (a, b) = (row.display.to_display(a), row.display.to_display(b));
                            for span in row.spans(a, b, past_end, height) {
                                window.paint_quad(fill(
                                    Bounds::new(row.origin + span.origin, span.size),
                                    theme.selection,
                                ));
                            }
                        }
                        paint_line(row, height, text_bounds, window, cx);
                        if let Some(link) = &link
                            && link.start <= row_end
                            && link.end > row.start
                        {
                            let a = link.start.saturating_sub(row.start).min(row.source_len);
                            let b = link.end.saturating_sub(row.start).min(row.source_len);
                            let (a, b) = (row.display.to_display(a), row.display.to_display(b));
                            for span in row.spans(a, b, false, height) {
                                let bottom = span.origin.y + span.size.height - underline * 2.;
                                window.paint_quad(fill(
                                    Bounds::new(
                                        row.origin + point(span.origin.x, bottom),
                                        size(span.size.width, underline),
                                    ),
                                    theme.foreground,
                                ));
                            }
                        }
                        if show_whitespace {
                            paint_whitespace(row, height, font_size, theme.muted, window);
                        }
                        if focused && caret_on {
                            for selection in &selections {
                                if selection.head >= row.start
                                    && selection.head <= row.start + row.source_len
                                {
                                    let at = row.position(
                                        row.display.to_display(selection.head - row.start),
                                        height,
                                    );
                                    window.paint_quad(fill(
                                        Bounds::new(row.origin + at, size(px(1.5), px(height))),
                                        theme.caret,
                                    ));
                                }
                            }
                        }
                    }
                },
            );
        });
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            paint_overview(self.editor.read(cx), &prepaint.minimap, &theme, window);
        });
        window.set_cursor_style(CursorStyle::Arrow, &prepaint.hitbox);
    }
}

/// The line's text, each wrapped row drawn from its own part of it.
fn paint_line(
    row: &RowLayout,
    height: f32,
    text_bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    if row.breaks.is_empty() {
        let _ = row
            .line
            .paint(row.origin, px(height), TextAlign::Left, None, window, cx);
        return;
    }
    for (index, &x) in row.break_x.iter().enumerate() {
        let y = row.origin.y + px(index as f32 * height);
        // Up to where the next row starts; the last runs to the edge.
        let width = match row.break_x.get(index + 1) {
            Some(&next) => row.origin.x + (next - x) - text_bounds.left(),
            None => text_bounds.size.width,
        };
        let band = Bounds::new(point(text_bounds.left(), y), size(width, px(height)));
        window.with_content_mask(Some(ContentMask { bounds: band }), |window| {
            let origin = point(row.origin.x - x, y);
            let _ = row
                .line
                .paint(origin, px(height), TextAlign::Left, None, window, cx);
        });
    }
}

/// A dot in each space and an arrow across each tab.
fn paint_whitespace(
    row: &RowLayout,
    height: f32,
    font_size: f32,
    colour: Hsla,
    window: &mut Window,
) {
    let middle = height / 2.;
    let dot = (font_size * 0.2).max(2.);
    let stroke = (font_size * 0.07).max(1.);
    for (range, tab) in row.display.whitespace() {
        let at = row.position(range.start, height);
        let width = f32::from(row.line.x_for_index(range.end) - row.line.x_for_index(range.start));
        let (left, right) = (f32::from(at.x), f32::from(at.x) + width);
        let middle = f32::from(at.y) + middle;
        let mark = if tab {
            let (start, end) = (left + 2., (right - 2.).max(left + 3.));
            Bounds::new(
                point(px(start), px(middle - stroke / 2.)),
                size(px(end - start), px(stroke)),
            )
        } else {
            let centre = (left + right) / 2.;
            Bounds::new(
                point(px(centre - dot / 2.), px(middle - dot / 2.)),
                size(px(dot), px(dot)),
            )
        };
        let round = if tab { 0. } else { dot / 2. };
        window.paint_quad(
            fill(Bounds::new(row.origin + mark.origin, mark.size), colour).corner_radii(px(round)),
        );
        if tab {
            // The arrow's head, at its right end.
            let tip = right - 2.;
            let head = stroke * 2.5;
            for step in 1..=3 {
                let back = head * step as f32 / 3.;
                for dy in [-back, back - stroke] {
                    window.paint_quad(fill(
                        Bounds::new(
                            row.origin + point(px(tip - back), px(middle - stroke / 2. + dy)),
                            size(px(stroke), px(stroke)),
                        ),
                        colour,
                    ));
                }
            }
        }
    }
}

/// The minimap's line blocks and slider, and the scrollbar thumb.
fn paint_overview(
    editor: &CodeEditor,
    lines: &[(usize, Blocks)],
    theme: &super::EditorTheme,
    window: &mut Window,
) {
    let Some(layout) = editor.overview else {
        return;
    };
    let extent = layout.extent;
    let active = editor.overview_hover || editor.scroll_drag.is_some();
    if let Some(minimap) = layout.minimap {
        let offset = extent.minimap_offset();
        for (row, blocks) in lines {
            let y = minimap.top() + px(*row as f32 * MINI_ROW - offset);
            for block in blocks.iter() {
                let colour = block.token.map_or(theme.foreground, |t| theme.token(t));
                window.paint_quad(fill(
                    Bounds::new(
                        point(minimap.left() + px(4. + block.start as f32 * MINI_CHAR), y),
                        size(px(block.length as f32 * MINI_CHAR), px(MINI_ROW - 1.)),
                    ),
                    colour.opacity(0.6),
                ));
            }
        }
        let (top, length) = extent.slider();
        window.paint_quad(fill(
            Bounds::new(
                point(minimap.left(), minimap.top() + px(top)),
                size(minimap.size.width, px(length)),
            ),
            theme.foreground.opacity(if active { 0.12 } else { 0.06 }),
        ));
    }
    if let Some((top, length)) = extent.thumb() {
        let width = if active { THUMB_ACTIVE } else { THUMB_REST };
        let bar = layout.scrollbar;
        window.paint_quad(
            fill(
                Bounds::new(
                    point(bar.right() - px(width + 2.), bar.top() + px(top)),
                    size(px(width), px(length)),
                ),
                theme.muted.opacity(if active { 0.8 } else { 0.5 }),
            )
            .corner_radii(px(width / 2.)),
        );
    }
}

/// The minimap's lines, from the cache where they are already built. The
/// lines on screen are coloured first, then the rest of the minimap's.
fn minimap_lines(
    editor: &mut CodeEditor,
    extent: &Extent,
    shown: std::ops::Range<usize>,
) -> Vec<(usize, Blocks)> {
    let rows = extent.minimap_rows();
    if editor.syntax.fresh(shown) && !editor.syntax.fresh(rows.clone()) {
        editor.syntax.viewport(rows.clone());
    }
    let columns = ((MINIMAP_WIDTH - 8.) / MINI_CHAR) as usize;
    let tab = editor.options.tab_size;
    let key = (editor.revision(), tab);
    let mut cache = std::mem::take(&mut editor.minimap_cache);
    let lines = rows
        .map(|row| {
            let blocks = cache.row(key, row, || {
                let runs = editor.syntax.line(row);
                let blocks = overview::blocks(
                    editor.text().line(row, LineType::LF).chars(),
                    runs.as_ref().map(|runs| runs.as_slice()),
                    tab,
                    columns,
                );
                (blocks, runs.is_some())
            });
            (row, blocks)
        })
        .collect();
    editor.minimap_cache = cache;
    lines
}
fn severity_rank(s: lsp_types::DiagnosticSeverity) -> u8 {
    match s {
        lsp_types::DiagnosticSeverity::ERROR => 0,
        lsp_types::DiagnosticSeverity::WARNING => 1,
        lsp_types::DiagnosticSeverity::INFORMATION => 2,
        _ => 3,
    }
}
