//! Custom viewport element: only visible fixed-height rows are shaped and painted.
use gpui::{prelude::*, *};
use std::sync::Arc;

use super::{
    CodeEditor,
    core::{LineType, display::DisplayLine},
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
}
pub(crate) struct EditorElement {
    pub editor: Entity<CodeEditor>,
}
pub(crate) struct Prepaint {
    rows: Vec<RowLayout>,
    gutter: f32,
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
        self.editor.update(cx, |editor, _| {
            let height = editor.options.line_height;
            let count = editor.text().len_lines(LineType::LF);
            let max_scroll =
                (count as f32 * height - f32::from(bounds.size.height) + height).max(0.);
            editor.scroll_y = editor.scroll_y.min(max_scroll);
            let caret = editor.buffer.primary().head;
            let caret_row = editor.text().byte_to_line_idx(caret, LineType::LF);
            if editor.reveal {
                let top = caret_row as f32 * height;
                let bottom = top + height;
                if top < editor.scroll_y {
                    editor.scroll_y = top;
                }
                if bottom > editor.scroll_y + f32::from(bounds.size.height) {
                    editor.scroll_y = (bottom - f32::from(bounds.size.height)).max(0.);
                }
            }
            let first = (editor.scroll_y / height).floor().max(0.) as usize;
            let visible = (f32::from(bounds.size.height) / height).ceil() as usize + 2;
            editor.syntax.viewport(first..(first + visible).min(count));
            let gutter = (count.max(1).ilog10() + 1) as f32 * editor.options.font_size * 0.65 + 24.;
            let style = window.text_style();
            let font = style.font();
            let font_size = px(editor.options.font_size);
            let mut rows = vec![];
            for row in first..(first + visible).min(count) {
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
                    bounds.top() + px(row as f32 * height - editor.scroll_y),
                );
                rows.push(layout);
            }
            if editor.reveal
                && let Some(row) = rows.iter().find(|r| r.row == caret_row)
            {
                let x = f32::from(
                    row.line
                        .x_for_index(row.display.to_display(caret - row.start)),
                );
                let width = (f32::from(bounds.size.width) - gutter - 12.).max(1.);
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
            editor.bounds = Some(bounds);
            editor.rows = rows.clone();
            editor.stats.visible_rows = rows.len();
            Prepaint { rows, gutter }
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
        let matches = editor.matches.clone();
        let diagnostic_index = editor.diagnostics.clone();
        let scroll_y = editor.scroll_y;
        let count = editor.text().len_lines(LineType::LF);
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
                                (bounds.size.width - px(prepaint.gutter)).max(px(0.)),
                                px(height),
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
                    (bounds.size.width - px(prepaint.gutter)).max(px(0.)),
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
                            let left = row.line.x_for_index(row.display.to_display(a));
                            let right = row.line.x_for_index(row.display.to_display(b));
                            window.paint_quad(fill(
                                Bounds::new(
                                    row.origin + point(left, px(0.)),
                                    size((right - left).max(px(2.)), px(height)),
                                ),
                                theme.search,
                            ));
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
                            let left = row.line.x_for_index(row.display.to_display(a));
                            let right = if range.end > row.start + row.source_len {
                                row.line.width + px(8.)
                            } else {
                                row.line.x_for_index(row.display.to_display(b))
                            };
                            window.paint_quad(fill(
                                Bounds::new(
                                    row.origin + point(left, px(0.)),
                                    size((right - left).max(px(1.)), px(height)),
                                ),
                                theme.selection,
                            ));
                        }
                        let _ = row.line.paint(
                            row.origin,
                            px(height),
                            TextAlign::Left,
                            None,
                            window,
                            cx,
                        );
                        if focused && caret_on {
                            for selection in &selections {
                                if selection.head >= row.start
                                    && selection.head <= row.start + row.source_len
                                {
                                    let x = row.line.x_for_index(
                                        row.display.to_display(selection.head - row.start),
                                    );
                                    window.paint_quad(fill(
                                        Bounds::new(
                                            row.origin + point(x, px(0.)),
                                            size(px(1.5), px(height)),
                                        ),
                                        theme.caret,
                                    ));
                                }
                            }
                        }
                    }
                },
            );
            let total = count as f32 * height;
            let viewport = f32::from(bounds.size.height);
            if total > viewport {
                let thumb = (viewport / total * viewport).max(16.);
                let y = scroll_y / (total - viewport).max(1.) * (viewport - thumb);
                window.paint_quad(fill(
                    Bounds::new(
                        point(bounds.right() - px(5.), bounds.top() + px(y)),
                        size(px(4.), px(thumb)),
                    ),
                    theme.muted,
                ));
            }
        });
    }
}
fn severity_rank(s: lsp_types::DiagnosticSeverity) -> u8 {
    match s {
        lsp_types::DiagnosticSeverity::ERROR => 0,
        lsp_types::DiagnosticSeverity::WARNING => 1,
        lsp_types::DiagnosticSeverity::INFORMATION => 2,
        _ => 3,
    }
}
