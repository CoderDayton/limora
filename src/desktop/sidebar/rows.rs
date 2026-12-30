use super::SidebarLayout;
use crate::desktop::{
    agents::{Agent, Detection},
    shell::{
        Shell,
        format::{front_program, state_tint},
    },
    tabs::running::busy_with,
    ui::paths,
    workspace::{Session, Space, State, Worktree},
};
use gpui::{App, Hsla};
use std::path::Path;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Row<T> {
    Head(usize, bool),
    Item(T),
    /// A temporary worktree with no tab in it, under the agent that made it.
    Made(usize),
    /// The line the other temporary worktrees fold into: them, and whether
    /// they show.
    Fold(Vec<usize>, bool),
    /// One of them, while they show.
    Loose(usize),
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct TabRow<'a> {
    pub session: &'a Session,
    pub tab: Option<usize>,
    pub shown: bool,
}

pub(crate) struct SpaceRow<'a> {
    pub index: usize,
    pub space: &'a Space,
    pub open: bool,
    pub selected: bool,
    pub blank: bool,
    pub letters: String,
    pub rows: Vec<Row<TabRow<'a>>>,
    pub lights: Vec<Light>,
}

impl SpaceRow<'_> {
    pub(super) fn tabs(&self) -> usize {
        self.rows
            .iter()
            .filter(|row| matches!(row, Row::Item(_)))
            .count()
    }

    pub(super) fn grouped(&self) -> bool {
        self.heads() > 0
    }

    pub(super) fn heads(&self) -> usize {
        self.rows
            .iter()
            .filter(|row| matches!(row, Row::Head(..)))
            .count()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Light {
    pub tint: Hsla,
    pub urgent: bool,
    pub busy: bool,
}

pub(super) fn rollup(lights: &[Light]) -> Option<Light> {
    lights
        .iter()
        .find(|light| light.urgent)
        .or(lights.first())
        .copied()
}

pub(super) fn group_of(found: Option<(usize, &Worktree)>) -> usize {
    match found {
        Some((at, worktree)) if !worktree.hidden => at,
        _ => 0,
    }
}

fn made_by(session: &Session, worktree: &Worktree) -> bool {
    worktree.maker.as_ref().is_some_and(|maker| {
        let conversation = session.conversation.as_ref().map(|talk| &talk.id);
        session.selector == maker.session
            || conversation.is_some() && conversation == maker.conversation.as_ref()
    })
}

pub(super) fn rows<T>(
    worktrees: &[Worktree],
    items: Vec<T>,
    at: impl Fn(&T) -> usize,
    made: impl Fn(&T, &Worktree) -> bool,
    unfolded: bool,
) -> Vec<Row<T>> {
    let mut groups: Vec<Vec<T>> = (0..worktrees.len().max(1)).map(|_| Vec::new()).collect();
    for item in items {
        let index = at(&item).min(groups.len() - 1);
        groups[index].push(item);
    }
    let mut quiet: Vec<usize> = (1..worktrees.len())
        .filter(|&index| {
            let worktree = &worktrees[index];
            worktree.temporary && !worktree.hidden && groups[index].is_empty()
        })
        .collect();
    let skipped: Vec<bool> = (0..groups.len())
        .map(|index| index > 0 && (worktrees[index].hidden || quiet.contains(&index)))
        .collect();
    let linked = skipped.iter().skip(1).any(|skipped| !skipped);
    let mut rows = Vec::new();
    for (index, items) in groups.into_iter().enumerate() {
        if skipped[index] {
            continue;
        }
        if index > 0 || linked {
            rows.push(Row::Head(index, items.is_empty()));
        }
        for item in items {
            let (own, rest) = quiet
                .into_iter()
                .partition(|&index| made(&item, &worktrees[index]));
            quiet = rest;
            rows.push(Row::Item(item));
            rows.extend(Vec::into_iter(own).map(Row::Made));
        }
    }
    if !quiet.is_empty() {
        rows.push(Row::Fold(quiet.clone(), unfolded));
        if unfolded {
            rows.extend(quiet.into_iter().map(Row::Loose));
        }
    }
    rows
}

/// Whether a coding agent is in front in `session`, or was when it stopped.
fn runs_agent(session: &Session, detection: &Detection) -> bool {
    match session.state {
        State::Live => detection.agent(front_program(session)),
        _ => detection.agent(&session.program) || session.conversation.is_some(),
    }
}

pub(super) fn place(space: &Space, cwd: &Path) -> String {
    let base = space
        .worktrees
        .iter()
        .skip(1)
        .filter(|worktree| {
            cwd.starts_with(&worktree.path) && !space.path.starts_with(&worktree.path)
        })
        .max_by_key(|worktree| worktree.path.components().count())
        .map_or(space.path.as_path(), |worktree| worktree.path.as_path());
    match cwd.strip_prefix(base) {
        Ok(rest) => rest.display().to_string(),
        Err(_) => paths::tilde(cwd),
    }
}

pub(super) fn has_new(space: &Space) -> bool {
    space
        .worktrees
        .iter()
        .any(|worktree| worktree.new && !worktree.hidden && !worktree.temporary)
}

pub(crate) fn hidden_count(space: &Space) -> usize {
    space
        .worktrees
        .iter()
        .filter(|worktree| worktree.hidden)
        .count()
}

impl Shell {
    pub(super) fn sidebar_model<'a>(
        &'a self,
        layout: SidebarLayout,
        cx: &App,
    ) -> Vec<SpaceRow<'a>> {
        let focused = self.current_space().map(|space| space.path.clone());
        let dragging = self.space_drag(cx).map(|drag| drag.source.clone());
        let shown = self.shown_panes();
        let names: Vec<&str> = self
            .snapshot
            .spaces
            .iter()
            .map(|space| space.name.as_str())
            .collect();
        let letters = super::initials(&names);
        self.snapshot
            .spaces
            .iter()
            .enumerate()
            .filter(|(_, space)| {
                Some(&space.path) == focused.as_ref()
                    || !self.settings.flag("sidebar.hide_empty")
                    || space
                        .sessions
                        .iter()
                        .any(|session| session.state != State::Ended)
            })
            .map(|(index, space)| {
                let selected = Some(&space.path) == focused.as_ref();
                let open = if selected {
                    !self.folded.contains(&space.path)
                } else {
                    self.unfolded.contains(&space.path)
                };
                let open = open && dragging.as_ref() != Some(&space.path);
                let drawn = open || layout != SidebarLayout::Tree;
                let rows = drawn.then(|| {
                    let tabs = self
                        .space_sessions(space, cx)
                        .into_iter()
                        .map(|(session, tab)| TabRow {
                            session,
                            tab,
                            shown: tab.is_some() && shown.contains(&session.selector),
                        })
                        .collect();
                    let at = |row: &TabRow| group_of(space.worktree_of(row.session));
                    rows(
                        &space.worktrees,
                        tabs,
                        at,
                        |row, worktree| made_by(row.session, worktree),
                        self.temporary_open.contains(&space.path),
                    )
                });
                SpaceRow {
                    index,
                    space,
                    open,
                    selected,
                    blank: self.blank(space),
                    letters: letters[index].clone(),
                    rows: rows.unwrap_or_default(),
                    lights: self.lights(space, cx),
                }
            })
            .collect()
    }

    fn blank(&self, space: &Space) -> bool {
        if space
            .worktrees
            .iter()
            .skip(1)
            .any(|worktree| !worktree.hidden)
        {
            return false;
        }
        let tabs = self.tabs_of(&space.path);
        let in_tab = |session: &Session| {
            tabs.iter().any(|&index| {
                self.tabs[index]
                    .panes()
                    .into_iter()
                    .any(|pane| pane == session.selector || pane == session.id)
            })
        };
        space
            .sessions
            .iter()
            .all(|session| session.state == State::Ended && !in_tab(session))
    }

    fn lights(&self, space: &Space, cx: &App) -> Vec<Light> {
        space
            .sessions
            .iter()
            .filter(|session| session.state != State::Ended)
            .map(|session| {
                let agent = self.agent(session, cx);
                let busy = agent.as_ref().is_some_and(Agent::working);
                let wants = agent
                    .filter(Agent::wants_you)
                    .and_then(|agent| agent.tint());
                match wants {
                    Some(tint) => Light {
                        tint,
                        urgent: true,
                        busy,
                    },
                    None => Light {
                        tint: state_tint(session.state),
                        urgent: false,
                        busy,
                    },
                }
            })
            .collect()
    }

    fn space_sessions<'a>(&self, space: &'a Space, cx: &App) -> Vec<(&'a Session, Option<usize>)> {
        let find = |selector: &str| {
            space
                .sessions
                .iter()
                .find(|s| s.selector == selector || s.id == selector)
        };
        let mut list: Vec<(&Session, Option<usize>)> = Vec::new();
        for (number, &index) in self.tabs_of(&space.path).iter().enumerate() {
            for pane in self.tabs[index].panes() {
                list.extend(find(pane).map(|session| (session, Some(number + 1))));
            }
        }
        for session in &space.sessions {
            let listed = list.iter().any(|(s, _)| s.selector == session.selector);
            if !listed && session.state != State::Ended {
                list.push((session, None));
            }
        }
        let hides = |key| self.settings.flag(key);
        let detection = Detection::of(&self.settings);
        let focused =
            |session: &Session| session.selector == self.focus || session.id == self.focus;
        list.retain(|(session, _)| {
            let active = self
                .agent(session, cx)
                .is_some_and(|agent| agent.working() || agent.wants_you());
            let busy = active
                || busy_with(
                    session.is_shell(),
                    &session.program,
                    session.foreground.as_deref(),
                )
                .is_some();
            let agent = active || runs_agent(session, &detection);
            focused(session)
                || !(hides("sidebar.hide_idle") && !busy || hides("sidebar.hide_plain") && !agent)
        });
        if self.settings.text("sidebar.sort") == "activity" {
            list.sort_by_key(|(session, _)| {
                std::cmp::Reverse(self.agent(session, cx).map_or(0, |agent| agent.rank()))
            });
        }
        list
    }
}

