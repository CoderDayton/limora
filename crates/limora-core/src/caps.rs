//! The memory and CPU a session's programs may use.
//!
//! The core owns both the default for new sessions, in [`FILE`] in its data
//! folder, and each session's own limit, in the same file in the session's
//! folder. A session copies the default when it starts, and one that is
//! revived keeps the limit it had. The session's worker enforces it.

use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

const FILE: &str = "limit.json";
/// Below this a shell may not even start.
const MIN_MEMORY: u64 = 16 << 20;
/// The kernel's shortest CPU quota.
const MIN_CPU: f64 = 0.01;
const MAX_CPU: f64 = 10_000.;

/// Why no session here can have a limit, on a system without a way to hold
/// all of a session's programs to one.
pub const UNAVAILABLE: Option<&str> = if cfg!(target_os = "macos") {
    Some("macOS cannot limit a session's memory or CPU use")
} else {
    None
};

/// What a session's programs may use together; `None` is no limit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Caps {
    /// Bytes of memory.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory: Option<u64>,
    /// CPUs' worth of time: 0.5 is half of one, 2 is two.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpu: Option<f64>,
}

/// A change to [`Caps`]: `None` keeps a part, zero removes its limit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Change {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpu: Option<f64>,
}

/// The core's answer about a limit.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct Limit {
    pub limit: Caps,
    /// For a session: whether its worker holds it to that now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_force: Option<bool>,
}

impl Caps {
    pub(crate) fn validate(&self) -> Result<()> {
        ensure!(
            self.memory.is_none_or(|bytes| bytes >= MIN_MEMORY),
            "a memory limit must be at least {}",
            show_bytes(MIN_MEMORY)
        );
        ensure!(
            self.cpu
                .is_none_or(|cpus| (MIN_CPU..=MAX_CPU).contains(&cpus)),
            "a CPU limit must be {MIN_CPU} to {MAX_CPU} CPUs"
        );
        Ok(())
    }

    pub(crate) fn changed(mut self, change: Change) -> Result<Self> {
        if let Some(bytes) = change.memory {
            self.memory = (bytes != 0).then_some(bytes);
        }
        if let Some(cpus) = change.cpu {
            self.cpu = (cpus != 0.).then_some(cpus);
        }
        self.validate()?;
        Ok(self)
    }

    pub fn is_none(&self) -> bool {
        *self == Self::default()
    }

    /// The limit saved in `folder`; none without a file.
    pub fn load(folder: &Path) -> Result<Self> {
        let path = folder.join(FILE);
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Self::default()),
            Err(error) => return Err(error).with_context(|| format!("read {}", path.display())),
        };
        let caps: Self =
            serde_json::from_slice(&bytes).with_context(|| format!("read {}", path.display()))?;
        caps.validate()
            .with_context(|| path.display().to_string())?;
        Ok(caps)
    }

    pub(crate) fn save(&self, folder: &Path) -> Result<()> {
        crate::storage::save_json(folder, FILE, self)
    }
}

/// Reads `4G`, `512 MiB` or `1.5gb`, in units of 1024, or plain bytes.
pub fn parse_bytes(text: &str) -> Result<u64, String> {
    let text = text.trim();
    let split = text
        .find(|letter: char| !letter.is_ascii_digit() && letter != '.')
        .unwrap_or(text.len());
    let (number, unit) = text.split_at(split);
    let shift = match unit.trim().to_ascii_lowercase().as_str() {
        "" | "b" => Some(0),
        "k" | "kb" | "kib" => Some(10),
        "m" | "mb" | "mib" => Some(20),
        "g" | "gb" | "gib" => Some(30),
        "t" | "tb" | "tib" => Some(40),
        _ => None,
    };
    let bytes = shift
        .zip(number.parse::<f64>().ok())
        .map(|(shift, number)| (number * (1_u64 << shift) as f64).round());
    bytes
        .filter(|bytes| *bytes < u64::MAX as f64)
        .map(|bytes| bytes as u64)
        .ok_or_else(|| format!("{text:?} is not a size; write one like 4G or 512M"))
}

/// `4 GiB`, `1.5 MiB` or, when no unit fits exactly to two decimals, bytes.
pub fn show_bytes(bytes: u64) -> String {
    for (shift, unit) in [(40, "TiB"), (30, "GiB"), (20, "MiB"), (10, "KiB")] {
        let one = 1_u64 << shift;
        if bytes < one {
            continue;
        }
        let number = bytes as f64 / one as f64;
        if (number * 100.).fract() == 0. {
            return format!("{number} {unit}");
        }
    }
    format!("{bytes} bytes")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_read_back_as_they_are_shown() {
        for (text, bytes, shown) in [
            ("4G", 4 << 30, "4 GiB"),
            (" 512 MiB ", 512 << 20, "512 MiB"),
            ("1.5gb", 3 << 29, "1.5 GiB"),
            ("65536", 64 << 10, "64 KiB"),
            ("1073741825", (1 << 30) + 1, "1073741825 bytes"),
        ] {
            assert_eq!(parse_bytes(text), Ok(bytes), "{text}");
            assert_eq!(show_bytes(bytes), shown);
        }
        for text in ["", "G", "4X", "-1G", "1.2.3G", "99999999999T"] {
            assert!(parse_bytes(text).is_err(), "{text}");
        }
    }

    #[test]
    fn a_change_keeps_what_it_leaves_out_and_zero_removes() {
        let both = Caps::default()
            .changed(Change {
                memory: Some(4 << 30),
                cpu: Some(0.5),
            })
            .unwrap();
        let freed = both.changed(Change {
            memory: Some(0),
            cpu: None,
        });
        assert_eq!(
            freed.unwrap(),
            Caps {
                memory: None,
                cpu: Some(0.5)
            }
        );
        for (memory, cpu) in [
            (Some(1 << 20), None),
            (None, Some(-1.)),
            (None, Some(f64::NAN)),
        ] {
            assert!(both.changed(Change { memory, cpu }).is_err());
        }
    }

    #[test]
    fn a_folder_holds_its_limit() {
        let folder = tempfile::tempdir().unwrap();
        assert!(Caps::load(folder.path()).unwrap().is_none());
        let caps = Caps {
            memory: Some(1 << 30),
            cpu: Some(2.),
        };
        caps.save(folder.path()).unwrap();
        assert_eq!(Caps::load(folder.path()).unwrap(), caps);
        fs::write(folder.path().join(FILE), r#"{"memory":1}"#).unwrap();
        let error = format!("{:#}", Caps::load(folder.path()).unwrap_err());
        assert!(error.contains(FILE), "{error}");
    }
}
