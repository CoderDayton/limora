//! The dialogs of the pull requests: merge one, close one, open one.
use super::{
    Target, checks_text,
    data::{self, Draft, Op, Pull, Repo},
};
use crate::desktop::{
    editor::CodeEditor,
    shell::{Dialog, Shell},
    ui::{
        components::{
            Input, InputState, label, modal_button, modal_note, modal_notice, modal_panel, pill,
            segmented, switch, zpx,
        },
        theme::{
            icon, size, space,
            token::{self, Tone},
        },
    },
    views::pull::compose::{framed, text_box, written},
};
use gpui::{
    AnyElement, AppContext, Context, Div, Entity, InteractiveElement, IntoElement, KeyDownEvent,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder,
};
use limora_git::pull::{self, Place};
use std::path::PathBuf;

const WIDTH: f32 = 480.;
const FORM_WIDTH: f32 = 680.;
const BODY_HEIGHT: f32 = 240.;

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum PullAsk {
    Merge(Box<(Target, Repo)>),
    Close(Box<Target>),
    Create,
}

/// A pull request being written. It keeps the folder it was started in.
pub(super) struct Form {
    cwd: PathBuf,
    place: Place,
    repo_id: String,
    title: Entity<InputState>,
    base: Entity<InputState>,
    body: Entity<CodeEditor>,
    draft: bool,
    sending: bool,
    error: Option<String>,
}

/// What a new pull request starts out called: its only commit, else its
/// branch, "fix/panel-width" as "Panel width".
fn first_title(branch: &str, ahead: &[String]) -> String {
    if let [only] = ahead {
        return only.clone();
    }
    let name = branch.rsplit('/').next().unwrap_or(branch);
    let words = name.replace(['-', '_'], " ");
    let mut letters = words.trim().chars();
    letters
        .next()
        .map(|first| first.to_uppercase().chain(letters).collect())
        .unwrap_or_default()
}

/// The repository's template, else the commits it brings, oldest first.
fn first_body(template: &str, ahead: &[String]) -> String {
    if !template.trim().is_empty() || ahead.len() < 2 {
        return template.to_owned();
    }
    let lines: Vec<String> = ahead.iter().rev().map(|line| format!("- {line}")).collect();
    lines.join("\n")
}

/// What to know before merging `pull`.
fn doubt(pull: &Pull) -> Option<String> {
    let checks = pull.checks;
    (checks.failed > 0 || checks.running > 0).then(|| format!("Checks: {}", checks_text(checks)))
}

fn buttons() -> Div {
    div()
        .mt(zpx(space::S4))
        .flex()
        .justify_end()
        .gap(zpx(space::S8))
}

fn option_row(control: impl IntoElement, text: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .items_center()
        .gap(zpx(space::S10))
        .text_size(zpx(size::SMALL))
        .child(control)
        .child(div().min_w_0().truncate().child(text.into()))
}

impl Shell {
    pub(crate) fn ask_merge(
        &mut self,
        target: Target,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(repo) = self.pulls.repo().cloned() {
            self.ask_pull(PullAsk::Merge(Box::new((target, repo))), window, cx);
        }
    }

    pub(crate) fn ask_pull(&mut self, ask: PullAsk, window: &mut Window, cx: &mut Context<Self>) {
        if let PullAsk::Merge(merge) = &ask {
            self.pulls.method = merge.1.methods.first().copied();
            self.pulls.delete_branch = false;
        }
        self.show_dialog(Dialog::Pull(ask), window, cx);
    }