#[cfg(test)]
mod tests {
    use super::{Light, Row, group_of, has_new, hidden_count, place, rollup};
    use crate::desktop::workspace::{Space, Worktree};
    use gpui::hsla;
    use std::path::PathBuf;

    fn worktree(path: &str, hidden: bool) -> Worktree {
        Worktree {
            id: path.into(),
            path: path.into(),
            main: path == "/p",
            branch: Some("fix".into()),
            head: None,
            locked: false,
            prunable: false,
            hidden,
            new: false,
            name: None,
            temporary: false,
            maker: None,
            sessions: Vec::new(),
        }
    }

    fn temporary(path: &str) -> Worktree {
        Worktree {
            temporary: true,
            ..worktree(path, false)
        }
    }

    fn rows<T>(worktrees: &[Worktree], items: Vec<T>, at: impl Fn(&T) -> usize) -> Vec<Row<T>> {
        super::rows(worktrees, items, at, |_, _| false, false)
    }

    fn space(worktrees: Vec<Worktree>) -> Space {
        Space {
            name: "p".into(),
            icon: None,
            path: PathBuf::from("/p"),
            sessions: Vec::new(),
            worktrees,
            common: None,
        }
    }

    fn names<T>(laid: &[Row<(&str, T)>]) -> Vec<String> {
        laid.iter()
            .map(|row| match row {
                Row::Head(at, false) => format!("head {at}"),
                Row::Head(at, true) => format!("empty {at}"),
                Row::Item((name, _)) => (*name).to_owned(),
                Row::Made(at) => format!("made {at}"),
                Row::Fold(folded, open) => format!("fold {folded:?} {open}"),
                Row::Loose(at) => format!("loose {at}"),
            })
            .collect()
    }

