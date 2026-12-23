pub mod branch;
pub mod changes;
mod cli;
pub mod clone;
pub mod commit;
mod delta;
pub mod diff;
mod filter;
pub mod log;
pub mod pull;
pub mod repo;
pub mod status;
pub mod summary;
pub mod watch;
pub mod worktree;

#[cfg(test)]
mod fixture;
#[cfg(test)]
mod scenarios;

pub use cli::Error;
pub use repo::toplevel;
pub use status::{Badge, Git, status};
pub use summary::{Summary, summary};