    pub(super) fn ask_create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(cwd), Some(place), Some(repo)) = (
            self.cwd(),
            self.pulls.place().cloned(),
            self.pulls.repo().cloned(),
        ) else {
            return;
        };
        let ahead = &self.pulls.ahead;
        let title = first_title(place.branch.as_deref().unwrap_or_default(), ahead);
        let body = first_body(&repo.template, ahead);
        let input = |text: &str, hint, window: &mut Window, cx: &mut Context<Self>| {
            let state = cx.new(|cx| InputState::new(hint, window, cx));
            state.update(cx, |input, cx| input.set_text(text, cx));
            state
        };
        let title = input(&title, "Title", window, cx);
        let base = input(&repo.default_branch, "Branch", window, cx);
        self.pulls.form = Some(Form {
            cwd,
            place,
            repo_id: repo.id,
            title: title.clone(),
            base,
            body: text_box(&body, &self.settings, window, cx),
            draft: false,
            sending: false,
            error: None,
        });
        self.ask_pull(PullAsk::Create, window, cx);
        InputState::focus(&title, window, cx);
    }

    /// Push the branch, then open the pull request and show it.
    fn send_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let client = self.github.client.clone();
        let Some(form) = self.pulls.form.as_mut().filter(|form| !form.sending) else {
            return;
        };
        let title = form.title.read(cx).text().trim().to_owned();
        let base = form.base.read(cx).text().trim().to_owned();
        if title.is_empty() || base.is_empty() {
            form.error = Some("It needs a title and a branch to merge into".into());
            cx.notify();
            return;
        }
        let mut new = Draft {
            repo_id: form.repo_id.clone(),
            base,
            head: String::new(),
            title,
            body: written(&form.body, cx),
            draft: form.draft,
        };
        form.sending = true;
        form.error = None;
        cx.notify();
        let (cwd, owner) = (form.cwd.clone(), form.place.slug.owner.clone());
        let wanted = form.place.branch.clone();
        cx.spawn_in(window, async move |this, cx| {
            let dir = cwd.clone();
            let made = cx
                .background_executor()
                .spawn(async move {
                    // The branch in the dialog is the one to push, not one
                    // checked out since.
                    if pull::place(&dir).and_then(|place| place.branch) != wanted {
                        return Err("Another branch was checked out meanwhile".to_owned());
                    }
                    let (branch, from) = pull::publish(&dir).map_err(|e| e.to_string())?;
                    new.head = if from.eq_ignore_ascii_case(&owner) {
                        branch
                    } else {
                        format!("{from}:{branch}")
                    };
                    data::create(&client, &new).map_err(|e| e.to_string())
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.read_soon(cx);
                match made {
                    Ok(number) => {
                        this.pulls.form = None;
                        if this.dialog == Some(Dialog::Pull(PullAsk::Create)) {
                            this.close_dialog(window, cx);
                            if this.cwd() == Some(cwd) {
                                this.open_pull(number, window, cx);
                            }
                        }
                        this.refresh_pulls(true, cx);
                    }
                    Err(error) => {
                        if let Some(form) = &mut this.pulls.form {
                            form.sending = false;
                            form.error = Some(error);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn pull_dialog(&self, ask: &PullAsk, cx: &mut Context<Self>) -> AnyElement {
        match ask {
            PullAsk::Merge(merge) => self.merge_dialog(&merge.0, &merge.1, cx),
            PullAsk::Close(target) => self.close_pull_dialog(target, cx),
            PullAsk::Create => self.create_dialog(cx),
        }
    }

    fn pull_dialog_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.keystroke.key == "escape" {
            self.close_dialog(window, cx);
            cx.stop_propagation();
        }
    }

    fn cancel_button(&self, cx: &mut Context<Self>) -> impl IntoElement {
        modal_button("pull-cancel", "Cancel", None)
            .on_click(cx.listener(|this, _, window, cx| this.close_dialog(window, cx)))
    }

    fn merge_dialog(&self, target: &Target, repo: &Repo, cx: &mut Context<Self>) -> AnyElement {
        let pull = &target.pull;
        let method = self.pulls.method.or(repo.methods.first().copied());
        let gone = pull
            .head_ref
            .clone()
            .filter(|_| !pull.fork && !repo.deletes_branch);
        let delete = self.pulls.delete_branch && gone.is_some();
        let shell = cx.entity().downgrade();
        let op = match (repo.queue, method) {
            (true, _) => Some(Op::Enqueue),
            (false, Some(method)) => Some(Op::Merge {
                method,
                delete: gone.clone().filter(|_| delete),
            }),
            _ => None,
        };
        let button = if repo.queue { "Add to queue" } else { "Merge" };
        let target = target.clone();
        modal_panel("pull-merge", WIDTH)
            .track_focus(&self.dialog_focus)
            .on_key_down(cx.listener(Self::pull_dialog_key))
            .child(self.dialog_header(format!("Merge #{}?", pull.number), cx))
            .child(modal_note(format!("“{}” into {}", pull.title, pull.base)).whitespace_normal())
            .when(!repo.queue && repo.methods.len() > 1, |panel| {
                panel.child(
                    div()
                        .flex()
                        .child(segmented().children(repo.methods.iter().map(|&each| {
                            pill(each.label(), each.label(), method == Some(each)).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    this.pulls.method = Some(each);
                                    cx.notify();
                                }),
                            )
                        }))),
                )
            })
            .children(doubt(pull).map(|text| modal_notice(icon::CHECKS, text)))
            .when(gone.is_some() && !repo.queue, |panel| {
                panel.child(option_row(
                    switch("pull-delete-branch", delete, move |_, _, cx| {
                        let _ = shell.update(cx, |this, cx| {
                            this.pulls.delete_branch = !delete;
                            cx.notify();
                        });
                    }),
                    format!("Delete {} on GitHub", pull.head),
                ))
            })
            .child(
                buttons()
                    .child(self.cancel_button(cx))
                    .children(op.map(|op| {
                        modal_button("pull-merge-run", button, Some(Tone::Accent)).on_click(
                            cx.listener(move |this, _, window, cx| {
                                this.close_dialog(window, cx);
                                this.run_pull(target.clone(), op.clone(), cx);
                            }),
                        )
                    })),
            )
            .into_any_element()
    }

    fn close_pull_dialog(&self, target: &Target, cx: &mut Context<Self>) -> AnyElement {
        let target = target.clone();
        modal_panel("pull-close", WIDTH)
            .track_focus(&self.dialog_focus)
            .on_key_down(cx.listener(Self::pull_dialog_key))
            .child(self.dialog_header(format!("Close #{}?", target.pull.number), cx))
            .child(
                modal_note(format!("“{}” closes without merging.", target.pull.title))
                    .whitespace_normal(),
            )
            .child(buttons().child(self.cancel_button(cx)).child(
                modal_button("pull-close-run", "Close pull request", Some(Tone::Danger)).on_click(
                    cx.listener(move |this, _, window, cx| {
                        this.close_dialog(window, cx);
                        this.run_pull(target.clone(), Op::Open(false), cx);
                    }),
                ),
            ))
            .into_any_element()
    }

    fn create_dialog(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(form) = &self.pulls.form else {
            return div().into_any_element();
        };
        let shell = cx.entity().downgrade();
        let draft = form.draft;
        let branch = form.place.branch.clone().unwrap_or_default();
        let button = match (form.sending, form.place.pushed) {
            (true, _) => "Creating…",
            (_, true) => "Create",
            _ => "Push and create",
        };
        let field = || div().flex().flex_col().gap(zpx(space::S6));
        modal_panel("pull-new", FORM_WIDTH)
            .track_focus(&self.dialog_focus)
            .on_key_down(cx.listener(Self::pull_dialog_key))
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let stroke = &event.keystroke;
                if stroke.key == "enter" && crate::desktop::platform::keys::held(stroke.modifiers) {
                    this.send_form(window, cx);
                    cx.stop_propagation();
                }
            }))
            .child(self.dialog_header("New pull request", cx))
            .child(field().child(label("TITLE")).child(Input::new(&form.title)))
            .child(
                field().child(label("INTO")).child(
                    div()
                        .flex()
                        .items_center()
                        .gap(zpx(space::S10))
                        .child(div().w(zpx(220.)).child(Input::new(&form.base).mono()))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(zpx(size::META))
                                .text_color(token::text_muted())
                                .child(format!("from {branch}")),
                        ),
                ),
            )
            .child(
                field()
                    .child(label("DESCRIPTION"))
                    .child(framed(&form.body, BODY_HEIGHT)),
            )
            .children(form.error.clone().map(|e| modal_notice(icon::PULL, e)))
            .child(
                div()
                    .mt(zpx(space::S4))
                    .flex()
                    .items_center()
                    .gap(zpx(space::S8))
                    .child(option_row(
                        switch("pull-draft", draft, move |_, _, cx| {
                            let _ = shell.update(cx, |this, cx| {
                                if let Some(form) = &mut this.pulls.form {
                                    form.draft = !draft;
                                }
                                cx.notify();
                            });
                        }),
                        "Draft",
                    ))
                    .child(div().flex_1())
                    .child(self.cancel_button(cx))
                    .child(
                        modal_button("pull-create-run", button, Some(Tone::Accent))
                            .when(form.sending, |button| button.opacity(0.45))
                            .on_click(
                                cx.listener(|this, _, window, cx| this.send_form(window, cx)),
                            ),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{first_body, first_title};

    #[test]
    fn a_new_one_starts_from_its_commits_and_branch() {
        let one = ["Widen the panel".to_owned()];
        let two = ["Second".to_owned(), "First".to_owned()];
        assert_eq!(first_title("fix/panel-width", &one), "Widen the panel");
        assert_eq!(first_title("fix/panel-width", &two), "Panel width");
        assert_eq!(first_title("", &[]), "");
        assert_eq!(first_body("", &two), "- First\n- Second");
        assert_eq!(first_body("", &one), "");
        assert_eq!(first_body("## Why", &two), "## Why");
    }
}
