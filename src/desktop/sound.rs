//! The two alert sounds and desktop notifications. Sounds are made with
//! signalflow by `assets/sounds/render.py` and played through PipeWire or
//! PulseAudio, so playback needs no audio library.
use std::{path::PathBuf, process::Command};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Sound {
    /// An agent finished its turn.
    Done,
    /// An agent, or a terminal bell, wants a look.
    Attention,
}

impl Sound {
    fn name(self) -> &'static str {
        match self {
            Self::Done => "done.wav",
            Self::Attention => "attention.wav",
        }
    }

    fn bytes(self) -> &'static [u8] {
        match self {
            Self::Done => include_bytes!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/assets/sounds/done.wav"
            )),
            Self::Attention => include_bytes!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/assets/sounds/attention.wav"
            )),
        }
    }

    /// Play in the background; a missing player stays silent.
    pub fn play(self) {
        std::thread::spawn(move || {
            let Some(path) = self.file() else {
                return;
            };
            for player in ["pw-play", "paplay", "aplay"] {
                let mut command = Command::new(player);
                if player == "aplay" {
                    command.arg("-q");
                }
                if command.arg(&path).status().is_ok() {
                    return;
                }
            }
        });
    }

    /// The sound written once to the cache, where players can read it.
    fn file(self) -> Option<PathBuf> {
        let folder = dirs_cache()?.join("limora/sounds");
        let path = folder.join(self.name());
        let current = std::fs::read(&path).is_ok_and(|bytes| bytes == self.bytes());
        if !current {
            std::fs::create_dir_all(&folder).ok()?;
            std::fs::write(&path, self.bytes()).ok()?;
        }
        Some(path)
    }
}

fn dirs_cache() -> Option<PathBuf> {
    std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))
}

/// A desktop notification through `notify-send`; nothing when it is missing.
pub(super) fn notify(title: &str, body: &str) {
    let (title, body) = (title.to_owned(), body.to_owned());
    std::thread::spawn(move || {
        let _ = Command::new("notify-send")
            .args(["--app-name=Limora", "--icon=limora", &title, &body])
            .status();
    });
}
