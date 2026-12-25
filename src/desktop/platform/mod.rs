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
