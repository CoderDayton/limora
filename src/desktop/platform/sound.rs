use notify_rust::{Notification, NotificationResponse};
use std::{f64::consts::PI, path::PathBuf, process::Command, sync::OnceLock};

const RATE: u32 = 48_000;
const PEAK_DB: f64 = -16.0;
const ATTACK: f64 = 0.022;
const FLOOR_DB: f64 = -45.0;
const FADE: f64 = 0.06;
const A4: f64 = 440.0;
const D5: f64 = 587.33;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Sound {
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

    fn score(self) -> &'static [Tone] {
        const DONE: &[Tone] = &[
            Tone::new(A4, 0.0, 0.35, 0.09, 0.02),
            Tone::new(D5, 0.055, 1.0, 0.14, 0.02),
        ];
        const ATTENTION: &[Tone] = &[
            Tone::new(D5, 0.0, 0.6, 0.16, 0.1),
            Tone::new(A4, 0.055, 1.0, 0.2, 0.1),
        ];
        match self {
            Self::Done => DONE,
            Self::Attention => ATTENTION,
        }
    }

    fn pcm(self) -> &'static [i16] {
        static DONE: OnceLock<Vec<i16>> = OnceLock::new();
        static ATTENTION: OnceLock<Vec<i16>> = OnceLock::new();
        let cell = match self {
            Self::Done => &DONE,
            Self::Attention => &ATTENTION,
        };
        cell.get_or_init(|| synth(self.score(), RATE))
    }

    fn wav(self, volume: f32) -> Vec<u8> {
        let gain = f64::from((volume / 100.).clamp(0., 1.)).powi(2);
        let scaled: Vec<i16> = self
            .pcm()
            .iter()
            .map(|&sample| (f64::from(sample) * gain).round() as i16)
            .collect();
        wav(&scaled, RATE)
    }

    pub fn play(self, volume: f32) {
        if volume <= 0. {
            return;
        }
        std::thread::spawn(move || {
            let Some(path) = self.file(volume) else {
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
    fn file(self, volume: f32) -> Option<PathBuf> {
        let folder = dirs_cache()?.join("limora/sounds");
        let path = folder.join(self.name());
        let bytes = self.wav(volume);
        if std::fs::read(&path).ok().as_ref() != Some(&bytes) {
            std::fs::create_dir_all(&folder).ok()?;
            std::fs::write(&path, &bytes).ok()?;
        }
        Some(path)
    }
}

#[derive(Clone, Copy)]
struct Tone {
    frequency: f64,
    at: f64,
    level: f64,
    tau: f64,
    warmth: f64,
}

impl Tone {
    const fn new(frequency: f64, at: f64, level: f64, tau: f64, warmth: f64) -> Self {
        Self {
            frequency,
            at,
            level,
            tau,
            warmth,
        }
    }

    fn sample(&self, time: f64) -> f64 {
        let t = time - self.at;
        if t < 0.0 {
            return 0.0;
        }
        let phase = 2.0 * PI * self.frequency * t;
        let partials = [(1.0, 1.0), (2.0, self.warmth), (3.0, self.warmth * 0.3)];
        let ring: f64 = partials
            .iter()
            .map(|&(k, amplitude)| {
                amplitude * (k * phase).sin() * (-t * (1.0 + k) / 2.0 / self.tau).exp()
            })
            .sum();
        let rise = 0.5 - 0.5 * (PI * (t / ATTACK).min(1.0)).cos();
        ring * rise * self.level
    }
}

fn synth(tones: &[Tone], rate: u32) -> Vec<i16> {
    let rate_f = f64::from(rate);
    let length = (1.2 * rate_f) as usize;
    let mut mix: Vec<f64> = (0..length)
        .map(|i| {
            let time = i as f64 / rate_f;
            tones.iter().map(|tone| tone.sample(time)).sum()
        })
        .collect();
    let window = (rate / 50) as usize;
    let mut energy = vec![0.0; length + 1];
    for (i, sample) in mix.iter().enumerate() {
        energy[i + 1] = energy[i] + sample * sample;
    }
    let level = |i: usize| {
        let (from, to) = (i.saturating_sub(window / 2), (i + window / 2).min(length));
        ((energy[to] - energy[from]) / window as f64).sqrt()
    };
    let loudest = (0..length).map(level).fold(0.0, f64::max);
    let floor = loudest * 10f64.powf(FLOOR_DB / 20.0);
    let end = (0..length)
        .rev()
        .find(|&i| level(i) > floor)
        .map_or(0, |i| i + 1);
    mix.truncate(end);
    let fade = ((FADE * rate_f) as usize).min(end);
    for (step, sample) in mix[end - fade..].iter_mut().enumerate() {
        *sample *= 1.0 - step as f64 / (fade.max(2) - 1) as f64;
    }
    let peak = mix.iter().fold(0.0_f64, |peak, s| peak.max(s.abs()));
    let gain = 10f64.powf(PEAK_DB / 20.0) / peak.max(f64::EPSILON);
    mix.into_iter()
        .map(|sample| (sample * gain * 32767.0).round() as i16)
        .collect()
}

fn wav(samples: &[i16], rate: u32) -> Vec<u8> {
    let data = (samples.len() * 2) as u32;
    let mut bytes = Vec::with_capacity(44 + data as usize);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&rate.to_le_bytes());
    bytes.extend_from_slice(&(rate * 2).to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data.to_le_bytes());
    for sample in samples {
        bytes.extend_from_slice(&sample.to_le_bytes());
    }
    bytes
}

fn dirs_cache() -> Option<PathBuf> {
    std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))
}

