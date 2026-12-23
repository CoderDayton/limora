use crate::desktop::{
    settings::catalog,
    shell::{Dialog, Shell},
    ui::{
        components::{
            Changed, Input, InputState, glyph, label, line, meta, modal_button, modal_confirm,
            modal_note, modal_notice, modal_panel, zpx,
        },
        paths,
        theme::{
            icon, radius, size, space,
            token::{self, Tone},
        },
    },
};
use anyhow::{Context as _, Result, anyhow};
use gpui::{
    AppContext, Context, Div, Entity, InteractiveElement, IntoElement, KeyDownEvent, ParentElement,
    PathPromptOptions, SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div,
    prelude::FluentBuilder,
};
use std::{
    fs,
    path::{Path, PathBuf},
};

const WIDTH: f32 = 560.;
const FOLDER_KEY: &str = "projects.folder";
const SAMPLE: &str = "project-name";

pub(crate) struct Draft {
    name: Entity<InputState>,
    open: bool,
    busy: bool,
    error: Option<String>,
    _change: Subscription,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Verdict {
    Ready,
    Waiting,
    Wrong(String),
}

fn check(name: &str, folder: &Path) -> Verdict {
    let name = name.trim();
    if name.is_empty() {
        Verdict::Waiting
    } else if name == "." || name == ".." || name.contains(['/', '\0']) {
        Verdict::Wrong("A name cannot be . or .. or hold a /".into())
    } else if folder.exists() || folder.is_symlink() {
        Verdict::Wrong(format!("{} already exists", paths::tilde(folder)))
    } else {
        Verdict::Ready
    }
}

fn make(data: &Path, folder: &Path) -> Result<PathBuf> {
    if let Some(parent) = folder.parent() {
        fs::create_dir_all(parent).with_context(|| format!("make {}", parent.display()))?;
    }
    fs::create_dir(folder).with_context(|| format!("make {}", folder.display()))?;
    let made = limora_git::repo::init(folder)
        .map_err(|error| anyhow!("git init failed: {error}"))
        .and_then(|()| super::add(data, folder));
    if made.is_err() {
        let _ = fs::remove_dir_all(folder);
    }
    made
}

impl Shell {
    pub(crate) fn show_new_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = cx.new(|cx| InputState::new("my-project", window, cx));
        let change = cx.subscribe_in(&name, window, |_, _, _: &Changed, _, cx| cx.notify());
        self.project_draft = Some(Draft {
            name: name.clone(),
            open: false,
            busy: false,
            error: None,
            _change: change,
        });
        self.show_dialog(Dialog::NewProject, window, cx);
        InputState::focus(&name, window, cx);
    }

    fn project_plan(&self, cx: &Context<Self>) -> Option<(PathBuf, PathBuf, Verdict)> {
        let draft = self.project_draft.as_ref()?;
        let root = self.settings.folder(FOLDER_KEY);
        let name = draft.name.read(cx).text();
        let folder = root.join(name.trim());
        let verdict = check(&name, &folder);
        let shown = if name.trim().is_empty() {
            root.join(SAMPLE)
        } else {
            folder
        };
        Some((root, shown, verdict))
    }

