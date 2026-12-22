//! Git actions from the Changes and History panels: what runs, the menus and
//! dialogs that start it, and the note that reports it.
use crate::desktop::{
    shell::{Dialog, Shell},
    ui::{
        components::{
            Changed, Input, InputState, key, label, modal_button, modal_note, modal_notice,
            modal_panel, switch, zpx,
        },
        theme::{
            icon, radius, size, space,
            token::{self, Tone},
        },
    },
};
use gpui::{
    AppContext, Context, Entity, InteractiveElement, IntoElement, KeyDownEvent, ParentElement,
    Pixels, Point, StatefulInteractiveElement, Styled, Subscription, Window, div,
    prelude::FluentBuilder,
};
use limora_git::{Badge, changes, commit, log::PAGE};
use std::{path::PathBuf, time::Duration};

const DIALOG_WIDTH: f32 = 460.;
const ERROR_SHOWN: Duration = Duration::from_secs(8);

/// A ⋯ menu entry; `None` asks before discarding everything.
type MoreItem = (&'static str, &'static str, String, bool, Option<GitOp>);

/// One git command the panels run, in the background.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum GitOp {
    Stage(Vec<PathBuf>),
    Unstage(Vec<PathBuf>),
    StageAll,
    UnstageAll,
    Discard {
        tracked: Vec<PathBuf>,
        new: Vec<PathBuf>,
    },
    DiscardAll,
    Ignore(PathBuf),
    Commit {
        message: String,
        all: bool,
        amend: bool,
    },
    Fetch,
    Pull,
    Push,
    Stash,
    StashPop,
    Checkout(String),
    Branch {
        name: String,
        id: String,
        switch: bool,
    },
    Tag {
        name: String,
        id: String,
    },
    Revert {
        id: String,
        merge: bool,
    },
    UndoLast,
    ResetTo(String),
}

impl GitOp {
    fn run(&self, dir: &std::path::Path) -> Result<(), limora_git::Error> {
        match self {
            Self::Stage(paths) => changes::stage(dir, paths),
            Self::Unstage(paths) => changes::unstage(dir, paths),
            Self::StageAll => changes::stage_all(dir),
            Self::UnstageAll => changes::unstage_all(dir),
            Self::Discard { tracked, new } => changes::discard_files(dir, tracked, new),
            Self::DiscardAll => changes::discard(dir, false),
            Self::Ignore(path) => changes::ignore(dir, path),
            Self::Commit {
                message,
                all,
                amend,
            } => changes::commit(dir, message, *all, *amend),
            Self::Fetch => changes::fetch(dir),
            Self::Pull => changes::pull(dir),
            Self::Push => changes::push(dir),
            Self::Stash => changes::stash(dir),
            Self::StashPop => changes::stash_pop(dir),
            Self::Checkout(id) => commit::checkout(dir, id),
            Self::Branch { name, id, switch } => commit::branch(dir, name, id, *switch),
            Self::Tag { name, id } => commit::tag(dir, name, id),
            Self::Revert { id, merge } => commit::revert(dir, id, *merge),
            Self::UndoLast => commit::undo_last(dir),
            Self::ResetTo(id) => commit::reset_to(dir, id),
        }
    }

    fn busy(&self) -> &'static str {
        match self {
            Self::Stage(_) | Self::StageAll => "Staging…",
            Self::Unstage(_) | Self::UnstageAll => "Unstaging…",
            Self::Discard { .. } | Self::DiscardAll => "Discarding…",
            Self::Ignore(_) => "Ignoring…",
            Self::Commit { .. } => "Committing…",
            Self::Fetch => "Fetching…",
            Self::Pull => "Pulling…",
            Self::Push => "Pushing…",
            Self::Stash => "Stashing…",
            Self::StashPop => "Restoring the stash…",
            Self::Checkout(_) => "Checking out…",
            Self::Branch { .. } => "Making the branch…",
            Self::Tag { .. } => "Tagging…",
            Self::Revert { .. } => "Reverting…",
            Self::UndoLast => "Undoing the commit…",
            Self::ResetTo(_) => "Resetting…",
        }
    }
}

