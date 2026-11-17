use super::{super::Dialog, super::Shell, confirm, muted, notice, path_row, switch_row};
use crate::{
    core::worker::protocol::{self, Request},
    desktop::{
        components::{meta, modal_button, modal_panel, zpx},
        spaces,
        theme::{icon, space, token::Tone},
        workspace::State,
    },
};
use gpui::{
    AnyElement, App, ClickEvent, Context, InteractiveElement, IntoElement, KeyDownEvent,
    ParentElement, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
};
use limora_git::worktree::{self, Check};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const WIDTH: f32 = 480.;
const ENDING: Duration = Duration::from_secs(3);

pub(in crate::desktop::shell) struct Removal {
    space: PathBuf,
    worktree: PathBuf,
    name: String,
    check: Option<Check>,
    discard: bool,
    delete_branch: bool,
    busy: bool,
    error: Option<String>,
}

impl Removal {
    fn ready(&self) -> bool {
        !self.busy
            && self
                .check
                .as_ref()
                .is_some_and(|check| check.blocked(self.discard).is_none())
    }
}

impl Shell {
    pub(in crate::desktop::shell) fn show_remove_worktree(
        &mut self,
        space: PathBuf,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = self
            .snapshot
            .spaces
            .iter()
            .filter(|shown| shown.path == space)
            .flat_map(|shown| &shown.worktrees)
            .find(|shown| shown.path == path)
            .map_or_else(
                || crate::desktop::workspace::folder_name(&path),
                |w| w.label(),
            );
        self.worktree_menu = None;
        self.worktree_removal = Some(Removal {
            space: space.clone(),
            worktree: path.clone(),
            name,
            check: None,
            discard: false,
            delete_branch: false,
            busy: false,
            error: None,
        });
        self.show_dialog(Dialog::RemoveWorktree, window, cx);
        self.recheck_worktree(space, path, cx);
    }