const OPEN: &str = "default";

pub(crate) struct Notice {
    pub clicked: async_channel::Receiver<()>,
    pub opened: async_channel::Sender<()>,
    /// Dropping it closes the popup and ends the wait behind it, which a
    /// desktop that never reports an expired popup closed would leave running.
    pub keep: async_channel::Sender<()>,
}

fn is_click(response: &NotificationResponse) -> bool {
    matches!(response, NotificationResponse::Default)
}

pub(crate) fn notify(title: &str, body: &str) -> Notice {
    let (click, clicked) = async_channel::bounded(1);
    let (opened, done) = async_channel::bounded(1);
    let (keep, dropped) = async_channel::bounded::<()>(1);
    let (title, body) = (title.to_owned(), body.to_owned());
    std::thread::spawn(move || {
        let Ok(handle) = Notification::new()
            .appname("Limora")
            .icon("limora")
            .summary(&title)
            .body(&body)
            .action(OPEN, "Open")
            .show()
        else {
            return;
        };
        let mut chosen = false;
        futures_lite::future::block_on(futures_lite::future::or(
            handle.wait_for_action_async(|response| chosen = is_click(response)),
            async {
                // Nothing is ever sent: this returns when `keep` is dropped.
                let _ = dropped.recv().await;
                handle.close_async().await;
            },
        ));
        if chosen && click.try_send(()).is_ok() && done.recv_blocking().is_ok() {
            handle.close();
        }
    });
    Notice {
        clicked,
        opened,
        keep,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_notification_body_counts_as_a_click() {
        assert!(is_click(&NotificationResponse::Default));
        assert!(!is_click(&NotificationResponse::Action("other".into())));
        assert!(!is_click(&NotificationResponse::Closed(
            notify_rust::CloseReason::Expired
        )));
    }

    #[test]
    #[ignore = "shows a popup on the desktop"]
    fn dropping_a_notice_ends_its_wait() {
        let notice = notify("Limora test", "This closes by itself");
        let pause = std::time::Duration::from_secs(1);
        std::thread::sleep(pause);
        assert!(!notice.clicked.is_closed(), "no popup to wait on");
        drop(notice.keep);
        std::thread::sleep(pause);
        // The waiting thread holds the other end until it returns.
        assert!(notice.clicked.is_closed(), "the wait is still running");
    }

    fn samples(sound: Sound) -> Vec<i16> {
        decode(&sound.wav(100.))
    }

    fn decode(wav: &[u8]) -> Vec<i16> {
        wav[44..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| i16::from_le_bytes(*pair))
            .collect()
    }

    #[test]
    fn each_sound_is_a_short_playable_wav() {
        for (sound, shortest, longest) in
            [(Sound::Done, 0.75, 0.85), (Sound::Attention, 1.05, 1.15)]
        {
            let wav = sound.wav(100.);
            assert_eq!(&wav[..4], b"RIFF");
            assert_eq!(&wav[8..16], b"WAVEfmt ");
            assert_eq!(u32::from_le_bytes(wav[24..28].try_into().unwrap()), RATE);
            let data = u32::from_le_bytes(wav[40..44].try_into().unwrap()) as usize;
            assert_eq!(data + 44, wav.len());
            let seconds = (data / 2) as f64 / f64::from(RATE);
            assert!(
                (shortest..longest).contains(&seconds),
                "{sound:?} {seconds}s"
            );
        }
    }

    #[test]
    fn sounds_peak_quietly_and_start_and_end_silent() {
        let target = (32767.0 * 10f64.powf(PEAK_DB / 20.0)).round() as u16;
        for sound in [Sound::Done, Sound::Attention] {
            let pcm = samples(sound);
            let peak = pcm.iter().map(|s| s.unsigned_abs()).max().unwrap();
            assert!(peak.abs_diff(target) <= 1, "{sound:?} peak {peak}");
            assert!(pcm[0].unsigned_abs() < 50);
            assert!(pcm[pcm.len() - 1].unsigned_abs() < 50);
        }
    }

    #[test]
    fn volume_follows_an_audio_taper() {
        let peak = |volume: f32| {
            decode(&Sound::Done.wav(volume))
                .iter()
                .map(|s| s.unsigned_abs())
                .max()
                .unwrap()
        };
        let full = f64::from(peak(100.));
        assert!((f64::from(peak(50.)) / full - 0.25).abs() < 0.01);
        assert_eq!(peak(0.), 0);
        assert_eq!(peak(150.), peak(100.));
    }

    #[test]
    fn the_two_sounds_differ() {
        assert_ne!(samples(Sound::Done), samples(Sound::Attention));
    }
}
