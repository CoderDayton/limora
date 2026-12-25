use super::{
    CodeEditor, EditorEvent,
    core::{LineType, buffer::Selection, motion, pairs},
    overview::Drag as ScrollDrag,
};
use crate::desktop::platform::keys::{MAC, held};
use gpui::{prelude::*, *};
use std::ops::Range;

actions!(
    fast_editor,
    [
        Backspace,
        Delete,
        Left,
        Right,
        Up,
        Down,
        SelectLeft,
        SelectRight,
        SelectUp,
        SelectDown,
        SelectAll,
        Home,
        End,
        Enter,
        Tab,
        Outdent,
        Undo,
        Redo,
        Copy,
        Cut,
        Paste,
        Escape,
        Complete,
        Definition,
        References,
        Format,
        WordLeft,
        WordRight,
        SelectWordLeft,
        SelectWordRight,
        DeleteWordLeft,
        DeleteWordRight,
        SelectHome,
        SelectEnd,
        DocumentStart,
        DocumentEnd,
        SelectDocumentStart,
        SelectDocumentEnd,
        PageUp,
        PageDown,
        SelectPageUp,
        SelectPageDown
    ]
);
struct Bindings;
impl Global for Bindings {}
/// Optional explicit setup; constructing an editor also installs these once per App.
pub fn init(cx: &mut App) {
    if cx.try_global::<Bindings>().is_some() {
        return;
    }
    cx.set_global(Bindings);
    cx.bind_keys([
        KeyBinding::new("backspace", Backspace, Some("FastCodeEditor")),
        KeyBinding::new("delete", Delete, Some("FastCodeEditor")),
        KeyBinding::new("left", Left, Some("FastCodeEditor")),
        KeyBinding::new("right", Right, Some("FastCodeEditor")),
        KeyBinding::new("up", Up, Some("FastCodeEditor")),
        KeyBinding::new("down", Down, Some("FastCodeEditor")),
        KeyBinding::new("shift-left", SelectLeft, Some("FastCodeEditor")),
        KeyBinding::new("shift-right", SelectRight, Some("FastCodeEditor")),
        KeyBinding::new("shift-up", SelectUp, Some("FastCodeEditor")),
        KeyBinding::new("shift-down", SelectDown, Some("FastCodeEditor")),
        KeyBinding::new("home", Home, Some("FastCodeEditor")),
        KeyBinding::new("end", End, Some("FastCodeEditor")),
        KeyBinding::new("shift-home", SelectHome, Some("FastCodeEditor")),
        KeyBinding::new("shift-end", SelectEnd, Some("FastCodeEditor")),
        KeyBinding::new("ctrl-home", DocumentStart, Some("FastCodeEditor")),
        KeyBinding::new("ctrl-end", DocumentEnd, Some("FastCodeEditor")),
        KeyBinding::new(
            "ctrl-shift-home",
            SelectDocumentStart,
            Some("FastCodeEditor"),
        ),
        KeyBinding::new("ctrl-shift-end", SelectDocumentEnd, Some("FastCodeEditor")),
        KeyBinding::new("ctrl-left", WordLeft, Some("FastCodeEditor")),
        KeyBinding::new("ctrl-right", WordRight, Some("FastCodeEditor")),
        KeyBinding::new("alt-left", WordLeft, Some("FastCodeEditor")),
        KeyBinding::new("alt-right", WordRight, Some("FastCodeEditor")),
        KeyBinding::new("ctrl-shift-left", SelectWordLeft, Some("FastCodeEditor")),
        KeyBinding::new("ctrl-shift-right", SelectWordRight, Some("FastCodeEditor")),
        KeyBinding::new("alt-shift-left", SelectWordLeft, Some("FastCodeEditor")),
        KeyBinding::new("alt-shift-right", SelectWordRight, Some("FastCodeEditor")),
        KeyBinding::new("ctrl-backspace", DeleteWordLeft, Some("FastCodeEditor")),
        KeyBinding::new("ctrl-delete", DeleteWordRight, Some("FastCodeEditor")),
        KeyBinding::new("alt-backspace", DeleteWordLeft, Some("FastCodeEditor")),
        KeyBinding::new("pageup", PageUp, Some("FastCodeEditor")),
        KeyBinding::new("pagedown", PageDown, Some("FastCodeEditor")),
        KeyBinding::new("shift-pageup", SelectPageUp, Some("FastCodeEditor")),
        KeyBinding::new("shift-pagedown", SelectPageDown, Some("FastCodeEditor")),
        KeyBinding::new("enter", Enter, Some("FastCodeEditor")),
        KeyBinding::new("tab", Tab, Some("FastCodeEditor")),
        KeyBinding::new("shift-tab", Outdent, Some("FastCodeEditor")),
        KeyBinding::new("escape", Escape, Some("FastCodeEditor")),
        KeyBinding::new("ctrl-space", Complete, Some("FastCodeEditor")),
        KeyBinding::new("f12", Definition, Some("FastCodeEditor")),
        KeyBinding::new("shift-f12", References, Some("FastCodeEditor")),
        KeyBinding::new("ctrl-shift-i", Format, Some("FastCodeEditor")),
    ]);
    cx.bind_keys([
        KeyBinding::new("ctrl-a", SelectAll, Some("FastCodeEditor")),
        KeyBinding::new("ctrl-z", Undo, Some("FastCodeEditor")),
        KeyBinding::new("ctrl-shift-z", Redo, Some("FastCodeEditor")),
        KeyBinding::new("ctrl-c", Copy, Some("FastCodeEditor")),
        KeyBinding::new("ctrl-x", Cut, Some("FastCodeEditor")),
        KeyBinding::new("ctrl-v", Paste, Some("FastCodeEditor")),
        KeyBinding::new("cmd-a", SelectAll, Some("FastCodeEditor")),
        KeyBinding::new("cmd-z", Undo, Some("FastCodeEditor")),
        KeyBinding::new("cmd-shift-z", Redo, Some("FastCodeEditor")),
        KeyBinding::new("cmd-c", Copy, Some("FastCodeEditor")),
        KeyBinding::new("cmd-x", Cut, Some("FastCodeEditor")),
        KeyBinding::new("cmd-v", Paste, Some("FastCodeEditor")),
    ]);
    if MAC {
        let at = Some("FastCodeEditor");
        cx.bind_keys([
            KeyBinding::new("cmd-left", Home, at),
            KeyBinding::new("cmd-right", End, at),
            KeyBinding::new("cmd-shift-left", SelectHome, at),
            KeyBinding::new("cmd-shift-right", SelectEnd, at),
            KeyBinding::new("cmd-up", DocumentStart, at),
            KeyBinding::new("cmd-down", DocumentEnd, at),
            KeyBinding::new("cmd-shift-up", SelectDocumentStart, at),
            KeyBinding::new("cmd-shift-down", SelectDocumentEnd, at),
            KeyBinding::new("alt-delete", DeleteWordRight, at),
            KeyBinding::new("cmd-shift-i", Format, at),
        ]);
    }
}
impl CodeEditor {
    fn move_horizontal(
        &mut self,
        right: bool,
        extend: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.buffer.commit_composition();
        self.marked = None;
        let selections = self
            .buffer
            .selections()
            .iter()
            .map(|&s| {
                let head = if !extend && !s.range().is_empty() {
                    if right {
                        s.range().end
                    } else {
                        s.range().start
                    }
                } else if right {
                    self.buffer.next_grapheme(s.head)
                } else {
                    self.buffer.previous_grapheme(s.head)
                };
                Selection {
                    anchor: if extend { s.anchor } else { head },
                    head,
                }
            })
            .collect();
        let _ = self.buffer.set_selections(selections);
        self.preferred_x = None;
        self.reveal = true;
        self.notify_selection(window, cx);
    }
    /// Move every caret to the byte `target` picks for it; `extend` keeps
    /// each anchor, selecting.
    fn move_each(
        &mut self,
        extend: bool,
        window: &Window,
        cx: &mut Context<Self>,
        target: impl Fn(&Self, Selection) -> usize,
    ) {
        self.buffer.commit_composition();
        self.marked = None;
        let selections = self
            .buffer
            .selections()
            .iter()
            .map(|&s| {
                let head = target(self, s);
                Selection {
                    anchor: if extend { s.anchor } else { head },
                    head,
                }
            })
            .collect();
        let _ = self.buffer.set_selections(selections);
        self.preferred_x = None;
        self.reveal = true;
        self.notify_selection(window, cx);
    }
    /// A caret's x within its line: as drawn, or estimated off screen.
    fn caret_x(&self, byte: usize) -> Pixels {
        let row = self.text().byte_to_line_idx(byte, LineType::LF);
        let start = self.text().line_to_byte_idx(row, LineType::LF);
        let height = self.options.line_height;
        self.rows
            .iter()
            .find(|r| r.row == row)
            .map(|r| r.position(r.display.to_display(byte - start), height).x)
            .unwrap_or_else(|| {
                let chars =
                    self.text().byte_to_char_idx(byte) - self.text().byte_to_char_idx(start);
                px(chars as f32 * self.options.font_size * 0.6)
            })
    }
    /// The byte nearest `x` on a line.
    fn byte_at_x(&self, row: usize, x: Pixels) -> usize {
        let start = self.text().line_to_byte_idx(row, LineType::LF);
        if let Some(r) = self.rows.iter().find(|r| r.row == row) {
            return start + r.display.to_source(r.line.closest_index_for_x(x));
        }
        let desired = (f32::from(x) / (self.options.font_size * 0.6)).round() as usize;
        start
            + self
                .text()
                .line(row, LineType::LF)
                .chars()
                .take_while(|c| *c != '\n' && *c != '\r')
                .take(desired)
                .map(char::len_utf8)
                .sum::<usize>()
    }
    /// Move every caret `lines` up (negative) or down, keeping its column.
    /// Past the first or last line, a caret goes to the document's end.
    fn move_vertical(
        &mut self,
        lines: isize,
        extend: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if !extend
            && lines.abs() == 1
            && self.completions.is_empty()
            && self.step_location(lines > 0, cx)
        {
            return;
        }
        if !extend && !self.completions.is_empty() && lines.abs() == 1 {
            self.completion_index = if lines > 0 {
                (self.completion_index + 1).min(self.completions.len() - 1)
            } else {
                self.completion_index.saturating_sub(1)
            };
            cx.notify();
            return;
        }
        self.buffer.commit_composition();
        self.marked = None;
        let last = self.text().len_lines(LineType::LF) - 1;
        let primary = self.buffer.primary();
        // Only the primary caret remembers its column across short lines.
        let primary_x = self
            .preferred_x
            .unwrap_or_else(|| self.caret_x(primary.head));
        let selections = self
            .buffer
            .selections()
            .iter()
            .map(|&s| {
                let x = if s == primary {
                    primary_x
                } else {
                    self.caret_x(s.head)
                };
                let row = self.text().byte_to_line_idx(s.head, LineType::LF);
                let target = row as isize + lines;
                let head = if let Some(head) = self.wrapped_vertical(s.head, x, lines) {
                    head
                } else if target < 0 {
                    0
                } else if target as usize > last {
                    self.text().len()
                } else {
                    self.byte_at_x(target as usize, x)
                };
                Selection {
                    anchor: if extend { s.anchor } else { head },
                    head,
                }
            })
            .collect();
        let _ = self.buffer.set_selections(selections);
        self.preferred_x = Some(primary_x);
        self.reveal = true;
        self.notify_selection(window, cx);
    }
    /// Up or down by wrapped rows, while both rows are on screen.
    fn wrapped_vertical(&self, head: usize, x: Pixels, lines: isize) -> Option<usize> {
        self.wrap.as_ref()?;
        let height = self.options.line_height;
        let row = self.text().byte_to_line_idx(head, LineType::LF);
        let layout = self.rows.iter().find(|r| r.row == row)?;
        let at = layout.position(layout.display.to_display(head - layout.start), height);
        let y = layout.origin.y + at.y + px((lines as f32 + 0.5) * height);
        let target = self
            .rows
            .iter()
            .find(|r| y >= r.origin.y && y < r.origin.y + px(r.rows() as f32 * height))?;
        let local = point(x, y - target.origin.y);
        Some(target.start + target.display.to_source(target.index_at(local, height)))
    }
    /// Rows a page moves: the rows on screen, less one for context.
    fn page(&self) -> isize {
        let rows = self
            .bounds
            .map_or(20., |b| f32::from(b.size.height) / self.options.line_height);
        (rows as isize - 1).max(1)
    }
    pub(crate) fn left(&mut self, _: &Left, w: &mut Window, cx: &mut Context<Self>) {
        self.move_horizontal(false, false, w, cx);
    }
    pub(crate) fn right(&mut self, _: &Right, w: &mut Window, cx: &mut Context<Self>) {
        self.move_horizontal(true, false, w, cx);
    }
    pub(crate) fn select_left(&mut self, _: &SelectLeft, w: &mut Window, cx: &mut Context<Self>) {
        self.move_horizontal(false, true, w, cx);
    }
    pub(crate) fn select_right(&mut self, _: &SelectRight, w: &mut Window, cx: &mut Context<Self>) {
        self.move_horizontal(true, true, w, cx);
    }
    pub(crate) fn up(&mut self, _: &Up, w: &mut Window, cx: &mut Context<Self>) {
        self.move_vertical(-1, false, w, cx);
    }
    pub(crate) fn down(&mut self, _: &Down, w: &mut Window, cx: &mut Context<Self>) {
        self.move_vertical(1, false, w, cx);
    }
    pub(crate) fn select_up(&mut self, _: &SelectUp, w: &mut Window, cx: &mut Context<Self>) {
        self.move_vertical(-1, true, w, cx);
    }
    pub(crate) fn select_down(&mut self, _: &SelectDown, w: &mut Window, cx: &mut Context<Self>) {
        self.move_vertical(1, true, w, cx);
    }
    pub(crate) fn page_up(&mut self, _: &PageUp, w: &mut Window, cx: &mut Context<Self>) {
        self.move_vertical(-self.page(), false, w, cx);
    }
    pub(crate) fn page_down(&mut self, _: &PageDown, w: &mut Window, cx: &mut Context<Self>) {
        self.move_vertical(self.page(), false, w, cx);
    }
    pub(crate) fn select_page_up(
        &mut self,
        _: &SelectPageUp,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_vertical(-self.page(), true, w, cx);
    }
    pub(crate) fn select_page_down(
        &mut self,
        _: &SelectPageDown,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_vertical(self.page(), true, w, cx);
    }
    pub(crate) fn word_left(&mut self, _: &WordLeft, w: &mut Window, cx: &mut Context<Self>) {
        self.move_each(false, w, cx, |this, s| {
            motion::word_left(this.text(), s.head)
        });
    }
    pub(crate) fn word_right(&mut self, _: &WordRight, w: &mut Window, cx: &mut Context<Self>) {
        self.move_each(false, w, cx, |this, s| {
            motion::word_right(this.text(), s.head)
        });
    }
    pub(crate) fn select_word_left(
        &mut self,
        _: &SelectWordLeft,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_each(true, w, cx, |this, s| {
            motion::word_left(this.text(), s.head)
        });
    }
    pub(crate) fn select_word_right(
        &mut self,
        _: &SelectWordRight,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_each(true, w, cx, |this, s| {
            motion::word_right(this.text(), s.head)
        });
    }
    pub(crate) fn select_home(&mut self, _: &SelectHome, w: &mut Window, cx: &mut Context<Self>) {
        self.move_each(true, w, cx, |this, s| {
            motion::smart_home(this.text(), s.head)
        });
    }
    pub(crate) fn select_end(&mut self, _: &SelectEnd, w: &mut Window, cx: &mut Context<Self>) {
        self.move_each(true, w, cx, |this, s| motion::line_end(this.text(), s.head));
    }
    pub(crate) fn document_start(
        &mut self,
        _: &DocumentStart,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let _ = self.set_selections(vec![Selection::caret(0)], w, cx);
    }
    pub(crate) fn document_end(&mut self, _: &DocumentEnd, w: &mut Window, cx: &mut Context<Self>) {
        let _ = self.set_selections(vec![Selection::caret(self.text().len())], w, cx);
    }
    pub(crate) fn select_document_start(
        &mut self,
        _: &SelectDocumentStart,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let anchor = self.buffer.primary().anchor;
        let _ = self.set_selections(vec![Selection { anchor, head: 0 }], w, cx);
    }
    pub(crate) fn select_document_end(
        &mut self,
        _: &SelectDocumentEnd,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let anchor = self.buffer.primary().anchor;
        let head = self.text().len();
        let _ = self.set_selections(vec![Selection { anchor, head }], w, cx);
    }
    pub(crate) fn delete_word_left(
        &mut self,
        _: &DeleteWordLeft,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.delete_to(w, cx, |this, head| {
            motion::word_left(this.text(), head)..head
        });
    }
    pub(crate) fn delete_word_right(
        &mut self,
        _: &DeleteWordRight,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.delete_to(w, cx, |this, head| {
            head..motion::word_right(this.text(), head)
        });
    }
    pub(crate) fn select_all(&mut self, _: &SelectAll, w: &mut Window, cx: &mut Context<Self>) {
        let _ = self.set_selections(
            vec![Selection {
                anchor: 0,
                head: self.text().len(),
            }],
            w,
            cx,
        );
    }
    /// Smart Home: to the line's first non-blank, then to its start.
    pub(crate) fn home(&mut self, _: &Home, w: &mut Window, cx: &mut Context<Self>) {
        self.move_each(false, w, cx, |this, s| {
            motion::smart_home(this.text(), s.head)
        });
    }
    pub(crate) fn end(&mut self, _: &End, w: &mut Window, cx: &mut Context<Self>) {
        self.move_each(false, w, cx, |this, s| {
            motion::line_end(this.text(), s.head)
        });
    }
    fn delete_direction(&mut self, forward: bool, w: &mut Window, cx: &mut Context<Self>) {
        self.delete_to(w, cx, move |this, head| {
            if forward {
                head..this.buffer.next_grapheme(head)
            } else {
                // Between an empty pair, both halves go.
                pairs::backspace(this.text(), head)
                    .unwrap_or_else(|| this.buffer.previous_grapheme(head)..head)
            }
        });
    }
    /// Delete each selection, or for a bare caret the range `around` gives.
    fn delete_to(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
        around: impl Fn(&Self, usize) -> Range<usize>,
    ) {
        if self.options.read_only {
            return;
        }
        let edits = self
            .selections()
            .iter()
            .map(|&s| {
                let range = if s.range().is_empty() {
                    around(self, s.head)
                } else {
                    s.range()
                };
                (range, String::new())
            })
            .collect();
        if let Ok(change) = self.buffer.apply(edits) {
            self.changed(change, w, cx);
        }
    }
    pub(crate) fn backspace(&mut self, _: &Backspace, w: &mut Window, cx: &mut Context<Self>) {
        self.delete_direction(false, w, cx);
    }
    pub(crate) fn delete(&mut self, _: &Delete, w: &mut Window, cx: &mut Context<Self>) {
        self.delete_direction(true, w, cx);
    }
    pub(crate) fn enter(&mut self, _: &Enter, w: &mut Window, cx: &mut Context<Self>) {
        if self.completions.is_empty() && self.open_location(None, cx) {
            return;
        }
        if !self.completions.is_empty() {
            self.accept_completion(w, cx);
            return;
        }
        if self.options.read_only {
            return;
        }
        let edits = self
            .selections()
            .iter()
            .map(|s| {
                let row = self.text().byte_to_line_idx(s.range().start, LineType::LF);
                let start = self.text().line_to_byte_idx(row, LineType::LF);
                let prefix = self.text().slice(start..s.range().start);
                let indent = prefix
                    .chars()
                    .take_while(|c| *c == ' ' || *c == '\t')
                    .take(256)
                    .collect::<String>();
                let mut tail = prefix.len().saturating_sub(1024);
                while !prefix.is_char_boundary(tail) {
                    tail += 1;
                }
                let suffix = prefix.slice(tail..).to_string();
                let last = suffix.chars().rev().take(256).find(|c| !c.is_whitespace());
                let extra = if last.is_some_and(|c| "{[(".contains(c)) {
                    self.indent_unit()
                } else {
                    String::new()
                };
                let open = format!("\n{indent}{extra}");
                // Between a pair the closer goes on a line of its own.
                let close = if s.range().is_empty() && pairs::between_brackets(self.text(), s.head)
                {
                    format!("\n{indent}")
                } else {
                    String::new()
                };
                (s.range(), open, close)
            })
            .collect::<Vec<_>>();
        self.apply_with_carets(edits, w, cx);
    }
    /// Apply `(range, before caret, after caret)` edits, one per selection,
    /// and put each caret between its two parts.
    fn apply_with_carets(
        &mut self,
        mut edits: Vec<(Range<usize>, String, String)>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        edits.sort_by_key(|(range, _, _)| range.start);
        let mut shift = 0isize;
        let carets: Vec<_> = edits
            .iter()
            .map(|(range, before, after)| {
                let caret = (range.start as isize + shift) as usize + before.len();
                shift += (before.len() + after.len()) as isize - range.len() as isize;
                Selection::caret(caret)
            })
            .collect();
        let edits = edits
            .into_iter()
            .map(|(range, before, after)| (range, before + &after))
            .collect();
        if let Ok(change) = self.buffer.apply_selecting(edits, carets) {
            self.changed(change, w, cx);
        }
    }
    /// One level of indent: a tab, or `tab_size` spaces.
    pub(crate) fn indent_unit(&self) -> String {
        if self.options.hard_tabs {
            "\t".into()
        } else {
            " ".repeat(self.options.tab_size)
        }
    }
    pub(crate) fn tab(&mut self, _: &Tab, w: &mut Window, cx: &mut Context<Self>) {
        if !self.completions.is_empty() {
            self.accept_completion(w, cx);
            return;
        }
        if self.selections().iter().any(|s| !s.range().is_empty()) {
            self.indent_lines(false, w, cx);
        } else {
            let _ = self.insert(&self.indent_unit(), w, cx);
        }
    }
    pub(crate) fn outdent(&mut self, _: &Outdent, w: &mut Window, cx: &mut Context<Self>) {
        self.indent_lines(true, w, cx);
    }
    fn indent_lines(&mut self, outdent: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.options.read_only {
            return;
        }
        let mut rows = std::collections::BTreeSet::new();
        for s in self.selections() {
            let r = s.range();
            let first = self.text().byte_to_line_idx(r.start, LineType::LF);
            let last = self.text().byte_to_line_idx(
                if r.is_empty() {
                    r.end
                } else {
                    r.end.saturating_sub(1)
                },
                LineType::LF,
            );
            rows.extend(first..=last);
        }
        let edits = rows
            .into_iter()
            .filter_map(|row| {
                let start = self.text().line_to_byte_idx(row, LineType::LF);
                if !outdent {
                    return Some((start..start, self.indent_unit()));
                }
                let line = self.text().line(row, LineType::LF);
                let count = if line.get_byte(0) == Some(b'\t') {
                    1
                } else {
                    line.bytes()
                        .take(self.options.tab_size)
                        .take_while(|b| *b == b' ')
                        .count()
                };
                (count > 0).then_some((start..start + count, String::new()))
            })
            .collect();
        if let Ok(change) = self.buffer.apply(edits) {
            self.changed(change, w, cx);
        }
    }
    pub(crate) fn undo(&mut self, _: &Undo, w: &mut Window, cx: &mut Context<Self>) {
        if !self.options.read_only
            && let Some(change) = self.buffer.undo()
        {
            self.marked = None;
            self.changed(change, w, cx);
        }
    }
    pub(crate) fn redo(&mut self, _: &Redo, w: &mut Window, cx: &mut Context<Self>) {
        if !self.options.read_only
            && let Some(change) = self.buffer.redo()
        {
            self.marked = None;
            self.changed(change, w, cx);
        }
    }
    /// What Copy and Cut take: the selections, or with none, the caret lines.
    fn copied(&self) -> Vec<Range<usize>> {
        let selected: Vec<Range<usize>> = self
            .selections()
            .iter()
            .map(|s| s.range())
            .filter(|r| !r.is_empty())
            .collect();
        if !selected.is_empty() {
            return selected;
        }
        let mut lines: Vec<Range<usize>> = self
            .selections()
            .iter()
            .map(|s| motion::line_at(self.text(), s.head))
            .collect();
        lines.dedup();
        lines
    }
    pub(crate) fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        let ranges = self.copied();
        let whole_lines = self.selections().iter().all(|s| s.range().is_empty());
        let separator = if whole_lines { "" } else { "\n" };
        let text = ranges
            .into_iter()
            .map(|r| self.text().slice(r).to_string())
            .collect::<Vec<_>>()
            .join(separator);
        if !text.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }
    pub(crate) fn cut(&mut self, _: &Cut, w: &mut Window, cx: &mut Context<Self>) {
        self.copy(&Copy, w, cx);
        if self.options.read_only {
            return;
        }
        let edits = self
            .copied()
            .into_iter()
            .filter(|r| !r.is_empty())
            .map(|r| (r, String::new()))
            .collect::<Vec<_>>();
        if !edits.is_empty()
            && let Ok(change) = self.buffer.apply(edits)
        {
            self.changed(change, w, cx);
        }
    }
    pub(crate) fn paste(&mut self, _: &Paste, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|i| i.text()) {
            let _ = self.insert(&text, w, cx);
        }
    }
    pub(crate) fn escape(&mut self, _: &Escape, w: &mut Window, cx: &mut Context<Self>) {
        self.completions.clear();
        self.hover.hide();
        self.locations = None;
        self.context_menu = None;
        self.completion_task = None;
        self.buffer.commit_composition();
        self.marked = None;
        let head = self.buffer.primary().head;
        let _ = self.buffer.set_selections(vec![Selection::caret(head)]);
        self.notify_selection(w, cx);
    }
    pub(crate) fn complete(&mut self, _: &Complete, _: &mut Window, cx: &mut Context<Self>) {
        self.request_completion(cx);
    }
    pub(crate) fn definition(&mut self, _: &Definition, _: &mut Window, cx: &mut Context<Self>) {
        self.request_definition(cx);
    }
    pub(crate) fn references(&mut self, _: &References, _: &mut Window, cx: &mut Context<Self>) {
        self.request_references(cx);
    }
    pub(crate) fn format_action(&mut self, _: &Format, w: &mut Window, cx: &mut Context<Self>) {
        if !self.options.read_only {
            self.format(w, cx).detach();
        }
    }
    pub(crate) fn mouse_down(
        &mut self,
        e: &MouseDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus(w, cx);
        self.context_menu = None;
        self.locations = None;
        if let Some(drag) = self.overview_press(e.position) {
            self.scroll_drag = Some(drag);
            self.reveal = false;
            self.hover.hide();
            cx.notify();
            return;
        }
        w.request_virtual_keyboard();
        self.dragging = true;
        self.buffer.commit_composition();
        self.marked = None;
        let byte = self.point_to_byte(e.position);
        // A double click takes the word, a triple click the line.
        let unit = match e.click_count {
            2 => Some(motion::word_at(self.text(), byte)),
            3.. => Some(motion::line_at(self.text(), byte)),
            _ => None,
        };
        let selected = match unit {
            Some(range) => Selection {
                anchor: range.start,
                head: range.end,
            },
            None if e.modifiers.shift => Selection {
                anchor: self.buffer.primary().anchor,
                head: byte,
            },
            None => Selection::caret(byte),
        };
        let mut selections = if e.modifiers.alt {
            self.selections().to_vec()
        } else {
            vec![]
        };
        selections.insert(0, selected);
        let _ = self.buffer.set_selections(selections);
        self.preferred_x = None;
        self.notify_selection(w, cx);
        let plain_ctrl = held(e.modifiers) && !e.modifiers.shift && !e.modifiers.alt;
        if plain_ctrl && e.click_count == 1 && self.link.is_some() {
            self.dragging = false;
            cx.emit(EditorEvent::Follow { byte });
        }
    }
    pub(crate) fn mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.dragging = false;
        if self.scroll_drag.take().is_some() {
            cx.notify();
        }
    }
    /// A press on the scrollbar or minimap: jump there unless it is on the
    /// thumb or slider, then drag from it.
    fn overview_press(&mut self, at: Point<Pixels>) -> Option<ScrollDrag> {
        let layout = self.overview?;
        let extent = layout.extent;
        let pointer = f32::from(at.y);
        if layout.scrollbar.contains(&at) {
            let y = pointer - f32::from(layout.scrollbar.top());
            // No thumb when the file fits: the strip still takes the press.
            if let Some((top, length)) = extent.thumb()
                && !(top..top + length).contains(&y)
            {
                self.scroll_y = extent.thumb_jump(y);
            }
            return Some(ScrollDrag::Thumb {
                y: pointer,
                from: self.scroll_y,
            });
        }
        let minimap = layout.minimap.filter(|m| m.contains(&at))?;
        let y = pointer - f32::from(minimap.top());
        let (top, length) = extent.slider();
        if !(top..top + length).contains(&y) {
            self.scroll_y = extent.minimap_jump(y);
        }
        Some(ScrollDrag::Slider {
            y: pointer,
            from: self.scroll_y,
        })
    }
    pub(crate) fn mouse_move(
        &mut self,
        e: &MouseMoveEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(drag) = self.scroll_drag {
            if let Some(layout) = self.overview {
                let y = f32::from(e.position.y);
                self.scroll_y = match drag {
                    ScrollDrag::Thumb { y: down, from } => layout.extent.thumb_drag(from, y - down),
                    ScrollDrag::Slider { y: down, from } => {
                        layout.extent.slider_drag(from, y - down)
                    }
                };
                cx.notify();
            }
            return;
        }
        let over = self.overview.is_some_and(|o| o.contains(e.position));
        let linking = held(e.modifiers) && !self.dragging && !over;
        self.point_link(linking.then_some(e.position), cx);
        if over != self.overview_hover {
            self.overview_hover = over;
            cx.notify();
        }
        if over && !self.dragging {
            self.hover.hide();
            return;
        }
        if !self.dragging {
            let target = self.hover_target(e.position);
            self.hover_at(target, cx);
            return;
        }
        let byte = self.point_to_byte(e.position);
        let anchor = self.buffer.primary().anchor;
        let _ = self
            .buffer
            .set_selections(vec![Selection { anchor, head: byte }]);
        // Dragging past an edge scrolls the text along.
        self.reveal = true;
        self.notify_selection(w, cx);
    }
    pub(crate) fn scroll(&mut self, e: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let delta = e.delta.pixel_delta(px(self.options.line_height));
        self.scroll_x = (self.scroll_x - f32::from(delta.x)).max(0.);
        self.scroll_y = (self.scroll_y - f32::from(delta.y)).max(0.);
        self.reveal = false;
        self.hover.hide();
        cx.stop_propagation();
        cx.notify();
    }
    fn utf16_range(&self, range: Range<usize>) -> Range<usize> {
        self.text().byte_to_utf16_idx(range.start)..self.text().byte_to_utf16_idx(range.end)
    }
    fn byte_range(&self, range: Range<usize>) -> Range<usize> {
        let a = self
            .text()
            .utf16_to_byte_idx(range.start.min(self.text().len_utf16()));
        let b = self
            .text()
            .utf16_to_byte_idx(range.end.min(self.text().len_utf16()));
        a.min(b)..a.max(b)
    }
}
impl EntityInputHandler for CodeEditor {
    fn text_for_range(
        &mut self,
        r: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let bytes = self.byte_range(r);
        *actual = Some(self.utf16_range(bytes.clone()));
        Some(self.text().slice(bytes).to_string())
    }
    fn selected_text_range(
        &mut self,
        ignore: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        if self.options.read_only && !ignore {
            return None;
        }
        let s = self.buffer.primary();
        Some(UTF16Selection {
            range: self.utf16_range(s.range()),
            reversed: s.head < s.anchor,
        })
    }
    fn set_selected_text_range(&mut self, r: Range<usize>, w: &mut Window, cx: &mut Context<Self>) {
        let r = self.byte_range(r);
        let _ = self.set_selections(
            vec![Selection {
                anchor: r.start,
                head: r.end,
            }],
            w,
            cx,
        );
    }
    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.text().len_utf16())
    }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.clone().map(|r| self.utf16_range(r))
    }
    fn unmark_text(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        self.buffer.commit_composition();
        self.clear_cache();
        w.notify_text_input_changed(&self.focus);
        cx.notify();
    }
    fn replace_text_in_range(
        &mut self,
        r: Option<Range<usize>>,
        text: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.options.read_only {
            return;
        }
        let bytes = r.map(|r| self.byte_range(r)).or(self.marked.clone());
        // Only plain typing pairs brackets; IME commits and replacements do not.
        let plain = bytes.is_none();
        if let Some(r) = bytes {
            let _ = self.buffer.set_selections(vec![Selection {
                anchor: r.start,
                head: r.end,
            }]);
        }
        let mut chars = text.chars();
        let paired = match (chars.next(), chars.next()) {
            (Some(ch), None) if plain => pairs::typed(self.text(), self.selections(), ch),
            _ => None,
        };
        match paired {
            // Only stepping over closers: a caret move, not an edit.
            Some((edits, carets)) if edits.is_empty() => {
                let _ = self.set_selections(carets, w, cx);
            }
            Some((edits, carets)) => {
                if let Ok(change) = self.buffer.apply_selecting(edits, carets) {
                    self.changed(change, w, cx);
                }
            }
            None => {
                let _ = self.insert(text, w, cx);
            }
        }
        self.marked = None;
        self.buffer.commit_composition();
        if text
            .chars()
            .last()
            .is_some_and(|c| c.is_alphanumeric() || "._:".contains(c))
        {
            self.request_completion(cx);
        }
    }
    fn replace_and_mark_text_in_range(
        &mut self,
        r: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.options.read_only {
            return;
        }
        self.buffer.begin_composition();
        let r = r
            .map(|r| self.byte_range(r))
            .or(self.marked.clone())
            .unwrap_or(self.buffer.primary().range());
        let start = r.start;
        let _ = self.buffer.set_selections(vec![Selection {
            anchor: r.start,
            head: r.end,
        }]);
        let _ = self.insert(text, w, cx);
        self.marked = (!text.is_empty()).then_some(start..start + text.len());
        if let Some(selected) = selected {
            let base = self.text().byte_to_utf16_idx(start);
            let max = text.encode_utf16().count();
            let r = self.byte_range(base + selected.start.min(max)..base + selected.end.min(max));
            let _ = self.buffer.set_selections(vec![Selection {
                anchor: r.start,
                head: r.end,
            }]);
        }
        w.notify_text_selection_changed(&self.focus);
        cx.notify();
    }
    fn bounds_for_range(
        &mut self,
        r: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let r = self.byte_range(r);
        let row = self.rows.iter().find(|row| row.holds(r.start))?;
        let shown = row.display_range(&r);
        let span = *row
            .spans(shown.start, shown.end, false, self.options.line_height)
            .first()?;
        Some(Bounds::new(row.origin + span.origin, span.size))
    }
    fn selection_bounds_for_range(
        &mut self,
        r: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Vec<Bounds<Pixels>> {
        let range = self.byte_range(r);
        let height = self.options.line_height;
        self.rows
            .iter()
            .filter(|row| range.end >= row.start && range.start <= row.start + row.source_len)
            .flat_map(|row| {
                let shown = row.display_range(&range);
                row.spans(shown.start, shown.end, false, height)
                    .into_iter()
                    .map(|span| Bounds::new(row.origin + span.origin, span.size))
            })
            .collect()
    }
    fn character_index_for_point(
        &mut self,
        p: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        Some(self.text().byte_to_utf16_idx(self.point_to_byte(p)))
    }
}
