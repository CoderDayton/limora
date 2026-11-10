//! Transactional, versioned per-session storage.

mod archive;
mod journal;

pub use journal::{Compaction, JournalEvent, Store, Updates};
