//! Limora's desktop window. The durable terminal core lives in `limora-core`.

pub mod app;
#[cfg(unix)]
pub mod desktop;

pub use limora_core::{core, storage, terminal};