    pub(crate) fn new_project_dialog(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (Some(draft), Some((root, folder, verdict))) =
            (self.project_draft.as_ref(), self.project_plan(cx))
        else {
            return div().into_any_element();
        };
        let ready = verdict == Verdict::Ready && !draft.busy;
        let wrong = match verdict {
            Verdict::Wrong(why) => Some(why),
            Verdict::Ready | Verdict::Waiting => None,
        };
        let create = if draft.busy {
            "Creating…"
        } else {
            "Create project"
        };
        modal_panel("new-project", WIDTH)
            .track_focus(&self.dialog_focus)
            .on_key_down(cx.listener(Self::new_project_key))
            .child(
                back_link("project-back").on_click(cx.listener(|this, _, window, cx| {
                    this.project_draft = None;
                    this.show_dialog(Dialog::AddSpace, window, cx);
                })),
            )
            .child(self.dialog_header("Create a new project", cx))
            .child(modal_note(
                "Name it and Limora makes the folder and starts a git repository in it.",
            ))
            .child(label("NAME").mt(zpx(space::S4)))
            .child(
                Input::new(&draft.name)
                    .mono()
                    .invalid(wrong.is_some())
                    .on_key_down(cx.listener(Self::new_project_key)),
            )
            .children(wrong.map(|why| modal_note(why).text_color(Tone::Danger.solid())))
            .child(self.project_location(draft.open, &root, &folder, cx))
            .children(
                draft
                    .error
                    .clone()
                    .map(|error| modal_notice(icon::FOLDER, error)),
            )
            .child(
                div()
                    .mt(zpx(space::S4))
                    .flex()
                    .justify_end()
                    .gap(zpx(space::S8))
                    .child(
                        modal_button("project-cancel", "Cancel", None).on_click(
                            cx.listener(|this, _, window, cx| this.close_dialog(window, cx)),
                        ),
                    )
                    .child(modal_confirm(
                        "project-create",
                        create,
                        Tone::Accent,
                        ready,
                        cx.listener(|this, _, window, cx| this.create_project(window, cx)),
                    )),
            )
            .into_any_element()
    }

    fn project_location(
        &self,
        open: bool,
        root: &Path,
        folder: &Path,
        cx: &mut Context<Self>,
    ) -> Div {
        let summary = div()
            .id("project-where")
            .px(zpx(space::S14))
            .py(zpx(space::S12))
            .flex()
            .items_center()
            .gap(zpx(space::S14))
            .cursor_pointer()
            .hover(|row| row.bg(token::hover()))
            .child(tile(icon::BRANCH))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .truncate()
                            .child(format!("Git repository in {}", paths::tilde(root))),
                    )
                    .child(meta(paths::tilde(folder))),
            )
            .child(glyph(
                if open {
                    icon::CHEVRON_UP
                } else {
                    icon::CHEVRON_DOWN
                },
                size::ICON_SMALL,
                token::text_muted(),
            ))
            .on_click(cx.listener(|this, _, window, cx| {
                if let Some(draft) = this.project_draft.as_mut() {
                    draft.open = !draft.open;
                    InputState::focus(&draft.name, window, cx);
                    cx.notify();
                }
            }));
        div()
            .flex()
            .flex_col()
            .rounded(zpx(radius::LG))
            .overflow_hidden()
            .bg(token::raised())
            .border(line())
            .border_color(token::border())
            .child(summary)
            .when(open, |card| card.child(self.project_root_row(root, cx)))
    }

    fn project_root_row(&self, root: &Path, cx: &mut Context<Self>) -> Div {
        div()
            .px(zpx(space::S14))
            .py(zpx(space::S12))
            .flex()
            .flex_col()
            .gap(zpx(space::S8))
            .border_t(line())
            .border_color(token::border())
            .child(label("LOCATION"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(zpx(space::S10))
                    .child(glyph(icon::FOLDER, size::ICON_SMALL, token::text_muted()))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(paths::tilde(root)),
                    )
                    .child(
                        modal_button("project-change", "Change", None)
                            .child(glyph(icon::PENCIL, size::ICON_SMALL, token::text_muted()))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.change_project_root(window, cx)
                            })),
                    ),
            )
    }

    fn new_project_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event.keystroke.key.as_str() {
            "escape" => self.close_dialog(window, cx),
            "enter" => self.create_project(window, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    fn change_project_root(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Use folder".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let picked = chosen(picked.await);
            let _ = this.update_in(cx, |this, window, cx| {
                this.use_project_root(picked, window, cx);
            });
        })
        .detach();
    }

    fn use_project_root(
        &mut self,
        picked: Result<Option<PathBuf>, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match (picked, catalog::item(FOLDER_KEY)) {
            (Ok(Some(folder)), Some(item)) => {
                if let Some(draft) = self.project_draft.as_mut() {
                    draft.error = None;
                }
                self.change_pref(item, Some(paths::tilde(&folder).into()), window, cx);
            }
            (Err(error), _) => {
                if let Some(draft) = self.project_draft.as_mut() {
                    draft.error = Some(error);
                }
            }
            _ => {}
        }
        if let Some(draft) = &self.project_draft {
            InputState::focus(&draft.name, window, cx);
        }
        cx.notify();
    }

    fn create_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let root = self.settings.folder(FOLDER_KEY);
        let data = self.root.clone();
        let Some(draft) = self.project_draft.as_mut() else {
            return;
        };
        let name = draft.name.read(cx).text();
        let folder = root.join(name.trim());
        if draft.busy || check(&name, &folder) != Verdict::Ready {
            return;
        }
        draft.busy = true;
        draft.error = None;
        let id = draft.name.entity_id();
        cx.spawn_in(window, async move |this, cx| {
            let made = cx
                .background_executor()
                .spawn(async move { make(&data, &folder) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.project_made(id, made, window, cx)
            });
        })
        .detach();
        cx.notify();
    }

    fn project_made(
        &mut self,
        id: gpui::EntityId,
        made: Result<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A draft opened since then is not this one's to close or mark.
        let current = self
            .project_draft
            .as_ref()
            .is_some_and(|draft| draft.name.entity_id() == id);
        match made {
            Ok(_) if !current && self.project_draft.is_some() => self.refresh(cx),
            Ok(path) => {
                self.project_draft = None;
                if self.dialog == Some(Dialog::NewProject) {
                    self.close_dialog(window, cx);
                }
                self.enter_space(path, window, cx);
            }
            Err(error) => {
                if let Some(draft) = self.project_draft.as_mut().filter(|_| current) {
                    draft.busy = false;
                    draft.error = Some(format!("{error:#}"));
                }
            }
        }
        cx.notify();
    }
}

