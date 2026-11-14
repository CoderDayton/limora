//! The built-in code editor, drawn directly with GPUI. Adapted from
//! fast-code-editor 0.2 (MIT; see LICENSE here).
pub mod core;
mod element;
mod find;
pub mod hover;
mod input;
mod language_server;
mod overview;
mod theme;
mod view;
mod wrap;

pub use input::init;
pub use language_server::{ServerConfig, ServerInfo, ServerStatus};
pub use theme::*;
pub use view::*;

#[cfg(test)]
mod tests;
