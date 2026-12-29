//! Bring back the saved layout's sessions whose workers died, such as with
//! the machine, before a window opens on it: each gets a new session that
//! continues its history, in the same pane of the same tab.

use std::collections::BTreeMap;
use std::path::Path;

use limora_core::api::{Recording, RecordingState};
use limora_core::coordinator::{self, wire::Request};
use limora_core::terminal::Size;

use crate::desktop::shell::state::{self, State};

/// Revive what the saved tabs hold and save the layout with the new
/// sessions in their places. Call only while no window owns the state.
pub(crate) fn saved_sessions(root: &Path) {
    let mut saved = state::load(root);
    let held: Vec<String> = saved
        .tabs
        .iter()
        .flat_map(|tab| tab.panes())
        .map(str::to_owned)
        .chain(saved.float.iter().flat_map(|float| float.tabs.clone()))
        .collect();
    if held.is_empty() {
        return;
    }
    let Ok(list) = coordinator::request(root, Request::List).and_then(limora_core::api::entries)
    else {
        return;
    };
    // A revive the core finished whose layout was never saved (the launch
    // was interrupted, or the save failed) left its pane on the replaced
    // session: the pane follows it to the one that continues it.
    let now: Vec<(&str, &str)> = held
        .iter()
        .map(|pane| (pane.as_str(), successor(&list, pane)))
        // One already in a pane of its own is not shown twice.
        .filter(|(pane, session)| pane == session || !held.iter().any(|h| h == session))
        .collect();
    let mut renamed: BTreeMap<String, String> = now
        .iter()
        .filter(|(pane, session)| pane != session)
        .map(|(pane, session)| ((*pane).to_owned(), (*session).to_owned()))
        .collect();
    let lost = now.iter().filter(|(_, session)| {
        list.iter()
            .find(|entry| entry.name.as_deref() == Some(*session))
            .is_some_and(|entry| entry.state() == RecordingState::Lost)
    });
    // All at once: the core starts different sessions side by side, so the
    // wait is the slowest one, not their sum.
    let revived: Vec<(&str, String)> = std::thread::scope(|scope| {
        let revivals: Vec<_> = lost
            .map(|&(pane, session)| scope.spawn(move || (pane, session, revive(root, session))))
            .collect();
        revivals
            .into_iter()
            .filter_map(|revival| revival.join().ok())
            .filter_map(|(pane, session, result)| match result {
                Ok(selector) => Some((pane, selector)),
                Err(error) => {
                    eprintln!("limora: {session} stays as it was: {error:#}");
                    None
                }
            })
            .collect()
    });
    for (pane, selector) in revived {
        renamed.insert(pane.to_owned(), selector);
    }
    if renamed.is_empty() {
        return;
    }
    rename(&mut saved, &renamed);
    if let Err(error) = state::encode(&saved).and_then(|bytes| state::write(root, &bytes)) {
        eprintln!("limora: revived sessions not saved in the layout: {error:#}");
    }
}

/// The session standing in for `name`: itself, or the last still listed of
/// those that replaced it in turn.
fn successor<'a>(list: &'a [Recording], name: &'a str) -> &'a str {
    let mut now = name;
    // Bounded, so a damaged chain cannot loop.
    for _ in 0..list.len() {
        let next = list
            .iter()
            .find(|entry| entry.name.as_deref() == Some(now))
            .filter(|entry| entry.state() == RecordingState::Replaced)
            .and_then(|entry| entry.last_process["replaced_by"].as_str())
            .filter(|next| {
                list.iter()
                    .any(|entry| entry.name.as_deref() == Some(*next))
            });
        match next {
            Some(next) => now = next,
            None => break,
        }
    }
    now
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
        if let Some(float) = &mut state.float {
            float.rename(from, to);
        }
        if let Some(seen) = state.seen.remove(from) {
            state.seen.insert(to.clone(), seen);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::tabs::{Axis, Tab};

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

    #[test]
    fn a_replaced_session_leads_to_the_one_that_continues_it() {
        let entry = |name: &str, phase: &str, by: Option<&str>| Recording {
            name: Some(name.into()),
            last_process: serde_json::json!({ "phase": phase, "replaced_by": by }),
            ..Recording::default()
        };
        let list = [
            entry("a", "replaced", Some("b")),
            entry("b", "replaced", Some("c")),
            entry("c", "running", None),
            // Its replacement is gone from the listing.
            entry("d", "replaced", Some("gone")),
            entry("loop", "replaced", Some("loop")),
        ];
        assert_eq!(successor(&list, "a"), "c");
        assert_eq!(successor(&list, "c"), "c");
        assert_eq!(successor(&list, "d"), "d");
        assert_eq!(successor(&list, "loop"), "loop");
        assert_eq!(successor(&list, "unknown"), "unknown");
    }
}