/// What a right-click in the Changes or History list opened a menu on.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum MenuTarget {
    Change {
        path: PathBuf,
        staged: bool,
        badge: Badge,
    },
    Commit(Picked),
}

/// A commit from the History list, with what its menu needs.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Picked {
    pub id: String,
    pub summary: String,
    pub merge: bool,
    pub unpushed: bool,
    pub head: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct GitMenu {
    pub at: Point<Pixels>,
    pub target: MenuTarget,
    /// The commit's web host and page, for a commit with one.
    pub web: Option<(String, String)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NameKind {
    Branch,
    Tag,
}

/// A git dialog: confirm a command, or name a branch or tag.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum GitAsk {
    Confirm {
        op: GitOp,
        title: String,
        body: String,
        button: &'static str,
    },
    Name {
        kind: NameKind,
        commit: Picked,
    },
}

pub(crate) struct GitPanel {
    pub busy: Option<&'static str>,
    pub error: Option<String>,
    pub menu: Option<GitMenu>,
    pub message: Entity<InputState>,
    _message_changes: Subscription,
    pub amend: bool,
    /// How many commits History reads.
    pub limit: usize,
    pub loading_more: bool,
    /// History draws only the rows on screen; these are all of them.
    pub history: gpui::ListState,
    pub history_rows: std::cell::RefCell<Vec<super::history::HistoryRow>>,
    pub name: Entity<InputState>,
    _name_changes: Subscription,
    pub name_error: Option<String>,
    pub switch_to: bool,
}

impl GitPanel {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Shell>) -> Self {
        let message = cx.new(|cx| InputState::new("Commit message", window, cx));
        let message_changes =
            cx.subscribe_in(&message, window, |_, _, _: &Changed, _, cx| cx.notify());
        let name = cx.new(|cx| InputState::new("Name", window, cx));
        let name_changes =
            cx.subscribe_in(&name, window, |this: &mut Shell, _, _: &Changed, _, cx| {
                this.git_panel.name_error = None;
                cx.notify()
            });
        Self {
            busy: None,
            error: None,
            menu: None,
            message,
            _message_changes: message_changes,
            amend: false,
            limit: PAGE,
            loading_more: false,
            // Measured in full so the scrollbar spans every row.
            history: gpui::ListState::new(0, gpui::ListAlignment::Top, gpui::px(400.))
                .measure_all(),
            history_rows: Default::default(),
            name,
            _name_changes: name_changes,
            name_error: None,
            switch_to: true,
        }
    }
}

