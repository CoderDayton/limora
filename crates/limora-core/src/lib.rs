//! Limora's headless core: the coordinator, PTY workers, durable terminal
//! recordings and the `lc` command line.

pub mod api;
pub mod cli;
pub mod core;
pub mod limits;
pub mod storage;
pub mod terminal;
