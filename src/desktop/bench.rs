use std::{
    fs::OpenOptions,
    io::Write,
    path::PathBuf,
    sync::{
        LazyLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use gpui::{Context, Window};

#[derive(Clone, Copy)]
pub(crate) enum View {
    Shell,
    Sidebar,
    StatusBar,
    Files,
    Terminal,
    Spinner,
    Glow,
    File,
}

const NAMES: [&str; 8] = [
    "shell",
    "sidebar",
    "status_bar",
    "files",
    "terminal",
    "spinner",
    "glow",
    "file_view",
];

static FILE: LazyLock<Option<PathBuf>> =
    LazyLock::new(|| std::env::var_os("LIMORA_BENCH").map(PathBuf::from));
static COUNTS: [AtomicU64; 8] = [const { AtomicU64::new(0) }; 8];
static NANOS: [AtomicU64; 8] = [const { AtomicU64::new(0) }; 8];

const EVERY: Duration = Duration::from_secs(2);

pub(crate) struct Render(Option<(View, Instant)>);

pub(crate) fn render(view: View) -> Render {
    Render(FILE.is_some().then(|| (view, Instant::now())))
}

impl Drop for Render {
    fn drop(&mut self) {
        if let Some((view, start)) = self.0 {
            let at = view as usize;
            COUNTS[at].fetch_add(1, Ordering::Relaxed);
            NANOS[at].fetch_add(start.elapsed().as_nanos() as u64, Ordering::Relaxed);
        }
    }
}

pub(crate) fn watch<T: 'static>(window: &mut Window, cx: &mut Context<T>) {
    let Some(path) = FILE.clone() else {
        return;
    };
    cx.spawn_in(window, async move |_, cx| {
        let started = Instant::now();
        loop {
            cx.background_executor().timer(EVERY).await;
            if cx.update(|_, _| ()).is_err() {
                break;
            }
            let mut line = format!("{{\"t\":{:.1}", started.elapsed().as_secs_f32());
            for (at, name) in NAMES.iter().enumerate() {
                let count = COUNTS[at].swap(0, Ordering::Relaxed);
                let nanos = NANOS[at].swap(0, Ordering::Relaxed);
                line.push_str(&format!(",\"{name}\":[{count},{:.2}]", nanos as f64 / 1e6));
            }
            line.push_str("}\n");
            if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&path) {
                let _ = file.write_all(line.as_bytes());
            }
        }
    })
    .detach();
}