    fn recheck_worktree(&mut self, space: PathBuf, path: PathBuf, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let (repo, target) = (space.clone(), path.clone());
            let check = cx
                .background_executor()
                .spawn(async move { worktree::check(&repo, &target) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Some(removal) = this
                    .worktree_removal
                    .as_mut()
                    .filter(|r| r.worktree == path && r.space == space)
                {
                    removal.check = Some(check);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn worktree_sessions(&self, space: &Path, path: &Path) -> (Vec<String>, Vec<String>) {
        let Some(shown) = self.snapshot.spaces.iter().find(|s| s.path == space) else {
            return Default::default();
        };
        let all: Vec<String> = shown
            .worktrees
            .iter()
            .filter(|w| w.path == path)
            .flat_map(|w| w.sessions.clone())
            .collect();
        let live = shown
            .sessions
            .iter()
            .filter(|s| s.state == State::Live && all.contains(&s.selector))
            .map(|s| s.selector.clone())
            .collect();
        (all, live)
    }

    pub(in crate::desktop::shell) fn remove_worktree_dialog(
        &self,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let Some(removal) = &self.worktree_removal else {
            return div().into_any_element();
        };
        let (_, live) = self.worktree_sessions(&removal.space, &removal.worktree);
        let check = removal.check.as_ref();
        let branch = check.and_then(|check| check.branch.clone());
        let changed = check.map_or(0, |check| check.changed);
        let stop = check.and_then(|check| check.blocked(true));
        let stopped = stop.is_some();
        let kept = match &branch {
            Some(branch) => format!(
                "Its folder is deleted. Commits stay in the repository, and so does {branch} unless you delete it below."
            ),
            None => "Its folder is deleted. Commits stay in the repository.".into(),
        };
        let pressed = if removal.busy {
            "Removing…"
        } else {
            "Remove worktree"
        };
        modal_panel("remove-worktree", WIDTH)
            .track_focus(&self.dialog_focus)
            .on_key_down(cx.listener(Self::remove_worktree_key))
            .child(self.dialog_header(format!("Remove “{}”?", removal.name), cx))
            .child(path_row(&removal.worktree))
            .child(muted(kept))
            .when(check.is_none(), |dialog| {
                dialog.child(meta("Looking for uncommitted changes…"))
            })
            .children(stop.map(|why| notice(icon::BRANCH, why)))
            .when(changed > 0 && !stopped, |dialog| {
                dialog.children(self.discard_rows(removal, changed, cx))
            })
            .when(!live.is_empty(), |dialog| {
                let sessions = if live.len() == 1 {
                    "session"
                } else {
                    "sessions"
                };
                dialog.child(notice(
                    icon::TERMINAL,
                    format!("{} running {sessions} in it will be ended.", live.len()),
                ))
            })
            .children(branch.map(|branch| {
                switch_row(
                    "worktree-delete-branch",
                    format!("Also delete branch {branch}"),
                    Some("Only when it is merged; git keeps it otherwise."),
                    removal.delete_branch,
                    flip(cx, |removal| &mut removal.delete_branch),
                )
            }))
            .children(
                removal
                    .error
                    .clone()
                    .map(|error| notice(icon::BRANCH, error)),
            )
            .child(
                div()
                    .mt(zpx(space::S4))
                    .flex()
                    .justify_end()
                    .gap(zpx(space::S8))
                    .child(
                        modal_button("worktree-remove-cancel", "Cancel", None).on_click(
                            cx.listener(|this, _, window, cx| this.close_dialog(window, cx)),
                        ),
                    )
                    .child(confirm(
                        "worktree-remove-confirm",
                        pressed,
                        Tone::Danger,
                        removal.ready(),
                        cx.listener(|this, _, window, cx| this.remove_worktree(window, cx)),
                    )),
            )
            .into_any_element()
    }

    fn discard_rows(
        &self,
        removal: &Removal,
        changed: usize,
        cx: &mut Context<Self>,
    ) -> [AnyElement; 2] {
        let files = if changed == 1 { "file" } else { "files" };
        [
            notice(
                icon::PENCIL,
                format!("{changed} changed {files} not committed. Removing loses them."),
            )
            .into_any_element(),
            switch_row(
                "worktree-discard",
                "Discard the changes and remove it",
                None,
                removal.discard,
                flip(cx, |removal| &mut removal.discard),
            )
            .into_any_element(),
        ]
    }

    fn remove_worktree_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event.keystroke.key.as_str() {
            "escape" => self.close_dialog(window, cx),
            "enter" => self.remove_worktree(window, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    fn remove_worktree(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(removal) = self.worktree_removal.as_ref().filter(|r| r.ready()) else {
            return;
        };
        let (space, path) = (removal.space.clone(), removal.worktree.clone());
        let (discard, delete) = (removal.discard, removal.delete_branch);
        let (all, live) = self.worktree_sessions(&space, &path);
        if let Some(removal) = self.worktree_removal.as_mut() {
            removal.busy = true;
            removal.error = None;
        }
        let root = self.root.clone();
        let (repo, target) = (space.clone(), path.clone());
        cx.spawn_in(window, async move |this, cx| {
            let done = cx
                .background_executor()
                .spawn(async move { take_down(&root, &repo, &target, &live, discard, delete) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| match done {
                Ok(notes) => {
                    this.worktree_removal = None;
                    if this.dialog == Some(Dialog::RemoveWorktree) {
                        this.close_dialog(window, cx);
                    }
                    this.drop_worktree_tabs(&space, &all, window, cx);
                    if !notes.is_empty() {
                        this.error = Some(notes.join("\n"));
                    }
                    this.refresh(cx);
                }
                Err(why) => {
                    if let Some(removal) = this.worktree_removal.as_mut() {
                        removal.busy = false;
                        removal.error = Some(why);
                        removal.check = None;
                    }
                    this.recheck_worktree(space, path, cx);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn drop_worktree_tabs(
        &mut self,
        space: &Path,
        sessions: &[String],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let focused = sessions.contains(&self.focus);
        for selector in sessions {
            self.forget(selector);
        }
        self.closed.extend(sessions.iter().cloned());
        if focused {
            self.enter_space(space.to_path_buf(), window, cx);
        }
    }
}

fn flip(
    cx: &mut Context<Shell>,
    field: fn(&mut Removal) -> &mut bool,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    cx.listener(move |this, _, _, cx| {
        if let Some(removal) = this.worktree_removal.as_mut() {
            let on = field(removal);
            *on = !*on;
            cx.notify();
        }
    })
}

fn take_down(
    root: &Path,
    repo: &Path,
    path: &Path,
    live: &[String],
    discard: bool,
    delete: bool,
) -> Result<Vec<String>, String> {
    let mut check = worktree::check(repo, path);
    if let Some(why) = check.blocked(discard) {
        return Err(why);
    }
    let mut notes = Vec::new();
    if !live.is_empty() {
        for selector in live {
            if let Err(error) = protocol::request(&root.join(selector), Request::Terminate) {
                notes.push(format!("Ending a session failed: {error:#}"));
            }
        }
        if !all_ended(root, live) {
            notes.push("A session was still ending when the worktree went".into());
        }
        check = worktree::check(repo, path);
        if let Some(why) = check.blocked(discard) {
            return Err(format!(
                "{why} once its sessions ended, so the worktree was kept"
            ));
        }
    }
    let removed = worktree::remove(&check, path, discard).map_err(|error| error.to_string())?;
    if delete
        && let Some(branch) = &removed.branch
        && let Err(error) = worktree::delete_branch(repo, branch)
    {
        notes.push(format!("Branch {branch} kept: {error}"));
    }
    if removed.leftover {
        notes.push(format!("Some files are left in {}", path.display()));
    } else if let Err(error) = spaces::change_space(root, repo, |saved| saved.removed(path)) {
        notes.push(format!("Worktree removed but not saved: {error:#}"));
    }
    Ok(notes)
}

fn all_ended(root: &Path, live: &[String]) -> bool {
    let deadline = Instant::now() + ENDING;
    loop {
        let running = live
            .iter()
            .any(|selector| protocol::request(&root.join(selector), Request::Status).is_ok());
        if !running {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}
