pub(crate) mod activation;
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
pub(crate) mod clipboard;
#[cfg(target_os = "macos")]
pub(crate) mod finder;
pub(crate) mod folders;
pub(crate) mod keys;
#[cfg(target_os = "macos")]
pub(crate) mod menu;
pub(crate) mod monitors;
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
pub(crate) mod notice;
pub(crate) mod sound;

/// Folder watching is refused past a twelfth of the open-file limit, which
/// macOS starts at 256.
#[cfg(target_os = "macos")]
pub(crate) fn raise_open_files() {
    use nix::sys::resource::{Resource, getrlimit, setrlimit};
    /// `OPEN_MAX` in `<sys/syslimits.h>`.
    const MOST: u64 = 10_240;
    if let Ok((soft, hard)) = getrlimit(Resource::RLIMIT_NOFILE)
        && soft < MOST
    {
        let _ = setrlimit(Resource::RLIMIT_NOFILE, hard.min(MOST), hard);
    }
}
