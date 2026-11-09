//! Bounded edit journal. Retains immutable rope snapshots, never copies whole documents on input.
use super::{Rope, positions::byte_to_utf16, rope_identity};
use lsp_types::TextDocumentContentChangeEvent;
use std::collections::VecDeque;
#[derive(Clone)]
pub struct ByteEdit {
    pub start: usize,
    pub old_end: usize,
    pub new_end: usize,
    pub after: Rope,
}
#[derive(Clone)]
struct Batch {
    before: Rope,
    edits: Vec<ByteEdit>,
    inserted: usize,
}
#[derive(Clone)]
pub struct Journal {
    batches: VecDeque<Batch>,
    inserted: usize,
    max_inserted: usize,
    max_batches: usize,
}
impl Default for Journal {
    fn default() -> Self {
        Self {
            batches: VecDeque::new(),
            inserted: 0,
            max_inserted: 1024 * 1024,
            max_batches: 64,
        }
    }
}
impl Journal {
    /// Must be in application order; each `after` is the text immediately after its edit.
    pub fn record(&mut self, before: Rope, edits: Vec<ByteEdit>) {
        let inserted = edits
            .iter()
            .map(|e| e.new_end.saturating_sub(e.start))
            .sum::<usize>();
        if inserted > self.max_inserted || edits.len() > 1024 {
            self.batches.clear();
            self.inserted = 0;
            return;
        }
        self.inserted += inserted;
        self.batches.push_back(Batch {
            before,
            edits,
            inserted,
        });
        while self.batches.len() > self.max_batches || self.inserted > self.max_inserted {
            if let Some(batch) = self.batches.pop_front() {
                self.inserted -= batch.inserted;
            }
        }
    }
    /// Return an exact incremental chain, or one full replacement after journal overflow/gaps.
    /// Serialization is the caller's background responsibility.
    pub fn changes(&self, before: &Rope, after: &Rope) -> Vec<TextDocumentContentChangeEvent> {
        if rope_identity(before, after) {
            return vec![];
        }
        let mut current = before.clone();
        let mut out = vec![];
        let mut found = false;
        for batch in &self.batches {
            if !found {
                if !rope_identity(&batch.before, &current) {
                    continue;
                }
                found = true;
            }
            if !rope_identity(&batch.before, &current) {
                break;
            }
            for edit in &batch.edits {
                if edit.start > edit.old_end
                    || edit.old_end > current.len()
                    || edit.start > edit.new_end
                    || edit.new_end > edit.after.len()
                    || !current.is_char_boundary(edit.start)
                    || !current.is_char_boundary(edit.old_end)
                    || !edit.after.is_char_boundary(edit.start)
                    || !edit.after.is_char_boundary(edit.new_end)
                {
                    return full(after);
                }
                out.push(TextDocumentContentChangeEvent {
                    range: Some(lsp_types::Range::new(
                        byte_to_utf16(&current, edit.start),
                        byte_to_utf16(&current, edit.old_end),
                    )),
                    range_length: None,
                    text: edit.after.slice(edit.start..edit.new_end).to_string(),
                });
                current = edit.after.clone();
            }
            if rope_identity(&current, after) {
                return out;
            }
        }
        full(after)
    }
    pub fn discard_through(&mut self, text: &Rope) {
        if let Some(index) = self.batches.iter().position(|b| {
            b.edits
                .last()
                .is_some_and(|e| rope_identity(&e.after, text))
        }) {
            for _ in 0..=index {
                if let Some(batch) = self.batches.pop_front() {
                    self.inserted -= batch.inserted;
                }
            }
        }
    }
}
fn full(text: &Rope) -> Vec<TextDocumentContentChangeEvent> {
    vec![TextDocumentContentChangeEvent {
        range: None,
        range_length: None,
        text: text.to_string(),
    }]
}