fn chosen<E>(picked: Result<Result<Option<Vec<PathBuf>>>, E>) -> Result<Option<PathBuf>, String> {
    match picked {
        Ok(Ok(paths)) => Ok(paths.and_then(|paths| paths.into_iter().next())),
        Ok(Err(error)) => Err(format!("Folder picker unavailable: {error:#}")),
        Err(_) => Ok(None),
    }
}

pub(super) fn back_link(id: &'static str) -> gpui::Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(zpx(space::S6))
        .text_size(zpx(size::SMALL))
        .text_color(token::text_muted())
        .cursor_pointer()
        .hover(|link| link.text_color(token::text()))
        .child(glyph(
            icon::CHEVRON_LEFT,
            size::ICON_SMALL,
            token::text_muted(),
        ))
        .child(SharedString::from("Back"))
}

fn tile(glyph_icon: &'static str) -> Div {
    div()
        .size(zpx(40.))
        .flex_none()
        .rounded(zpx(radius::MD))
        .bg(token::app())
        .flex()
        .items_center()
        .justify_center()
        .child(glyph(glyph_icon, size::ICON, token::text()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_ready_only_when_its_folder_is_free_and_plain() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| check(name, &dir.path().join(name.trim()));
        assert_eq!(at("  "), Verdict::Waiting);
        assert_eq!(at(" app "), Verdict::Ready);
        assert!(matches!(at(".."), Verdict::Wrong(_)));
        assert!(matches!(at("a/b"), Verdict::Wrong(_)));
        fs::create_dir(dir.path().join("taken")).unwrap();
        assert!(matches!(at("taken"), Verdict::Wrong(_)));
    }

    #[test]
    fn make_creates_a_repository_and_adds_it_as_a_space() {
        let data = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let folder = home.path().join("projects").join("app");
        let made = make(data.path(), &folder).unwrap();
        assert_eq!(made, folder.canonicalize().unwrap());
        assert_eq!(limora_git::toplevel(&folder), Some(made.clone()));
        assert_eq!(super::super::load(data.path()).paths(), [made]);
        fs::write(folder.join("keep"), "x").unwrap();
        assert!(make(data.path(), &folder).is_err());
        assert!(folder.join("keep").exists());
    }

    #[test]
    fn make_removes_the_folder_when_the_space_is_not_saved() {
        let home = tempfile::tempdir().unwrap();
        let data = home.path().join("data");
        fs::write(&data, "not a folder").unwrap();
        let folder = home.path().join("app");
        assert!(make(&data, &folder).is_err());
        assert!(!folder.exists());
    }
}