impl Shell {
    pub(crate) fn run_git(&mut self, op: GitOp, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dir) = self.cwd() else {
            return;
        };
        if self.git_panel.busy.is_some() {
            return;
        }
        let panel = &mut self.git_panel;
        panel.error = None;
        panel.busy = Some(op.busy());
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let job = op.clone();
            let done = cx
                .background_executor()
                .spawn(async move { job.run(&dir) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.git_panel.busy = None;
                match done {
                    Ok(()) => this.git_done(&op, window, cx),
                    Err(error) => this.git_failed(error.to_string(), cx),
                }
                this.read_soon(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn git_done(&mut self, op: &GitOp, window: &mut Window, cx: &mut Context<Self>) {
        if let GitOp::Commit { .. } = op {
            self.git_panel.amend = false;
            let message = self.git_panel.message.clone();
            message.update(cx, |input, cx| input.clear(cx));
            if message.read(cx).focused(window) {
                self.focus_pane(window, cx);
            }
        }
    }

    pub(crate) fn git_failed(&mut self, error: String, cx: &mut Context<Self>) {
        self.git_panel.error = Some(error.clone());
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(ERROR_SHOWN).await;
            let _ = this.update(cx, |this, cx| {
                if this.git_panel.error.as_ref() == Some(&error) {
                    this.git_panel.error = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The running command, or the last failure, under the list.
    pub(crate) fn git_note(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let panel = &self.git_panel;
        if let Some(busy) = panel.busy {
            return Some(
                div()
                    .mx(zpx(space::S12))
                    .mb(zpx(space::S8))
                    .px(zpx(space::S10))
                    .py(zpx(space::S8))
                    .flex()
                    .items_center()
                    .gap(zpx(space::S8))
                    .rounded(zpx(radius::MD))
                    .bg(token::raised())
                    .text_size(zpx(size::META))
                    .text_color(token::text_secondary())
                    .child(self.spinners.get(
                        key("git-busy", 0),
                        (size::ICON_SMALL, token::text_muted()),
                        cx,
                    ))
                    .child(busy)
                    .into_any_element(),
            );
        }
        let error = panel.error.clone()?;
        Some(
            div()
                .id("git-error")
                .mx(zpx(space::S12))
                .mb(zpx(space::S8))
                .cursor_pointer()
                .child(modal_notice(icon::BRANCH, error).text_size(zpx(size::META)))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.git_panel.error = None;
                    cx.notify();
                }))
                .into_any_element(),
        )
    }

    /// Pull and push, with their counts, while the branch is behind or ahead.
    pub(crate) fn sync_buttons(&self, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let Some(summary) = self.snapshot.cwd_git.as_ref() else {
            return Vec::new();
        };
        let mut buttons = Vec::new();
        for (id, glyph_path, count, op, hint) in [
            (
                "git-pull",
                icon::ARROW_DOWN,
                summary.behind,
                GitOp::Pull,
                "Pull",
            ),
            (
                "git-push",
                icon::ARROW_UP,
                summary.ahead,
                GitOp::Push,
                "Push",
            ),
        ] {
            if count == 0 {
                continue;
            }
            let pill = div()
                .id(id)
                .flex_none()
                .h(zpx(24.))
                .mr(zpx(space::S4))
                .px(zpx(space::S8))
                .flex()
                .items_center()
                .gap(zpx(space::S2))
                .rounded(zpx(radius::SM))
                .font_family(crate::desktop::ui::theme::MONO)
                .text_size(zpx(size::LABEL - 0.5))
                .bg(Tone::Accent.tint())
                .text_color(Tone::Accent.solid())
                .cursor_pointer()
                .hover(|pill| pill.bg(Tone::Accent.tint_strong()))
                .child(crate::desktop::ui::components::glyph(
                    glyph_path,
                    size::ICON_SMALL - 2.,
                    Tone::Accent.solid(),
                ))
                .child(count.to_string())
                .on_click(
                    cx.listener(move |this, _, window, cx| this.run_git(op.clone(), window, cx)),
                );
            buttons.push(crate::desktop::ui::components::tip(pill, hint).into_any_element());
        }
        buttons
    }

    /// The repository's commands, at the top of the panel's ⋯ menu.
    pub(crate) fn git_more_items(&self, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        use crate::desktop::ui::components::{menu_item, menu_separator};
        let git = &self.snapshot.git;
        let Some(summary) = self.snapshot.cwd_git.as_ref().filter(|_| git.repository) else {
            return Vec::new();
        };
        let behind = if summary.behind > 0 {
            format!("Pull ({})", summary.behind)
        } else {
            "Pull".to_owned()
        };
        let ahead = if summary.ahead > 0 {
            format!("Push ({})", summary.ahead)
        } else {
            "Push".to_owned()
        };
        let discard_all = GitAsk::Confirm {
            op: GitOp::DiscardAll,
            title: "Discard every change?".into(),
            body: "Staged and unstaged changes are lost for good, and new files are deleted."
                .into(),
            button: "Discard all",
        };
        let mut groups: Vec<Vec<MoreItem>> = vec![
            vec![
                (
                    "git-more-fetch",
                    icon::REFRESH,
                    "Fetch".into(),
                    false,
                    Some(GitOp::Fetch),
                ),
                (
                    "git-more-pull",
                    icon::ARROW_DOWN,
                    behind,
                    false,
                    Some(GitOp::Pull),
                ),
                (
                    "git-more-push",
                    icon::ARROW_UP,
                    ahead,
                    false,
                    Some(GitOp::Push),
                ),
            ],
            Vec::new(),
        ];
        if git.changed > 0 {
            groups[1].push((
                "git-more-stash",
                icon::STASH,
                "Stash changes".into(),
                false,
                Some(GitOp::Stash),
            ));
        }
        if summary.stashes > 0 {
            groups[1].push((
                "git-more-pop",
                icon::STASH,
                format!("Restore stash ({})", summary.stashes),
                false,
                Some(GitOp::StashPop),
            ));
        }
        if !git.unstaged_changes().is_empty() {
            groups[1].push((
                "git-more-stage",
                icon::PLUS,
                "Stage all".into(),
                false,
                Some(GitOp::StageAll),
            ));
        }
        if git.staged > 0 {
            groups[1].push((
                "git-more-unstage",
                icon::MINIMIZE,
                "Unstage all".into(),
                false,
                Some(GitOp::UnstageAll),
            ));
        }
        if git.changed > 0 {
            groups[1].push((
                "git-more-discard",
                icon::UNDO,
                "Discard all changes…".into(),
                true,
                None,
            ));
        }
        let mut items = Vec::new();
        for group in groups.into_iter().filter(|group| !group.is_empty()) {
            for (id, glyph_path, text, danger, op) in group {
                let ask = discard_all.clone();
                items.push(
                    menu_item(id, glyph_path, text, danger)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.files_menu = false;
                            match &op {
                                Some(op) => this.run_git(op.clone(), window, cx),
                                None => this.ask_git(ask.clone(), window, cx),
                            }
                            cx.notify();
                        }))
                        .into_any_element(),
                );
            }
            items.push(menu_separator().into_any_element());
        }
        items
    }

    pub(crate) fn open_git_menu(
        &mut self,
        target: MenuTarget,
        at: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.close_menus();
        let web = match (&target, self.cwd()) {
            (MenuTarget::Commit(picked), Some(cwd)) => super::changes::web_page(&cwd, &picked.id),
            _ => None,
        };
        self.git_panel.menu = Some(GitMenu { at, target, web });
        cx.notify();
    }

    pub(crate) fn ask_git(&mut self, ask: GitAsk, window: &mut Window, cx: &mut Context<Self>) {
        if let GitAsk::Name { .. } = &ask {
            let name = self.git_panel.name.clone();
            name.update(cx, |input, cx| input.clear(cx));
            self.git_panel.name_error = None;
            self.git_panel.switch_to = true;
            self.show_dialog(Dialog::Git(ask), window, cx);
            InputState::focus(&name, window, cx);
        } else {
            self.show_dialog(Dialog::Git(ask), window, cx);
        }
    }

    pub(crate) fn git_dialog(&self, ask: &GitAsk, cx: &mut Context<Self>) -> impl IntoElement {
        match ask {
            GitAsk::Confirm {
                title,
                body,
                button,
                ..
            } => self.git_confirm(title, body, button, cx).into_any_element(),
            GitAsk::Name { kind, commit } => self.git_name(*kind, commit, cx).into_any_element(),
        }
    }

    fn git_confirm(
        &self,
        title: &str,
        body: &str,
        button: &'static str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        modal_panel("git-confirm", DIALOG_WIDTH)
            .track_focus(&self.dialog_focus)
            .on_key_down(cx.listener(Self::git_confirm_key))
            .child(self.dialog_header(title.to_owned(), cx))
            .child(modal_note(body.to_owned()).whitespace_normal())
            .child(
                div()
                    .mt(zpx(space::S4))
                    .flex()
                    .justify_end()
                    .gap(zpx(space::S8))
                    .child(
                        modal_button("git-cancel", "Cancel", None).on_click(
                            cx.listener(|this, _, window, cx| this.close_dialog(window, cx)),
                        ),
                    )
                    .child(
                        modal_button("git-confirm-run", button, Some(Tone::Danger)).on_click(
                            cx.listener(|this, _, window, cx| this.confirm_git(window, cx)),
                        ),
                    ),
            )
    }

    fn confirm_git(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Dialog::Git(GitAsk::Confirm { op, .. })) = self.dialog.clone() {
            self.close_dialog(window, cx);
            self.run_git(op, window, cx);
        }
    }

