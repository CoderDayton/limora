//! Transactional UTF-8 rope buffer. Edits, undo and selections are independent of GPUI.
use super::{LineType, Rope, document::ByteEdit};
use anyhow::{Result, bail};
use std::{collections::VecDeque, ops::Range};
use unicode_segmentation::{GraphemeCursor, GraphemeIncomplete};
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Selection {
    pub anchor: usize,
    pub head: usize,
}
impl Selection {
    pub fn caret(byte: usize) -> Self {
        Self {
            anchor: byte,
            head: byte,
        }
    }
    pub fn range(self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }
}
#[derive(Clone)]
struct Snapshot {
    text: Rope,
    selections: Vec<Selection>,
}
#[derive(Clone)]
struct History {
    before: Snapshot,
    after: Snapshot,
    cost: usize,
}
/// Defaults are conservative: retained edit bytes, not total process/Rope RSS.
#[derive(Clone, Copy, Debug)]
pub struct HistoryLimits {
    pub transactions: usize,
    pub edited_bytes: usize,
}
impl Default for HistoryLimits {
    fn default() -> Self {
        Self {
            transactions: 512,
            edited_bytes: 8 * 1024 * 1024,
        }
    }
}
pub struct Change {
    pub before: Rope,
    pub edits: Vec<ByteEdit>,
    pub first_row: usize,
    pub revision: u64,
}
pub struct Buffer {
    text: Rope,
    selections: Vec<Selection>,
    revision: u64,
    undo: VecDeque<History>,
    redo: VecDeque<History>,
    history_bytes: usize,
    limits: HistoryLimits,
    composition: Option<Snapshot>,
    composition_cost: usize,
    /// Off while an outside edit is applied, so undo never takes it back.
    recording: bool,
}
/// The same outside change, as one edit to a past text: `Some(None)` when it
/// needs none, `None` when that text cannot take it.
pub type Rebase<'a> = dyn Fn(&str) -> Option<Option<(Range<usize>, String)>> + 'a;
/// Past texts read while rebasing history onto one outside change, at most;
/// older history is dropped beyond it.
const REBASE_BYTES: usize = 64 * 1024 * 1024;
impl Buffer {
    pub fn new(text: impl AsRef<str>) -> Self {
        Self {
            text: Rope::from(text.as_ref()),
            selections: vec![Selection::caret(0)],
            revision: 1,
            undo: VecDeque::new(),
            redo: VecDeque::new(),
            history_bytes: 0,
            limits: Default::default(),
            composition: None,
            composition_cost: 0,
            recording: true,
        }
    }
    pub fn text(&self) -> &Rope {
        &self.text
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn selections(&self) -> &[Selection] {
        &self.selections
    }
    pub fn primary(&self) -> Selection {
        self.selections[0]
    }
    pub fn history_limits(&mut self, limits: HistoryLimits) {
        self.limits = limits;
        self.trim_history();
    }
    fn snapshot(&self) -> Snapshot {
        Snapshot {
            text: self.text.clone(),
            selections: self.selections.clone(),
        }
    }
    pub fn set_selections(&mut self, mut selections: Vec<Selection>) -> Result<()> {
        if selections.is_empty() {
            bail!("at least one selection is required");
        }
        for s in &selections {
            if s.head > self.text.len()
                || s.anchor > self.text.len()
                || !self.text.is_char_boundary(s.head)
                || !self.text.is_char_boundary(s.anchor)
            {
                bail!("selection splits UTF-8 or exceeds the buffer");
            }
        }
        // Normalize overlaps while preserving the first selection as primary.
        let primary = selections[0].head;
        selections.sort_by_key(|s| s.range().start);
        let mut merged: Vec<Selection> = vec![];
        for s in selections {
            if let Some(last) = merged.last_mut()
                && s.range().start <= last.range().end
            {
                let r =
                    last.range().start.min(s.range().start)..last.range().end.max(s.range().end);
                *last = Selection {
                    anchor: r.start,
                    head: r.end,
                };
                continue;
            }
            merged.push(s);
        }
        if let Some(index) = merged
            .iter()
            .position(|s| s.range().contains(&primary) || s.head == primary)
        {
            merged.swap(0, index);
        }
        self.selections = merged;
        Ok(())
    }
    /// Atomic edit transaction. Coordinates all refer to the pre-edit document.
    /// Rejects overlap/invalid UTF-8 before any mutation. Applies descending for stable positions.
    pub fn apply(&mut self, mut edits: Vec<(Range<usize>, String)>) -> Result<Change> {
        edits.retain(|(r, s)| !r.is_empty() || !s.is_empty());
        if edits.is_empty() {
            return Ok(Change {
                before: self.text.clone(),
                edits: vec![],
                first_row: 0,
                revision: self.revision,
            });
        }
        edits.sort_by_key(|e| e.0.start);
        for (i, (range, _)) in edits.iter().enumerate() {
            if range.start > range.end
                || range.end > self.text.len()
                || !self.text.is_char_boundary(range.start)
                || !self.text.is_char_boundary(range.end)
            {
                bail!("invalid edit boundary");
            }
            if i > 0 && (edits[i - 1].0.end > range.start || edits[i - 1].0.start == range.start) {
                bail!("overlapping edit transaction");
            }
        }
        let before = self.snapshot();
        let first = edits
            .first()
            .map_or(0, |e| self.text.byte_to_line_idx(e.0.start, LineType::LF));
        let cost = edits
            .iter()
            .map(|(r, s)| r.len().saturating_add(s.len()))
            .sum();
        // Map every selection once through the transaction using prefix deltas.
        // This avoids quadratic work for thousands of simultaneous carets.
        let mut removed = 0;
        let mut inserted = 0;
        let mut prefixes = vec![];
        for (range, text) in &edits {
            prefixes.push((removed, inserted));
            removed += range.len();
            inserted += text.len();
        }
        for selection in &mut self.selections {
            for byte in [&mut selection.head, &mut selection.anchor] {
                let index = edits.partition_point(|(range, _)| range.start <= *byte);
                if index == 0 {
                    continue;
                }
                let (range, text) = &edits[index - 1];
                let (removed, inserted) = prefixes[index - 1];
                *byte = if *byte <= range.end {
                    range.start - removed + inserted + text.len()
                } else {
                    *byte - removed - range.len() + inserted + text.len()
                };
            }
        }
        let mut applied = vec![];
        for (range, replacement) in edits.into_iter().rev() {
            self.text.remove(range.clone());
            self.text.insert(range.start, &replacement);
            applied.push(ByteEdit {
                start: range.start,
                old_end: range.end,
                new_end: range.start + replacement.len(),
                after: self.text.clone(),
            });
        }
        self.set_selections(self.selections.clone())
            .expect("transformed selections remain valid");
        self.revision += 1;
        let after = self.snapshot();
        if self.composition.is_some() {
            self.composition_cost = self.composition_cost.saturating_add(cost);
        }
        if self.composition.is_none() && self.recording && !applied.is_empty() {
            self.push_history(History {
                before: before.clone(),
                after,
                cost,
            });
        }
        Ok(Change {
            before: before.text,
            edits: applied,
            first_row: first,
            revision: self.revision,
        })
    }
    /// [`Buffer::apply`], then `selections`, which redo also brings back.
    pub fn apply_selecting(
        &mut self,
        edits: Vec<(Range<usize>, String)>,
        selections: Vec<Selection>,
    ) -> Result<Change> {
        let change = self.apply(edits)?;
        self.set_selections(selections)?;
        if let Some(last) = self.undo.back_mut()
            && !change.edits.is_empty()
            && self.composition.is_none()
        {
            last.after.selections = self.selections.clone();
        }
        Ok(change)
    }
    pub fn insert(&mut self, text: &str) -> Result<Change> {
        let edits = self
            .selections
            .iter()
            .map(|s| (s.range(), text.to_owned()))
            .collect();
        let change = self.apply(edits)?;
        // Every selected range collapses after replacement; transforming both endpoints is right-biased.
        for s in &mut self.selections {
            s.anchor = s.head;
        }
        if let Some(last) = self.undo.back_mut()
            && !change.edits.is_empty()
            && self.composition.is_none()
        {
            last.after.selections = self.selections.clone();
        }
        Ok(change)
    }
    /// Apply a change made outside the editor, such as another program
    /// writing the file. It is not an undo step: every undo and redo state
    /// takes it in through `rebase`, and a state that cannot (with all older
    /// than it) is dropped.
    pub fn apply_outside(
        &mut self,
        range: Range<usize>,
        text: String,
        rebase: &Rebase,
    ) -> Result<Change> {
        self.commit_composition();
        self.recording = false;
        let change = self.apply(vec![(range, text)]);
        self.recording = true;
        let change = change?;
        let mut budget = REBASE_BYTES;
        rebase_all(&mut self.undo, rebase, &mut budget);
        rebase_all(&mut self.redo, rebase, &mut budget);
        self.history_bytes = self.undo.iter().map(|entry| entry.cost).sum();
        Ok(change)
    }
    fn push_history(&mut self, history: History) {
        self.history_bytes += history.cost;
        self.redo.clear();
        self.undo.push_back(history);
        self.trim_history();
    }
    fn trim_history(&mut self) {
        while self.undo.len() > self.limits.transactions
            || self.history_bytes > self.limits.edited_bytes
        {
            if let Some(entry) = self.undo.pop_front() {
                self.history_bytes = self.history_bytes.saturating_sub(entry.cost);
            } else {
                break;
            }
        }
    }
    fn restore(&mut self, snapshot: Snapshot) -> Change {
        let before = self.text.clone();
        let old_end = before.len();
        self.text = snapshot.text;
        self.selections = snapshot.selections;
        self.revision += 1;
        Change {
            before,
            edits: vec![ByteEdit {
                start: 0,
                old_end,
                new_end: self.text.len(),
                after: self.text.clone(),
            }],
            first_row: 0,
            revision: self.revision,
        }
    }
    pub fn undo(&mut self) -> Option<Change> {
        self.commit_composition();
        let h = self.undo.pop_back()?;
        self.history_bytes = self.history_bytes.saturating_sub(h.cost);
        let change = self.restore(h.before.clone());
        self.redo.push_back(h);
        Some(change)
    }
    pub fn redo(&mut self) -> Option<Change> {
        let h = self.redo.pop_back()?;
        let change = self.restore(h.after.clone());
        self.history_bytes += h.cost;
        self.undo.push_back(h);
        self.trim_history();
        Some(change)
    }
    pub fn begin_composition(&mut self) {
        if self.composition.is_none() {
            self.composition = Some(self.snapshot());
            self.composition_cost = 0;
        }
    }
    pub fn commit_composition(&mut self) {
        if let Some(before) = self.composition.take()
            && !super::rope_identity(&before.text, &self.text)
        {
            let cost = self.composition_cost;
            self.push_history(History {
                before,
                after: self.snapshot(),
                cost,
            });
        }
    }
    pub fn previous_grapheme(&self, byte: usize) -> usize {
        boundary(&self.text, byte, false)
    }
    pub fn next_grapheme(&self, byte: usize) -> usize {
        boundary(&self.text, byte, true)
    }
}
/// Rebase a list of states, newest (back) first, stopping at the first that
/// cannot take the change or past the byte budget; it and older go.
fn rebase_all(list: &mut VecDeque<History>, rebase: &Rebase, budget: &mut usize) {
    type Edit = Option<(Range<usize>, String)>;
    // Neighbouring states share a text; each text is rebased once.
    let mut last: Option<(Rope, Edit)> = None;
    let mut kept = 0;
    for entry in list.iter_mut().rev() {
        let mut one = |snapshot: &Snapshot| -> Option<Snapshot> {
            let edit = match &last {
                Some((text, edit)) if super::rope_identity(text, &snapshot.text) => edit.clone(),
                _ => {
                    *budget = budget.checked_sub(snapshot.text.len())?;
                    let edit = rebase(&snapshot.text.to_string())?;
                    last = Some((snapshot.text.clone(), edit.clone()));
                    edit
                }
            };
            edit_snapshot(snapshot, edit)
        };
        let (Some(before), Some(after)) = (one(&entry.before), one(&entry.after)) else {
            break;
        };
        entry.before = before;
        entry.after = after;
        kept += 1;
    }
    let dropped = list.len() - kept;
    list.drain(..dropped);
}
/// A past state with one edit made to it, its carets moved along.
fn edit_snapshot(snapshot: &Snapshot, edit: Option<(Range<usize>, String)>) -> Option<Snapshot> {
    let Some((range, with)) = edit else {
        return Some(snapshot.clone());
    };
    if range.start > range.end
        || range.end > snapshot.text.len()
        || !snapshot.text.is_char_boundary(range.start)
        || !snapshot.text.is_char_boundary(range.end)
    {
        return None;
    }
    let mut text = snapshot.text.clone();
    text.remove(range.clone());
    text.insert(range.start, &with);
    let shift = |byte: usize| {
        if byte <= range.start {
            byte
        } else if byte >= range.end {
            byte - range.len() + with.len()
        } else {
            range.start + with.len()
        }
    };
    let selections = snapshot
        .selections
        .iter()
        .map(|selection| Selection {
            anchor: shift(selection.anchor),
            head: shift(selection.head),
        })
        .collect();
    Some(Snapshot { text, selections })
}
fn boundary(text: &Rope, byte: usize, next: bool) -> usize {
    if (!next && byte == 0) || (next && byte >= text.len()) {
        return byte;
    }
    let mut cursor = GraphemeCursor::new(byte, text.len(), true);
    let (mut chunk, mut start) = text.chunk(if next { byte } else { byte - 1 });
    loop {
        let result = if next {
            cursor.next_boundary(chunk, start)
        } else {
            cursor.prev_boundary(chunk, start)
        };
        match result {
            Ok(Some(index)) => return index,
            Ok(None) => return if next { text.len() } else { 0 },
            Err(GraphemeIncomplete::PreContext(end)) => {
                let (context, offset) = text.chunk(end.saturating_sub(1));
                cursor.provide_context(&context[..end - offset], offset);
            }
            Err(GraphemeIncomplete::PrevChunk) => {
                (chunk, start) = text.chunk(start.saturating_sub(1));
            }
            Err(GraphemeIncomplete::NextChunk) => {
                (chunk, start) = text.chunk(start + chunk.len());
            }
            Err(GraphemeIncomplete::InvalidOffset) => {
                unreachable!("valid rope chunk at grapheme cursor")
            }
        }
    }
}
