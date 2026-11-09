//! Explicit UTF-16 protocol conversion. The pinned Base editor uses scalar columns.
use super::{LineType, Rope};
use lsp_types::{Position, Range};
fn line(text: &Rope, row: usize) -> (usize, ropey::RopeSlice<'_>) {
    let row = row.min(text.len_lines(LineType::LF).saturating_sub(1));
    (
        text.line_to_byte_idx(row, LineType::LF),
        text.line(row, LineType::LF),
    )
}
pub fn byte_to_utf16(text: &Rope, byte: usize) -> Position {
    let byte = byte.min(text.len());
    let row = text.byte_to_line_idx(byte, LineType::LF);
    let (start, line) = line(text, row);
    Position::new(row as u32, line.byte_to_utf16_idx(byte - start) as u32)
}
pub fn utf16_to_scalar(text: &Rope, pos: Position) -> Position {
    if pos.line as usize >= text.len_lines(LineType::LF) {
        return byte_to_scalar(text, text.len());
    }
    let (_, line) = line(text, pos.line as usize);
    let units = (pos.character as usize).min(line.len_utf16());
    let byte = line.utf16_to_byte_idx(units);
    Position::new(pos.line, line.byte_to_char_idx(byte) as u32)
}
pub fn byte_to_scalar(text: &Rope, byte: usize) -> Position {
    let byte = byte.min(text.len());
    let row = text.byte_to_line_idx(byte, LineType::LF);
    let (start, line) = line(text, row);
    Position::new(row as u32, line.byte_to_char_idx(byte - start) as u32)
}
pub fn range_to_scalar(text: &Rope, range: Range) -> Range {
    Range::new(
        utf16_to_scalar(text, range.start),
        utf16_to_scalar(text, range.end),
    )
}
/// UTF-16 LSP position to a clamped UTF-8 byte offset; surrogate interiors bias left.
pub fn utf16_to_byte(text: &Rope, pos: Position) -> usize {
    if pos.line as usize >= text.len_lines(LineType::LF) {
        return text.len();
    }
    let (start, line) = line(text, pos.line as usize);
    let mut content_end = line.len();
    while content_end > 0 && matches!(line.get_byte(content_end - 1), Some(b'\r' | b'\n')) {
        content_end -= 1;
    }
    start
        + line
            .utf16_to_byte_idx((pos.character as usize).min(line.len_utf16()))
            .min(content_end)
}
pub fn utf16_range_to_bytes(text: &Rope, range: Range) -> std::ops::Range<usize> {
    let a = utf16_to_byte(text, range.start);
    let b = utf16_to_byte(text, range.end);
    a.min(b)..a.max(b)
}
