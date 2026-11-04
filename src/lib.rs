//! Core library for Limora.

pub mod app;
pub mod core;
#[cfg(all(unix, feature = "desktop"))]
pub mod desktop;
pub mod storage;
pub mod terminal;