    #[test]
    fn worktrees_group_their_sessions_and_mark_empty_heads() {
        let worktrees = vec![
            worktree("/p", false),
            worktree("/p-a", false),
            worktree("/p-b", true),
            worktree("/p-c", false),
        ];
        let items = vec![("a", 0), ("b", 3), ("c", 0), ("d", 3)];
        let laid = rows(&worktrees, items, |item| item.1);
        assert_eq!(
            names(&laid),
            ["head 0", "a", "c", "empty 1", "head 3", "b", "d"]
        );
        let laid = rows(&worktrees, vec![("b", 3)], |item| item.1);
        assert_eq!(
            names(&laid),
            ["empty 0", "empty 1", "head 3", "b"],
            "an empty main worktree keeps its head"
        );
    }

    #[test]
    fn temporary_worktrees_go_under_their_maker_or_fold_together() {
        let worktrees = vec![
            worktree("/p", false),
            temporary("/tmp/a"),
            worktree("/p-fix", false),
            temporary("/tmp/b"),
            temporary("/tmp/c"),
        ];
        let items = || vec![("x", 0), ("y", 0)];
        let made = |item: &(&str, usize), worktree: &Worktree| {
            item.0 == "x" && worktree.path.ends_with("b")
        };
        let laid = |open| names(&super::rows(&worktrees, items(), |item| item.1, made, open));
        let shown = ["head 0", "x", "made 3", "y", "empty 2"];
        assert_eq!(laid(false), [&shown[..], &["fold [1, 4] false"]].concat());
        assert_eq!(
            laid(true),
            [&shown[..], &["fold [1, 4] true", "loose 1", "loose 4"]].concat()
        );
    }