    fn git_confirm_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event.keystroke.key.as_str() {
            "escape" => self.close_dialog(window, cx),
            "enter" => self.confirm_git(window, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    fn git_name(
        &self,
        kind: NameKind,
        commit: &Picked,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let panel = &self.git_panel;
        let (title, button) = match kind {
            NameKind::Branch => ("New branch", "Create branch"),
            NameKind::Tag => ("New tag", "Create tag"),
        };
        let short = &commit.id[..commit.id.len().min(7)];
        let switch_to = panel.switch_to;
        let shell = cx.entity().downgrade();
        modal_panel("git-name", DIALOG_WIDTH)
            .track_focus(&self.dialog_focus)
            .on_key_down(cx.listener(Self::git_name_key))
            .child(self.dialog_header(title, cx))
            .child(modal_note(format!("At {short}: {}", commit.summary)).truncate())
            .child(label("NAME").mt(zpx(space::S4)))
            .child(
                Input::new(&panel.name)
                    .mono()
                    .invalid(panel.name_error.is_some())
                    .on_key_down(cx.listener(Self::git_name_key)),
            )
            .children(
                panel
                    .name_error
                    .clone()
                    .map(|error| modal_notice(icon::BRANCH, error)),
            )
            .when(kind == NameKind::Branch, |dialog| {
                dialog.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(zpx(space::S10))
                        .text_size(zpx(size::SMALL))
                        .child(switch("git-name-switch", switch_to, move |_, _, cx| {
                            let _ = shell.update(cx, |this, cx| {
                                this.git_panel.switch_to = !this.git_panel.switch_to;
                                cx.notify();
                            });
                        }))
                        .child("Switch to it"),
                )
            })
            .child(
                div()
                    .mt(zpx(space::S4))
                    .flex()
                    .justify_end()
                    .gap(zpx(space::S8))
                    .child(
                        modal_button("git-name-cancel", "Cancel", None).on_click(
                            cx.listener(|this, _, window, cx| this.close_dialog(window, cx)),
                        ),
                    )
                    .child(
                        modal_button("git-name-run", button, Some(Tone::Accent)).on_click(
                            cx.listener(|this, _, window, cx| this.submit_git_name(window, cx)),
                        ),
                    ),
            )
    }

    fn git_name_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event.keystroke.key.as_str() {
            "escape" => self.close_dialog(window, cx),
            "enter" => self.submit_git_name(window, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    fn submit_git_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Dialog::Git(GitAsk::Name { kind, commit })) = self.dialog.clone() else {
            return;
        };
        let name = self.git_panel.name.read(cx).text().trim().to_owned();
        let checked = match kind {
            NameKind::Branch => limora_git::worktree::check_branch(&name),
            NameKind::Tag if name.is_empty() => Err("Name the tag".to_owned()),
            NameKind::Tag => Ok(()),
        };
        if let Err(error) = checked {
            self.git_panel.name_error = Some(error);
            cx.notify();
            return;
        }
        let op = match kind {
            NameKind::Branch => GitOp::Branch {
                name,
                id: commit.id,
                switch: self.git_panel.switch_to,
            },
            NameKind::Tag => GitOp::Tag {
                name,
                id: commit.id,
            },
        };
        self.close_dialog(window, cx);
        self.run_git(op, window, cx);
    }
}
