//! Cloning a repository into a space. The dialog reads whatever address is
//! pasted and asks its server about it; the clone itself is a job of the
//! app's, which runs on when the dialog closes.
mod dialog;
mod jobs;

use crate::desktop::{
    github::{
        Access,
        repos::{self, Repository},
    },
    platform::folders,
    shell::{Dialog, Shell},
    status_bar::Spot,
    ui::{
        components::{Changed, InputState},
        paths,
    },
};
use gpui::{AppContext, Context, Entity, EntityId, KeyDownEvent, Subscription, Task, Window};
use jobs::{Job, Order};
use limora_git::clone::{self, Address, Cancel, Failure, Found, Landing, Refusal};
use std::{path::PathBuf, time::Duration};

const FOLDER_KEY: &str = "projects.folder";
/// How long typing rests before the server is asked.
const REST: Duration = Duration::from_millis(400);
/// Repositories offered under the address.
const OFFERED: usize = 6;

#[derive(Default)]
pub(crate) struct Clones {
    draft: Option<Draft>,
    jobs: Vec<Job>,
    next: u64,
    pub(crate) open: bool,
    pub(crate) at: Spot,
}

struct Draft {
    address: Entity<InputState>,
    folder: Entity<InputState>,
    read: Result<Address, Refusal>,
    check: Check,
    asking: Cancel,
    _rest: Task<()>,
    landing: Option<Landing>,
    /// The offered repository the arrow keys are on.
    picked: Option<usize>,
    /// The GitHub login is asked for instead.
    signing: bool,
    /// The clone this dialog started and shows.
    job: Option<u64>,
    error: Option<String>,
    _changes: [Subscription; 2],
}

#[derive(Clone, Debug, PartialEq)]
enum Check {
    Idle,
    Asking,
    Found(Found),
    Failed(String),
}

impl Drop for Draft {
    fn drop(&mut self) {
        self.asking.cancel();
    }
}

/// Whether `text`, found on the clipboard, was surely copied to be cloned:
/// a page of some other site is not asked about unasked.
fn meant(text: &str) -> bool {
    let whole = text.contains("://") || text.contains('@') || text.contains("clone ");
    whole
        && text.trim().lines().count() == 1
        && clone::parse(text).is_ok_and(|address| {
            (address.twin.is_some() || address.url.ends_with(".git"))
                && clone::shown(&address.url) == address.url
        })
}

/// The repositories to offer for `text`, until it is one's whole name or an
/// address of another kind.
fn offers<'a>(repos: &'a [Repository], text: &str) -> Vec<&'a Repository> {
    let text = text.trim();
    if text.contains([':', '@']) || repos.iter().any(|repo| repo.name == text) {
        return Vec::new();
    }
    repos::matching(repos, text, OFFERED)
}

impl Shell {
    pub(crate) fn show_clone(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let address = cx.new(|cx| InputState::new("https://github.com/user/repo.git", window, cx));
        let folder = cx.new(|cx| InputState::new("~/projects", window, cx));
        let parent = paths::tilde(&self.settings.folder(FOLDER_KEY));
        folder.update(cx, |input, cx| input.set_text(&parent, cx));
        let copied = cx.read_from_clipboard().and_then(|item| item.text());
        if let Some(copied) = copied.filter(|text| meant(text)) {
            address.update(cx, |input, cx| input.set_text(copied.trim(), cx));
        }
        let changes = [
            cx.subscribe_in(&address, window, |this, _, _: &Changed, _, cx| {
                this.address_changed(cx)
            }),
            cx.subscribe_in(&folder, window, |this, _, _: &Changed, _, cx| {
                this.find_landing(cx)
            }),
        ];
        self.clones.draft = Some(Draft {
            address: address.clone(),
            folder,
            read: Err(Refusal::Partial),
            check: Check::Idle,
            asking: Cancel::default(),
            _rest: Task::ready(()),
            landing: None,
            picked: None,
            signing: false,
            job: None,
            error: None,
            _changes: changes,
        });
        self.address_changed(cx);
        self.show_dialog(Dialog::Clone, window, cx);
        InputState::focus(&address, window, cx);
        self.load_repos(cx);
    }

