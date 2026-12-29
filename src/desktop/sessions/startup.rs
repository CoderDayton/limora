//! What a launch reopens, per General's On launch and Reconnect running
//! sessions, applied to the saved layout before a window opens on it.
//! Sessions taken out of the layout stay in the sidebar, as closed panes do.

use std::path::Path;

use limora_core::api::{RecordingState, entries};
use limora_core::coordinator::{self, wire::Request};

use crate::desktop::{
    files::tabs::is_document,
    settings,
    shell::state::{self, State},
};

/// Rewrite the saved layout for a launch opening `folder`. Call only while
/// no window owns the state.
pub(crate) fn apply(root: &Path, folder: &Path) {
    let settings = settings::load();
    let startup = settings.text("general.startup");
    let reconnect = settings.flag("general.reconnect");
    if startup == "restore" && reconnect {
        return;
    }
    let live: Vec<String> = coordinator::request(root, Request::List)
        .and_then(entries)
        .map(|list| {
            list.into_iter()
                .filter(|entry| entry.state() == RecordingState::Live)
                .filter_map(|entry| entry.name)
                .collect()
        })
        .unwrap_or_default();
    let mut saved = state::load(root);
    let before = saved.clone();
    clean(&mut saved, &startup, reconnect, folder, &live);
    if saved != before
        && let Err(error) = state::encode(&saved).and_then(|bytes| state::write(root, &bytes))
    {
        eprintln!("limora: launch layout not saved: {error:#}");
    }
}

/// "restore" keeps every space's tabs, "last" only `folder`'s, "empty" none
/// and no running session. Without `reconnect`, no `live` session reopens.
fn clean(state: &mut State, startup: &str, reconnect: bool, folder: &Path, live: &[String]) {
    let mut closed: Vec<String> = Vec::new();
    state.tabs.retain(|tab| {
        let keep = match startup {
            "empty" => false,
            "last" => tab.space.as_deref() == Some(folder),
            _ => true,
        };
        if !keep {
            closed.extend(tab.panes().into_iter().map(str::to_owned));
        }
        keep
    });
    if startup == "empty" || !reconnect {
        state
            .tabs
            .retain_mut(|tab| tab.retain(|pane| !live.iter().any(|live| live == pane)));
        state.float = state.float.take().and_then(|float| {
            float.keep(|pane| startup != "empty" && !live.iter().any(|live| live == pane))
        });
        closed.extend(live.iter().cloned());
    }
    state
        .closed
        .extend(closed.into_iter().filter(|pane| !is_document(pane)));
    let shown = |pane: &String| state.tabs.iter().any(|tab| tab.contains(pane));
    state.focus = state.focus.take().filter(shown);
    state.maximized = state.maximized.take().filter(shown);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::tabs::{Axis, Tab};

    fn sample() -> State {
        let mut here = Tab::new("a".into(), Some("/here".into()));
        here.split("b".into(), Axis::Row);
        State {
            focus: Some("c".into()),
            maximized: Some("b".into()),
            tabs: vec![here, Tab::new("c".into(), Some("/there".into()))],
            ..State::default()
        }
    }

    fn panes(state: &State) -> Vec<Vec<&str>> {
        state.tabs.iter().map(Tab::panes).collect()
    }

    #[test]
    fn restore_with_reconnect_keeps_everything() {
        let mut state = sample();
        let before = state.clone();
        clean(
            &mut state,
            "restore",
            true,
            Path::new("/here"),
            &["a".into()],
        );
        assert_eq!(state, before);
    }

    #[test]
    fn last_space_keeps_only_that_spaces_tabs() {
        let mut state = sample();
        clean(&mut state, "last", true, Path::new("/here"), &["c".into()]);
        assert_eq!(panes(&state), [vec!["a", "b"]]);
        assert!(state.closed.contains("c"));
        assert_eq!(state.focus, None);
        assert_eq!(state.maximized.as_deref(), Some("b"));
    }

    #[test]
    fn empty_reopens_nothing() {
        let mut state = sample();
        let live = ["a".into(), "elsewhere".into()];
        clean(&mut state, "empty", true, Path::new("/here"), &live);
        assert!(state.tabs.is_empty());
        assert!(
            ["a", "b", "c", "elsewhere"]
                .iter()
                .all(|p| state.closed.contains(*p))
        );
        assert_eq!((state.focus, state.maximized), (None, None));
    }

    #[test]
    fn without_reconnect_live_sessions_leave_the_layout() {
        let mut state = sample();
        clean(
            &mut state,
            "restore",
            false,
            Path::new("/here"),
            &["b".into(), "c".into()],
        );
        assert_eq!(panes(&state), [vec!["a"]]);
        assert!(state.closed.contains("b") && state.closed.contains("c"));
        assert!(!state.closed.contains("a"));
        assert_eq!((state.focus, state.maximized), (None, None));
    }
}
