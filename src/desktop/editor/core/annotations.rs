//! Immutable centered interval index. Build once per publication, query only visible rows.
use super::{Rope, positions::utf16_range_to_bytes};
use std::ops::Range;
#[derive(Clone, Debug)]
pub struct Diagnostic {
    pub bytes: Range<usize>,
    pub message: String,
    pub severity: lsp_types::DiagnosticSeverity,
}
struct Node {
    center: usize,
    by_start: Vec<usize>,
    by_end: Vec<usize>,
    left: Option<Box<Node>>,
    right: Option<Box<Node>>,
}
#[derive(Default)]
pub struct Diagnostics {
    entries: Vec<Diagnostic>,
    root: Option<Box<Node>>,
}
impl Diagnostics {
    pub fn new(text: &Rope, items: Vec<lsp_types::Diagnostic>) -> Self {
        let entries = items
            .into_iter()
            .take(4096)
            .map(|d| {
                let mut bytes = utf16_range_to_bytes(text, d.range);
                if bytes.is_empty() {
                    bytes.end += if bytes.end < text.len() {
                        text.slice(bytes.end..)
                            .chars()
                            .next()
                            .map_or(1, char::len_utf8)
                    } else {
                        1
                    };
                }
                Diagnostic {
                    bytes,
                    message: d.message,
                    severity: d
                        .severity
                        .unwrap_or(lsp_types::DiagnosticSeverity::INFORMATION),
                }
            })
            .collect::<Vec<_>>();
        let root = Node::build((0..entries.len()).collect(), &entries);
        Self { entries, root }
    }
    pub fn len(&self) -> usize {
        self.entries.len()
    }
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
    pub fn query(&self, range: Range<usize>) -> Vec<&Diagnostic> {
        let mut out = vec![];
        if let Some(node) = &self.root {
            node.query(&range, &self.entries, &mut out);
        }
        out
    }
}
impl Node {
    fn build(mut ids: Vec<usize>, entries: &[Diagnostic]) -> Option<Box<Self>> {
        if ids.is_empty() {
            return None;
        }
        ids.sort_by_key(|&i| entries[i].bytes.start);
        let center = entries[ids[ids.len() / 2]].bytes.start;
        let mut left = vec![];
        let mut right = vec![];
        let mut overlap = vec![];
        for i in ids {
            let r = &entries[i].bytes;
            if r.end < center {
                left.push(i);
            } else if r.start > center {
                right.push(i);
            } else {
                overlap.push(i);
            }
        }
        let mut by_start = overlap.clone();
        by_start.sort_by_key(|&i| entries[i].bytes.start);
        let mut by_end = overlap;
        by_end.sort_by_key(|&i| std::cmp::Reverse(entries[i].bytes.end));
        Some(Box::new(Self {
            center,
            by_start,
            by_end,
            left: Self::build(left, entries),
            right: Self::build(right, entries),
        }))
    }
    fn query<'a>(
        &self,
        r: &Range<usize>,
        entries: &'a [Diagnostic],
        out: &mut Vec<&'a Diagnostic>,
    ) {
        if r.end <= self.center {
            for &i in &self.by_start {
                let d = &entries[i];
                if d.bytes.start >= r.end {
                    break;
                }
                if d.bytes.end > r.start {
                    out.push(d);
                }
            }
            if let Some(left) = &self.left {
                left.query(r, entries, out);
            }
        } else if r.start > self.center {
            for &i in &self.by_end {
                let d = &entries[i];
                if d.bytes.end <= r.start {
                    break;
                }
                if d.bytes.start < r.end {
                    out.push(d);
                }
            }
            if let Some(right) = &self.right {
                right.query(r, entries, out);
            }
        } else {
            for &i in &self.by_start {
                let d = &entries[i];
                if d.bytes.start < r.end && d.bytes.end > r.start {
                    out.push(d);
                }
            }
            if let Some(left) = &self.left {
                left.query(r, entries, out);
            }
            if let Some(right) = &self.right {
                right.query(r, entries, out);
            }
        }
    }
}