    /// The app looked for its GitHub login.
    pub(crate) fn clone_signed(&mut self, cx: &mut Context<Self>) {
        if self.dialog != Some(Dialog::Clone) {
            return;
        }
        if self.github.access() == Access::In
            && let Some(draft) = &mut self.clones.draft
        {
            draft.signing = false;
            self.load_repos(cx);
        }
    }

    pub(crate) fn focus_clone(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.dialog == Some(Dialog::Clone)
            && let Some(draft) = &self.clones.draft
        {
            InputState::focus(&draft.address, window, cx);
        }
    }

    /// Read the address again, and ask its server once typing rests.
    fn address_changed(&mut self, cx: &mut Context<Self>) {
        let Some(draft) = &mut self.clones.draft else {
            return;
        };
        draft.asking.cancel();
        draft.asking = Cancel::default();
        draft.error = None;
        draft.picked = None;
        draft.read = clone::parse(&draft.address.read(cx).text());
        draft.check = Check::Idle;
        draft._rest = match &draft.read {
            Ok(address) => {
                draft.check = Check::Asking;
                let (address, cancel) = (address.clone(), draft.asking.clone());
                let id = draft.address.entity_id();
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(REST).await;
                    let asked = cx
                        .background_executor()
                        .spawn(async move { (clone::check(&address, &cancel), cancel) })
                        .await;
                    let _ = this.update(cx, |this, cx| this.checked(id, asked, cx));
                })
            }
            Err(_) => Task::ready(()),
        };
        self.find_landing(cx);
    }

    fn checked(
        &mut self,
        id: EntityId,
        (answer, cancel): (Result<Found, Failure>, Cancel),
        cx: &mut Context<Self>,
    ) {
        let current = |draft: &&mut Draft| draft.address.entity_id() == id;
        let Some(draft) = self.clones.draft.as_mut().filter(current) else {
            return;
        };
        if cancel.is_cancelled() {
            return;
        }
        draft.check = match answer {
            Ok(found) => Check::Found(found),
            Err(Failure::Failed(why)) => Check::Failed(why),
            Err(Failure::Cancelled) => Check::Idle,
        };
        cx.notify();
    }

    fn find_landing(&mut self, cx: &mut Context<Self>) {
        let held = self.clones.held();
        let Some(draft) = &mut self.clones.draft else {
            return;
        };
        let parent = paths::expand(draft.folder.read(cx).text().trim());
        draft.landing = match &draft.read {
            Ok(address) if parent.is_absolute() => clone::landing(&parent, address, &held),
            _ => None,
        };
        cx.notify();
    }

    fn browse_clone_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = &self.clones.draft else {
            return;
        };
        let start = paths::expand(draft.folder.read(cx).text().trim());
        let folder = draft.folder.clone();
        let picked = folders::pick(start, "Use folder", window, cx);
        cx.spawn_in(window, async move |this, cx| {
            let picked = picked.await;
            let _ = this.update_in(cx, |this, window, cx| {
                match picked {
                    Ok(Some(picked)) => {
                        let text = paths::tilde(&picked);
                        folder.update(cx, |input, cx| input.set_text(&text, cx));
                        this.find_landing(cx);
                    }
                    Ok(None) => {}
                    Err(error) => {
                        if let Some(draft) = &mut this.clones.draft {
                            draft.error = Some(format!("Folder picker unavailable: {error:#}"));
                        }
                    }
                }
                this.focus_clone(window, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// The repositories offered now.
    fn clone_offers(&self, cx: &gpui::App) -> Vec<&Repository> {
        let (Some(draft), Some(repos)) = (&self.clones.draft, self.github.repos()) else {
            return Vec::new();
        };
        offers(repos, &draft.address.read(cx).text())
    }

    fn use_offer(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = &self.clones.draft else {
            return;
        };
        let input = draft.address.clone();
        input.update(cx, |input, cx| input.set_text(name, cx));
        InputState::focus(&input, window, cx);
        self.address_changed(cx);
    }

    /// The dialog's own keys: the arrows pick an offer and Enter takes it.
    fn clone_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(draft) = &self.clones.draft else {
            return false;
        };
        let offered = self.clone_offers(cx);
        match event.keystroke.key.as_str() {
            "escape" if draft.signing => self.sign_for_clone(false, window, cx),
            _ if draft.signing || draft.job.is_some() => return false,
            "enter" => {
                let first = draft.read.is_err().then_some(0);
                let named = draft.picked.or(first).and_then(|at| offered.get(at));
                match named.map(|repo| repo.name.clone()) {
                    Some(name) => self.use_offer(&name, window, cx),
                    None => self.start_clone(window, cx),
                }
            }
            step @ ("up" | "down") if !offered.is_empty() => {
                let last = offered.len() - 1;
                let picked = match (step, draft.picked) {
                    ("down", None) => Some(0),
                    ("down", Some(at)) => Some((at + 1).min(last)),
                    (_, Some(at)) => at.checked_sub(1),
                    (_, None) => None,
                };
                if let Some(draft) = &mut self.clones.draft {
                    draft.picked = picked;
                }
                cx.notify();
            }
            _ => return false,
        }
        true
    }

    fn sign_for_clone(&mut self, signing: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(draft) = &mut self.clones.draft {
            draft.signing = signing;
        }
        if !signing {
            self.focus_clone(window, cx);
        }
        cx.notify();
    }

    /// Clone what is typed, or open the folder that has it already.
    fn start_clone(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The folder may have been made or taken since it was looked at.
        self.find_landing(cx);
        let Some(draft) = self
            .clones
            .draft
            .as_mut()
            .filter(|draft| draft.job.is_none())
        else {
            return;
        };
        let (Ok(address), Some(landing)) = (draft.read.clone(), draft.landing.clone()) else {
            return;
        };
        let folder = match landing {
            Landing::Here(folder) => return self.open_cloned(folder, window, cx),
            Landing::Free(folder) | Landing::Beside(folder) => folder,
        };
        // Its answer is asked for again by the job if it is not in yet.
        draft.asking.cancel();
        draft._rest = Task::ready(());
        draft.error = None;
        let found = match &draft.check {
            Check::Found(found) => Some(found.clone()),
            _ => None,
        };
        let order = Order {
            address,
            found,
            folder,
        };
        let job = self.run_clone(order, window, cx);
        if let Some(draft) = &mut self.clones.draft {
            draft.job = Some(job);
        }
        window.focus(&self.dialog_focus, cx);
        cx.notify();
    }

    fn open_cloned(&mut self, folder: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let root = self.root.clone();
        cx.spawn_in(window, async move |this, cx| {
            let added = cx
                .background_executor()
                .spawn(async move { super::add(&root, &folder) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| match added {
                Ok(path) => {
                    this.close_dialog(window, cx);
                    this.enter_space(path, window, cx);
                }
                Err(error) => {
                    let why = Some(format!("{error:#}"));
                    let shown = this.dialog == Some(Dialog::Clone);
                    match this.clones.draft.as_mut().filter(|_| shown) {
                        Some(draft) => draft.error = why,
                        None => this.error = why,
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_address_copied_to_be_cloned_is_filled_in() {
        for text in [
            "https://github.com/ada/engine",
            "git@git.example.com:team/app.git",
            "git clone https://example.com/app.git\n",
        ] {
            assert!(meant(text), "{text}");
        }
        for text in [
            "and/or",
            "https://example.com/news/today",
            "https://ada:key@github.com/ada/engine",
            "https://github.com/ada/engine\nhttps://github.com/ada/two",
            "ada@example.com",
        ] {
            assert!(!meant(text), "{text}");
        }
    }

    #[test]
    fn repositories_are_offered_until_one_is_named() {
        let repos: Vec<Repository> = (0..9)
            .map(|n| Repository {
                name: format!("ada/repo-{n}"),
                about: String::new(),
                private: false,
            })
            .collect();
        assert_eq!(offers(&repos, "").len(), OFFERED);
        assert_eq!(offers(&repos, "repo-4").len(), 1);
        assert!(offers(&repos, "ada/repo-4").is_empty());
        assert!(offers(&repos, "https://github.com/ada/repo-4").is_empty());
    }
}
