use super::{
    super::{Dialog, Shell, agent_picker::agent_chip},
    confirm, muted, notice, path_row,
};
use crate::desktop::{
    agent_launch::Launcher,
    components::{
        Changed, Input, InputState, glyph, label, list_row, meta, modal_button, modal_panel, zpx,
    },
    paths, settings_catalog, spaces,
    theme::{
        icon, size, space,
        token::{self, Tone},
    },
    workspace,
};
use gpui::{
    AnyElement, AppContext, Context, Entity, InteractiveElement, IntoElement, KeyDownEvent,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div,
    prelude::FluentBuilder,
};
use limora_git::worktree::{self, Branches};
use std::{cell::RefCell, path::PathBuf};

const WIDTH: f32 = 540.;
const SUGGESTED: usize = 6;
const FOLDER_KEY: &str = "worktrees.folder";

type FolderKey = (PathBuf, String, String);

pub(in crate::desktop::shell) struct Draft {
    space: PathBuf,
    project: String,
    branch: Entity<InputState>,
    base: Entity<InputState>,
    branches: Option<Branches>,
    start: Option<Start>,
    folder: RefCell<Option<(FolderKey, PathBuf)>>,
    busy: bool,
    error: Option<String>,
    _changes: [Subscription; 2],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Start {
    Shell,
    Agent(&'static Launcher),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Verdict {
    Ready(String),
    Waiting(String),
    Wrong(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Plan {
    branch: String,
    base: String,
    folder: PathBuf,
    existing: bool,
    verdict: Verdict,
}

fn plan(
    folder: PathBuf,
    branch: &str,
    base: &str,
    branches: Option<&Branches>,
    checked_out: &[(String, PathBuf)],
) -> Plan {
    let (branch, base) = (branch.trim().to_owned(), base.trim().to_owned());
    let local = branches.is_some_and(|known| known.has_local(&branch));
    let remote = branches.and_then(|known| known.remote_for(&branch));
    let existing = local || remote.is_some();
    let used = checked_out.iter().find(|(name, _)| *name == branch);
    let verdict = if branches.is_none() {
        Verdict::Waiting("Reading branches…".into())
    } else if branch.is_empty() {
        Verdict::Waiting("A new branch, or one that already exists.".into())
    } else if let Err(why) = worktree::check_branch(&branch) {
        Verdict::Wrong(why)
    } else if let Some((_, path)) = used {
        Verdict::Wrong(format!("Already checked out in {}", paths::tilde(path)))
    } else if let Some(remote) = remote {
        Verdict::Ready(format!(
            "The branch is on {remote}, so it is checked out tracking it."
        ))
    } else if existing {
        Verdict::Ready("The branch exists, so it is checked out as it is.".into())
    } else if base.is_empty() {
        Verdict::Wrong("Pick a branch to start from".into())
    } else {
        Verdict::Ready(format!("A new branch, starting from {base}."))
    };
    Plan {
        branch,
        base,
        folder,
        existing,
        verdict,
    }
}

fn suggestions<'a>(branches: &'a Branches, text: &str) -> Vec<&'a str> {
    let text = text.trim().to_lowercase();
    if branches.all().any(|name| name.to_lowercase() == text) {
        return Vec::new();
    }
    branches
        .all()
        .filter(|name| name.to_lowercase().contains(&text))
        .take(SUGGESTED)
        .collect()
}

impl Shell {
    pub(in crate::desktop::shell) fn show_new_worktree(
        &mut self,
        space: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let branch = cx.new(|cx| InputState::new("feature/name", window, cx));
        let base = cx.new(|cx| InputState::new("Branch to start from", window, cx));
        let changes = [&branch, &base]
            .map(|input| cx.subscribe_in(input, window, |_, _, _: &Changed, _, cx| cx.notify()));
        self.worktree_draft = Some(Draft {
            space: space.clone(),
            project: workspace::folder_name(&space),
            branch: branch.clone(),
            base,
            branches: None,
            start: None,
            folder: RefCell::default(),
            busy: false,
            error: None,
            _changes: changes,
        });
        self.show_dialog(Dialog::NewWorktree, window, cx);
        self.look_for_agents(cx);
        InputState::focus(&branch, window, cx);
        let dir = space.clone();
        cx.spawn_in(window, async move |this, cx| {
            let (project, branches) = cx
                .background_executor()
                .spawn(async move {
                    let main = worktree::main_checkout(&dir).unwrap_or_else(|| dir.clone());
                    (workspace::folder_name(&main), worktree::branches(&dir))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let Some(draft) = this.worktree_draft.as_mut().filter(|d| d.space == space) else {
                    return;
                };
                let branches = branches.unwrap_or_default();
                if let Some(start) = &branches.base {
                    draft.base.update(cx, |input, cx| input.set_text(start, cx));
                }
                draft.project = project;
                draft.branches = Some(branches);
                cx.notify();
            });
        })
        .detach();
    }

    fn worktree_plan(&self, cx: &Context<Self>) -> Option<Plan> {
        let draft = self.worktree_draft.as_ref()?;
        let checked_out: Vec<(String, PathBuf)> = self
            .snapshot
            .spaces
            .iter()
            .filter(|space| space.path == draft.space)
            .flat_map(|space| &space.worktrees)
            .filter_map(|w| Some((w.branch.clone()?, w.path.clone())))
            .collect();
        let root = paths::expand(self.settings.text(FOLDER_KEY).trim());
        let root = if root.is_absolute() {
            root
        } else {
            let default = settings_catalog::item(FOLDER_KEY).map(|item| item.default.value());
            paths::expand(
                default
                    .as_ref()
                    .and_then(|value| value.as_str())
                    .unwrap_or_default(),
            )
        };
        let branch = draft.branch.read(cx).text();
        let key = (root, draft.project.clone(), branch.trim().to_owned());
        let folder = {
            let mut cached = draft.folder.borrow_mut();
            match cached.as_ref() {
                Some((known, folder)) if *known == key => folder.clone(),
                _ => {
                    let folder = worktree::folder(&key.0, &key.1, &key.2);
                    *cached = Some((key, folder.clone()));
                    folder
                }
            }
        };
        Some(plan(
            folder,
            &branch,
            &draft.base.read(cx).text(),
            draft.branches.as_ref(),
            &checked_out,
        ))
    }

    pub(in crate::desktop::shell) fn new_worktree_dialog(
        &self,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (Some(draft), Some(plan)) = (self.worktree_draft.as_ref(), self.worktree_plan(cx))
        else {
            return div().into_any_element();
        };
        let space_name = self
            .snapshot
            .spaces
            .iter()
            .find(|space| space.path == draft.space)
            .map_or_else(|| draft.project.clone(), |space| space.name.clone());
        let wrong = matches!(plan.verdict, Verdict::Wrong(_));
        let ready = matches!(plan.verdict, Verdict::Ready(_)) && !draft.busy;
        let note = match &plan.verdict {
            Verdict::Ready(text) | Verdict::Waiting(text) => muted(text.clone()),
            Verdict::Wrong(text) => muted(text.clone()).text_color(Tone::Danger.solid()),
        };
        let rows = self.base_picks(draft, plan.existing, cx);
        let label_text = if draft.busy {
            "Creating…"
        } else {
            "Create worktree"
        };
        modal_panel("new-worktree", WIDTH)
            .track_focus(&self.dialog_focus)
            .on_key_down(cx.listener(Self::new_worktree_key))
            .child(self.dialog_header("New worktree", cx))
            .child(muted(format!(
                "Another checkout of {space_name}, on its own branch and in its own folder."
            )))
            .child(label("BRANCH").mt(zpx(space::S4)))
            .child(
                Input::new(&draft.branch)
                    .mono()
                    .invalid(wrong)
                    .on_key_down(cx.listener(Self::new_worktree_key)),
            )
            .child(note)
            .child(label("START FROM").mt(zpx(space::S4)))
            .child(
                Input::new(&draft.base)
                    .mono()
                    .when(plan.existing, |input| input.opacity(0.5))
                    .on_key_down(cx.listener(Self::new_worktree_key)),
            )
            .child(div().flex().flex_col().gap(zpx(space::S2)).children(rows))
            .child(label("FOLDER").mt(zpx(space::S4)))
            .child(path_row(&plan.folder))
            .child(label("START IN IT").mt(zpx(space::S4)))
            .child(self.start_chips(draft, cx))
            .children(draft.error.clone().map(|error| notice(icon::BRANCH, error)))
            .child(
                div()
                    .mt(zpx(space::S4))
                    .flex()
                    .justify_end()
                    .gap(zpx(space::S8))
                    .child(
                        modal_button("worktree-cancel", "Cancel", None).on_click(
                            cx.listener(|this, _, window, cx| this.close_dialog(window, cx)),
                        ),
                    )
                    .child(confirm(
                        "worktree-create",
                        label_text,
                        Tone::Accent,
                        ready,
                        cx.listener(|this, _, window, cx| this.create_worktree(window, cx)),
                    )),
            )
            .into_any_element()
    }

    fn chosen_start(&self, draft: &Draft) -> Start {
        draft
            .start
            .unwrap_or_else(|| self.preferred_agent().map_or(Start::Shell, Start::Agent))
    }

    fn start_chips(&self, draft: &Draft, cx: &mut Context<Self>) -> impl IntoElement {
        let chosen = self.chosen_start(draft);
        let pick = |start: Start| {
            cx.listener(move |this: &mut Self, _, _, cx| {
                if let Some(draft) = this.worktree_draft.as_mut() {
                    draft.start = Some(start);
                    cx.notify();
                }
            })
        };
        let shell = agent_chip("worktree-start-shell", None, chosen == Start::Shell)
            .on_click(pick(Start::Shell));
        let agents = self.agents_installed();
        let looking = agents.is_none();
        let chips = agents.unwrap_or_default().into_iter().map(|launcher| {
            let start = Start::Agent(launcher);
            agent_chip(
                format!("worktree-start-{}", launcher.program),
                Some(launcher),
                chosen == start,
            )
            .on_click(pick(start))
        });
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(zpx(space::S6))
            .child(shell)
            .children(chips)
            .when(looking, |row| row.child(meta("Looking for agents…")))
    }

    fn base_picks(&self, draft: &Draft, existing: bool, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let text = draft.base.read(cx).text();
        let picks: Vec<SharedString> = draft
            .branches
            .as_ref()
            .filter(|_| !existing)
            .map(|known| suggestions(known, &text))
            .unwrap_or_default()
            .into_iter()
            .map(|name| SharedString::from(name.to_owned()))
            .collect();
        picks
            .into_iter()
            .enumerate()
            .map(|(at, name)| {
                let picked = name.clone();
                list_row(("worktree-base-pick", at))
                    .mx_0()
                    .h(zpx(size::ROW - 4.))
                    .px(zpx(space::S8))
                    .gap(zpx(space::S8))
                    .child(glyph(icon::BRANCH, size::ICON_SMALL, token::text_muted()))
                    .child(meta(name).min_w_0().truncate())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some(draft) = &this.worktree_draft {
                            draft
                                .base
                                .update(cx, |input, cx| input.set_text(&picked, cx));
                            InputState::focus(&draft.branch, window, cx);
                        }
                    }))
                    .into_any_element()
            })
            .collect()
    }

    fn new_worktree_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event.keystroke.key.as_str() {
            "escape" => self.close_dialog(window, cx),
            "enter" => self.create_worktree(window, cx),
            "tab" => {
                let Some(draft) = &self.worktree_draft else {
                    return;
                };
                let next = if draft.branch.read(cx).focused(window) {
                    &draft.base
                } else {
                    &draft.branch
                };
                InputState::focus(next, window, cx);
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    fn create_worktree(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(plan) = self.worktree_plan(cx) else {
            return;
        };
        let start = self
            .worktree_draft
            .as_ref()
            .map_or(Start::Shell, |draft| self.chosen_start(draft));
        let Some(draft) = self.worktree_draft.as_mut() else {
            return;
        };
        if draft.busy || !matches!(plan.verdict, Verdict::Ready(_)) {
            return;
        }
        draft.busy = true;
        draft.error = None;
        let space = draft.space.clone();
        let root = self.root.clone();
        let dir = space.clone();
        cx.spawn_in(window, async move |this, cx| {
            let made = cx
                .background_executor()
                .spawn(async move {
                    let path = worktree::create(&dir, &plan.folder, &plan.branch, &plan.base)?;
                    let id = uuid::Uuid::new_v4().to_string();
                    let saved = spaces::change_space(&root, &dir, |saved| {
                        saved.created(path.clone(), id);
                    });
                    anyhow::Ok((path, saved.err()))
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| match made {
                Ok((path, unsaved)) => {
                    if let Some(error) = unsaved {
                        this.error = Some(format!("Worktree made but not saved: {error:#}"));
                    }
                    this.open_made_worktree(space, path, start, window, cx);
                }
                Err(error) => {
                    if let Some(draft) = this.worktree_draft.as_mut() {
                        draft.busy = false;
                        draft.error = Some(format!("{error:#}"));
                    }
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn open_made_worktree(
        &mut self,
        space: PathBuf,
        path: PathBuf,
        start: Start,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.worktree_draft = None;
        if self.dialog == Some(Dialog::NewWorktree) {
            self.close_dialog(window, cx);
        }
        self.space_path = Some(space);
        match start {
            Start::Shell => self.start_in(path, None, window, cx),
            Start::Agent(launcher) => self.start_agent(launcher, Some(path), None, window, cx),
        }
        self.refresh(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn known() -> Branches {
        Branches {
            local: vec!["main".into(), "fix/login".into()],
            remote: vec!["origin/main".into(), "origin/release".into()],
            base: Some("origin/main".into()),
        }
    }

    fn verdict(branch: &str, base: &str, branches: Option<&Branches>) -> Verdict {
        let used = [("main".to_owned(), PathBuf::from("/code/app"))];
        plan(PathBuf::from("/w/app/x"), branch, base, branches, &used).verdict
    }

    #[test]
    fn a_draft_is_ready_only_with_a_valid_free_branch_and_a_base_when_new() {
        let known = known();
        let ready = |text: &str| Verdict::Ready(text.into());
        assert!(matches!(verdict("x", "main", None), Verdict::Waiting(_)));
        assert!(matches!(
            verdict("  ", "main", Some(&known)),
            Verdict::Waiting(_)
        ));
        assert!(matches!(
            verdict("a..b", "main", Some(&known)),
            Verdict::Wrong(_)
        ));
        assert_eq!(
            verdict("main", "main", Some(&known)),
            Verdict::Wrong("Already checked out in /code/app".into())
        );
        assert_eq!(
            verdict("fix/login", "", Some(&known)),
            ready("The branch exists, so it is checked out as it is.")
        );
        assert_eq!(
            verdict("release", "", Some(&known)),
            ready("The branch is on origin/release, so it is checked out tracking it.")
        );
        assert!(matches!(
            verdict("feature/x", " ", Some(&known)),
            Verdict::Wrong(_)
        ));
        assert_eq!(
            verdict(" feature/x ", "origin/main", Some(&known)),
            ready("A new branch, starting from origin/main.")
        );
    }

    #[test]
    fn a_remote_only_branch_needs_no_base_and_a_new_one_does() {
        let known = known();
        let made = |branch: &str| plan(PathBuf::from("/w"), branch, "", Some(&known), &[]);
        assert!(made("release").existing);
        assert!(!made("feature/x").existing);
        assert_eq!(made(" feature/x ").branch, "feature/x");
    }

    #[test]
    fn base_suggestions_match_by_text_and_hide_on_an_exact_name() {
        let known = known();
        assert_eq!(suggestions(&known, "rel"), ["origin/release"]);
        assert_eq!(suggestions(&known, "MAIN"), Vec::<&str>::new());
        assert_eq!(suggestions(&known, "mai"), ["main", "origin/main"]);
        assert_eq!(suggestions(&known, "").len(), 4);
    }
}
