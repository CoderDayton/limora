//! Limora's headless core: the coordinator, PTY workers, durable terminal
//! recordings and the `lc` command line.

pub mod agents;
pub mod api;
#[cfg(unix)]
pub mod attach;
pub mod caps;
pub mod claims;
pub mod cli;
#[cfg(unix)]
pub mod client;
#[cfg(unix)]
pub mod coordinator;
pub mod limits;
#[cfg(unix)]
pub mod process;
pub mod restore;
pub mod session;
pub mod storage;
pub mod terminal;
#[cfg(unix)]
pub mod worker;

use std::path::PathBuf;

/// The data folder: `$XDG_DATA_HOME/limora`, else `~/.local/share/limora`.
pub fn data_root(xdg: Option<PathBuf>, home: Option<PathBuf>) -> anyhow::Result<PathBuf> {
    use anyhow::Context;
    let base = match xdg.filter(|path| path.is_absolute()) {
        Some(path) => path,
        None => home
            .filter(|path| path.is_absolute())
            .context("HOME is not set")?
            .join(".local/share"),
    };
    Ok(base.join("limora"))
}

/// [`data_root`] from this process's environment.
pub fn default_root() -> anyhow::Result<PathBuf> {
    data_root(
        std::env::var_os("XDG_DATA_HOME").map(PathBuf::from),
        std::env::var_os("HOME").map(PathBuf::from),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_root_follows_xdg_then_home() {
        let root = |xdg: Option<&str>, home: Option<&str>| {
            data_root(xdg.map(Into::into), home.map(Into::into)).ok()
        };
        assert_eq!(
            root(Some("/data"), Some("/home/u")),
            Some(PathBuf::from("/data/limora"))
        );
        // The XDG spec ignores relative values.
        assert_eq!(
            root(Some("rel"), Some("/home/u")),
            Some(PathBuf::from("/home/u/.local/share/limora"))
        );
        assert_eq!(root(None, None), None);
    }
}
