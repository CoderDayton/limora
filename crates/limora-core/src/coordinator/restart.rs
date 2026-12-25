//! Bringing back sessions that ran a listed command (see [`crate::restore`])\n//! when the core starts, and when a worker dies while it runs.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};
use std::time::{Duration, Instant};

use anyhow::Result;
use serde_json::Value;

use super::{ContextState, STATUS_PROBE_BUDGET, head, on_state, revive};
use crate::restore::{self, Rule, Running};
use crate::session::DATABASE;
use crate::storage::Store;
use crate::terminal::Size;
use crate::worker::protocol;

const CHECK: Duration = Duration::from_secs(5);
/// A session brought back this recently that is lost again is left alone.
const LOOP: Duration = Duration::from_secs(60);
/// Sessions brought back at once.
const THREADS: usize = 4;

#[derive(Default)]
struct Watch {
    /// Lost at the last check. A shutdown kills workers moments before the
    /// core, so one check is not enough to call it a crash.
    lost: HashSet<String>,
    /// When each session this core brought back started.
    started: HashMap<String, Instant>,
    /// Sessions that failed to come back, or were lost again at once.
    left: HashSet<String>,
}

pub(super) async fn run(state: Arc<ContextState>) {
    let mut watch = Watch::default();
    let mut starting = true;
    loop {
        let checked = on_state(&state, move |state| {
            let mut watch = watch;
            if let Err(error) = check(state, &mut watch, starting) {
                eprintln!("restore commands: {error:#}");
            }
            Ok(watch)
        })
        .await;
        watch = checked.unwrap_or_default();
        starting = false;
        tokio::time::sleep(CHECK).await;
    }
}

fn check(state: &ContextState, watch: &mut Watch, starting: bool) -> Result<()> {
    let rules = restore::rules(state.registry.root());
    if rules.is_empty() {
        watch.lost.clear();
        return Ok(());
    }
    let lost: Vec<String> = state
        .registry
        .list(true)?
        .iter()
        .filter(|path| listed(state, path, &rules) && gone(path))
        .filter_map(|path| Some(path.file_name()?.to_str()?.to_owned()))
        .filter(|name| !watch.left.contains(name))
        .collect();
    let (again, due): (Vec<String>, Vec<String>) = lost
        .iter()
        .filter(|name| starting || watch.lost.contains(*name))
        .cloned()
        .partition(|name| {
            watch
                .started
                .get(name)
                .is_some_and(|started| started.elapsed() < LOOP)
        });
    for name in &again {
        eprintln!("session {name} was lost again right after it came back; leaving it");
    }
    watch.left.extend(again);
    watch.lost = lost.into_iter().collect();
    let results = Mutex::new(Vec::new());
    let next = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..THREADS.min(due.len()) {
            scope.spawn(|| {
                while let Some(name) = due.get(next.fetch_add(1, Ordering::SeqCst)) {
                    // The window resizes it once it opens the session.
                    let revived = Size::new(80, 24).and_then(|size| revive(state, name, size));
                    results.lock().unwrap().push((name.clone(), revived));
                }
            });
        }
    });
    for (name, revived) in results.into_inner().unwrap() {
        match revived.as_ref().map(new_name) {
            Ok(new) => {
                watch.started.extend(new.map(|new| (new, Instant::now())));
            }
            Err(error) => {
                eprintln!("session {name} did not come back: {error:#}");
                watch.left.insert(name);
            }
        }
    }
    Ok(())
}

fn new_name(receipt: &Value) -> Option<String> {
    let directory = PathBuf::from(receipt["directory"].as_str()?);
    Some(directory.file_name()?.to_str()?.to_owned())
}

/// Whether the session at `path` last ran a listed command.
fn listed(state: &ContextState, path: &Path, rules: &[Rule]) -> bool {
    let Ok((_, _, Some(process))) = head(&state.heads, &path.join(DATABASE)) else {
        return false;
    };
    crate::api::running(&process)
        && serde_json::from_value::<Running>(process["running"].clone())
            .is_ok_and(|running| restore::command(rules, &running).is_some())
}

/// Whether the worker there died. One that is only stalled does not answer
/// either, but still holds its recording.
fn gone(path: &Path) -> bool {
    protocol::sample_status(path, Instant::now() + STATUS_PROBE_BUDGET).is_err()
        && Store::open(&path.join(DATABASE), true).is_ok()
}