    #[test]
    fn a_temporary_worktree_with_a_tab_is_like_any_other() {
        let worktrees = vec![worktree("/p", false), temporary("/tmp/a")];
        let laid = rows(&worktrees, vec![("x", 1)], |item| item.1);
        assert_eq!(names(&laid), ["empty 0", "head 1", "x"]);
        let laid = rows(&worktrees, vec![("x", 0)], |item| item.1);
        assert_eq!(
            names(&laid),
            ["x", "fold [1] false"],
            "alone, a quiet one gives the space no heads"
        );
    }

    #[test]
    fn a_space_with_one_worktree_has_no_heads() {
        let one = [worktree("/p", false)];
        assert_eq!(
            rows(&one, vec![("a", 0), ("b", 0)], |item| item.1),
            [Row::Item(("a", 0)), Row::Item(("b", 0))]
        );
        assert!(
            rows(&one, Vec::<(&str, usize)>::new(), |item| item.1).is_empty(),
            "an empty space has no rows"
        );
        assert!(
            rows(&[], Vec::<(&str, usize)>::new(), |item| item.1).is_empty(),
            "a folder outside git is one implicit worktree"
        );
    }

    #[test]
    fn a_session_past_the_last_worktree_lands_in_the_main_group() {
        let one = [worktree("/p", false)];
        assert_eq!(
            rows(&one, vec![("a", 7)], |item| item.1),
            [Row::Item(("a", 7))]
        );
    }

    #[test]
    fn a_hidden_worktrees_sessions_show_in_the_main_group() {
        let (shown, hidden) = (worktree("/p-a", false), worktree("/p-b", true));
        assert_eq!(group_of(Some((2, &shown))), 2);
        assert_eq!(group_of(Some((2, &hidden))), 0);
        assert_eq!(group_of(None), 0);
        let worktrees = vec![worktree("/p", false), hidden.clone()];
        let at = group_of(Some((1, &hidden)));
        let laid = rows(&worktrees, vec![("a", at)], |item| item.1);
        assert_eq!(
            laid,
            [Row::Item(("a", 0))],
            "no header for a hidden worktree, nor for main when it is alone"
        );
        assert_eq!(hidden_count(&space(worktrees)), 1);
    }

    #[test]
    fn a_detached_worktree_groups_like_any_other() {
        let detached = Worktree {
            branch: None,
            head: Some("abc1234".into()),
            ..worktree("/p-d", false)
        };
        let worktrees = vec![worktree("/p", false), detached];
        let laid = rows(&worktrees, vec![("a", 1)], |item| item.1);
        assert_eq!(names(&laid), ["empty 0", "head 1", "a"]);
    }

    #[test]
    fn a_space_has_news_only_from_a_new_worktree_it_shows() {
        let new = |path: &str, hidden: bool| Worktree {
            new: true,
            ..worktree(path, hidden)
        };
        assert!(!has_new(&space(vec![
            worktree("/p", false),
            worktree("/p-a", false)
        ])));
        assert!(has_new(&space(vec![
            worktree("/p", false),
            new("/p-a", false)
        ])));
        assert!(!has_new(&space(vec![
            worktree("/p", false),
            new("/p-a", true)
        ])));
    }

    #[test]
    fn the_rollup_is_the_first_light_that_wants_you_else_the_first() {
        let calm = Light {
            tint: hsla(0.3, 0.5, 0.5, 1.),
            urgent: false,
            busy: false,
        };
        let other = Light {
            tint: hsla(0.6, 0.5, 0.5, 1.),
            urgent: false,
            busy: false,
        };
        let urgent = Light {
            tint: hsla(0.1, 0.9, 0.5, 1.),
            urgent: true,
            busy: false,
        };
        assert_eq!(rollup(&[]), None);
        assert_eq!(rollup(&[calm, other]), Some(calm));
        assert_eq!(rollup(&[calm, urgent, other]), Some(urgent));
    }

    #[test]
    fn a_session_shows_only_the_folder_inside_its_worktree() {
        let shown = space(vec![worktree("/p", false), worktree("/t/p-fix", false)]);
        let at = |path: &str| place(&shown, std::path::Path::new(path));
        assert_eq!(at("/p"), "", "nothing at the space's root");
        assert_eq!(at("/p/src"), "src");
        assert_eq!(at("/t/p-fix"), "", "nothing at a worktree's root");
        assert_eq!(at("/t/p-fix/src/deep"), "src/deep");
        assert_eq!(at("/elsewhere"), "/elsewhere");
    }
}
