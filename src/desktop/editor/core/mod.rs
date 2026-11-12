//! UI-independent text buffer, syntax cache and bounded stdio language-server client.
pub mod annotations;
pub mod buffer;
pub mod display;
pub mod document;
pub mod lsp;
pub mod motion;
pub mod pairs;
pub mod positions;
pub mod search;
pub mod syntax;
pub use ropey::{LineType, Rope};

/// O(1) equality shortcut for persistent snapshots; false is conservatively treated as changed.
pub fn rope_identity(a: &Rope, b: &Rope) -> bool {
    ropey::extra::esoterica::ropes_are_instances(a, b)
}

#[cfg(test)]
mod tests;
