//! Bring back the saved layout's sessions whose workers died, such as with
//! the machine, before a window opens on it: each gets a new session that
//! continues its history, in the same pane of the same tab.

use std::collections::BTreeMap;
use std::path::Path;

use limora_core::api::RecordingState;
use limora_core::core::coordinator::{self, wire::Request};
use limora_core::terminal::Size;

use super::state::{self, State};

/// Revive what the saved tabs hold and save the layout with the new
/// sessions in their places. Call only while no window owns the state.
pub(crate) fn saved_sessions(root: &Path) {
    let mut saved = state::load(root);
    let held: Vec<String> = saved
        .tabs
        .iter()
        .flat_map(|tab| tab.panes())
        .map(str::to_owned)
        .collect();
    if held.is_empty() {
        return;
    }
    let Ok(list) = coordinator::request(root, Request::List).and_then(limora_core::api::entries)
    else {
        return;
    };
    let lost: Vec<&str> = list
        .iter()
        .filter(|entry| entry.state() == RecordingState::Lost)
        .filter_map(|entry| entry.name.as_deref())
        .filter(|name| held.iter().any(|h| h == name))
        .collect();
    // All at once: the core starts different sessions side by side, so the
    // wait is the slowest one, not their sum.
    let renamed: BTreeMap<String, String> = std::thread::scope(|scope| {
        let revivals: Vec<_> = lost
            .iter()
            .map(|name| scope.spawn(move || (*name, revive(root, name))))
            .collect();
        revivals
            .into_iter()
            .filter_map(|revival| revival.join().ok())
            .filter_map(|(name, result)| match result {
                Ok(selector) => Some((name.to_owned(), selector)),
                Err(error) => {
                    eprintln!("limora: {name} stays as it was: {error:#}");
                    None
                }
            })
            .collect()
    });
    if renamed.is_empty() {
        return;
    }
    rename(&mut saved, &renamed);
    if let Err(error) = state::encode(&saved).and_then(|bytes| state::write(root, &bytes)) {
        eprintln!("limora: revived sessions not saved in the layout: {error:#}");
    }
}

/// The new session continuing `name`.
fn revive(root: &Path, name: &str) -> anyhow::Result<String> {
    // The window resizes it to its pane at once.
    let size = Size { cols: 80, rows: 24 };
    limora_core::cli::revive_session(root, name, size)
        .and_then(limora_core::api::Started::parse)
        .and_then(|started| started.selector())
}

/// Every reference to an old pane now names its new session.
fn rename(state: &mut State, renamed: &BTreeMap<String, String>) {
    let new = |pane: &str| renamed.get(pane).cloned();
    for tab in &mut state.tabs {
        for (from, to) in renamed {
            tab.rename(from, to);
        }
    }
    for pane in state
        .focus
        .iter_mut()
        .chain(state.maximized.iter_mut())
        .chain(state.space_focus.values_mut())
    {
        if let Some(to) = new(pane) {
            *pane = to;
        }
    }
    for (from, to) in renamed {
        if let Some(seen) = state.seen.remove(from) {
            state.seen.insert(to.clone(), seen);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::shell::tabs::{Axis, Tab};

    #[test]
    fn a_revived_session_takes_the_old_ones_place_everywhere() {
        let mut tab = Tab::new("old".into(), Some("/p".into()));
        tab.split("kept".into(), Axis::Row);
        tab.layout.resize(&[], 0, 0.3, 0.1);
        let layout = tab.layout.clone();
        let mut state = State {
            focus: Some("old".into()),
            maximized: Some("old".into()),
            tabs: vec![tab],
            space_focus: BTreeMap::from([("/p".into(), "old".into())]),
            seen: BTreeMap::from([("old".into(), 7)]),
            ..State::default()
        };
        rename(&mut state, &BTreeMap::from([("old".into(), "new".into())]));
        assert_eq!(state.tabs[0].panes(), ["new", "kept"]);
        // Same split, same sizes.
        let mut expected = Tab::new("x".into(), None);
        expected.layout = layout;
        expected.rename("old", "new");
        assert_eq!(state.tabs[0].layout, expected.layout);
        assert_eq!(state.focus.as_deref(), Some("new"));
        assert_eq!(state.maximized.as_deref(), Some("new"));
        assert_eq!(state.space_focus[Path::new("/p")].as_str(), "new");
        assert_eq!(state.seen.get("new"), Some(&7));
    }
}
