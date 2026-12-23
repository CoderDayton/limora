//! Clones as they run, and their entry and menu in the status bar.
use super::Clones;
use crate::desktop::{
    shell::{Dialog, Shell},
    spaces,
    status_bar::{measure, status_button},
    ui::{
        components::{
            glyph, icon_button, keyed, menu, meta, meta_wrapped, meter, status_item, zpx,
        },
        paths,
        theme::{
            self, icon, size, space,
            token::{self, Tone},
        },
    },
};
use gpui::{
    Context, Div, IntoElement, ParentElement, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder,
};
use limora_git::clone::{self, Address, Cancel, Failure, Found, Progress, Stage};
use std::{path::PathBuf, thread, time::Duration};

const MENU_WIDTH: f32 = 360.;
/// The shortest time between two redraws for progress.
const REDRAW: Duration = Duration::from_millis(100);

/// What a clone is made from.
#[derive(Clone)]
pub(super) struct Order {
    pub(super) address: Address,
    /// The server's answer, when it was in before the clone started.
    pub(super) found: Option<Found>,
    pub(super) folder: PathBuf,
}

pub(super) struct Job {
    pub(super) id: u64,
    pub(super) name: String,
    pub(super) folder: PathBuf,
    pub(super) state: State,
    pub(super) progress: Progress,
    cancel: Cancel,
    /// To clone again after a failure.
    order: Option<Order>,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum State {
    Cloning,
    /// The space is in use while its history arrives.
    Filling,
    Failed(String),
    /// The clone works, but its history did not all arrive.
    Unfilled(String),
}

enum Event<T> {
    Progress(Progress),
    End(Result<T, Failure>),
}

/// Run `work` on a thread of its own: a clone can take many minutes, and
/// would hold one of the few that everything else shares.
fn work<T: Send + 'static>(
    work: impl FnOnce(&mut dyn FnMut(Progress)) -> Result<T, Failure> + Send + 'static,
) -> async_channel::Receiver<Event<T>> {
    let (send, events) = async_channel::unbounded();
    thread::spawn(move || {
        let end = work(&mut |progress| {
            let _ = send.try_send(Event::Progress(progress));
        });
        let _ = send.try_send(Event::End(end));
    });
    events
}

/// The next event worth drawing: of progress that piled up, the newest.
async fn next<T>(events: &async_channel::Receiver<Event<T>>) -> Option<Event<T>> {
    let mut event = events.recv().await.ok()?;
    while matches!(event, Event::Progress(_)) {
        match events.try_recv() {
            Ok(newer) => event = newer,
            Err(_) => break,
        }
    }
    Some(event)
}

/// A stage in words, with git's own count of what came.
pub(super) fn words(progress: &Progress, filling: bool) -> String {
    let stage = match progress.stage {
        Stage::Connecting => "Connecting",
        Stage::Preparing => "The server is preparing it",
        Stage::Receiving if filling => "History",
        Stage::Receiving => "Receiving",
        Stage::Unpacking => "Unpacking",
        Stage::Writing => "Writing files",
    };
    match &progress.rate {
        Some(rate) => format!("{stage} · {}", rate.replace(" | ", " · ")),
        None => stage.to_owned(),
    }
}

impl Clones {
    /// Folders promised to clones that still run.
    pub(super) fn held(&self) -> Vec<PathBuf> {
        self.jobs
            .iter()
            .filter(|job| job.state == State::Cloning)
            .map(|job| job.folder.clone())
            .collect()
    }

    pub(super) fn job(&self, id: u64) -> Option<&Job> {
        self.jobs.iter().find(|job| job.id == id)
    }

    fn job_mut(&mut self, id: u64) -> Option<&mut Job> {
        self.jobs.iter_mut().find(|job| job.id == id)
    }

    fn remove(&mut self, id: u64) {
        self.jobs.retain(|job| job.id != id);
        // An empty menu would still catch the next click.
        self.open &= !self.jobs.is_empty();
    }

    fn push(&mut self, folder: PathBuf, state: State, order: Option<Order>) -> (u64, Cancel) {
        self.next += 1;
        let cancel = Cancel::default();
        let name = folder.file_name().unwrap_or(folder.as_os_str());
        self.jobs.push(Job {
            id: self.next,
            name: name.to_string_lossy().into_owned(),
            folder,
            state,
            progress: Progress::default(),
            cancel: cancel.clone(),
            order,
        });
        (self.next, cancel)
    }
}

impl Shell {
    pub(super) fn run_clone(
        &mut self,
        order: Order,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> u64 {
        let folder = order.folder.clone();
        let (id, cancel) = self
            .clones
            .push(folder.clone(), State::Cloning, Some(order.clone()));
        let root = self.root.clone();
        let events = work(move |on| {
            let found = match order.found {
                Some(found) => found,
                None => clone::check(&order.address, &cancel)?,
            };
            let note = clone::start(&found, &folder, &cancel, on)?;
            let missing = found.missing.map(|what| format!("{what} is not there"));
            let space = spaces::add(&root, &folder)
                .map_err(|error| Failure::Failed(format!("Space not saved: {error:#}")))?;
            Ok((space, folder, note.or(missing)))
        });
        cx.spawn_in(window, async move |this, cx| {
            while let Some(event) = next(&events).await {
                let updated = this.update_in(cx, |this, window, cx| match event {
                    Event::Progress(progress) => this.progressed(id, progress, cx),
                    Event::End(end) => this.clone_ended(id, end, window, cx),
                });
                if updated.is_err() {
                    return;
                }
                cx.background_executor().timer(REDRAW).await;
            }
        })
        .detach();
        id
    }

    fn progressed(&mut self, id: u64, progress: Progress, cx: &mut Context<Self>) {
        if let Some(job) = self.clones.job_mut(id)
            && job.progress != progress
        {
            job.progress = progress;
            cx.notify();
        }
    }

    fn clone_ended(
        &mut self,
        id: u64,
        end: Result<(PathBuf, PathBuf, Option<String>), Failure>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Its dialog is still up: this is what the user is waiting for.
        let shown = self.dialog == Some(Dialog::Clone)
            && self
                .clones
                .draft
                .as_ref()
                .is_some_and(|draft| draft.job == Some(id));
        match end {
            Ok((space, folder, note)) => {
                self.clones.remove(id);
                if note.is_some() {
                    self.error = note;
                }
                if shown {
                    self.clones.draft = None;
                    self.close_dialog(window, cx);
                    self.enter_space(space, window, cx);
                } else {
                    self.refresh(cx);
                }
                self.fill_history(folder, cx);
            }
            Err(failure) => {
                if shown || failure == Failure::Cancelled {
                    self.clones.remove(id);
                }
                if let Some(draft) = &mut self.clones.draft
                    && draft.job == Some(id)
                {
                    draft.job = None;
                    if let Failure::Failed(why) = &failure {
                        draft.error = Some(why.clone());
                    }
                }
                if let (Some(job), Failure::Failed(why)) = (self.clones.job_mut(id), failure) {
                    job.state = State::Failed(why);
                }
                self.find_landing(cx);
                if shown {
                    self.focus_clone(window, cx);
                }
            }
        }
        cx.notify();
    }

    /// Fetch the rest of a clone's history while its space is in use.
    fn fill_history(&mut self, folder: PathBuf, cx: &mut Context<Self>) {
        let (id, cancel) = self.clones.push(folder.clone(), State::Filling, None);
        let events = work(move |on| clone::fill(&folder, &cancel, on));
        cx.spawn(async move |this, cx| {
            while let Some(event) = next(&events).await {
                let updated = this.update(cx, |this, cx| match event {
                    Event::Progress(progress) => this.progressed(id, progress, cx),
                    Event::End(end) => this.fill_ended(id, end, cx),
                });
                if updated.is_err() {
                    return;
                }
                cx.background_executor().timer(REDRAW).await;
            }
        })
        .detach();
        cx.notify();
    }

    fn fill_ended(&mut self, id: u64, end: Result<(), Failure>, cx: &mut Context<Self>) {
        let Some(job) = self.clones.job_mut(id) else {
            return;
        };
        match end {
            Err(failure) if job.folder.exists() => {
                job.state = State::Unfilled(match failure {
                    Failure::Cancelled => "Stopped".into(),
                    Failure::Failed(why) => why,
                });
            }
            Ok(()) | Err(_) => {
                self.clones.remove(id);
                self.refresh(cx);
            }
        }
        cx.notify();
    }

    /// Go on with the history of clones that limora closed on.
    pub(crate) fn resume_clones(&mut self, cx: &mut Context<Self>) {
        let root = self.root.clone();
        cx.spawn(async move |this, cx| {
            let unfilled: Vec<PathBuf> = cx
                .background_executor()
                .spawn(async move {
                    let mut folders = spaces::load(&root).paths();
                    folders.retain(|folder| clone::unfilled(folder));
                    folders
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                for folder in unfilled {
                    this.fill_history(folder, cx);
                }
            });
        })
        .detach();
    }

    pub(super) fn cancel_clone(&mut self, id: u64) {
        if let Some(job) = self.clones.job(id) {
            job.cancel.cancel();
        }
    }

    fn dismiss_clone(&mut self, id: u64, cx: &mut Context<Self>) {
        self.clones.remove(id);
        cx.notify();
    }

    fn retry_clone(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(at) = self.clones.jobs.iter().position(|job| job.id == id) else {
            return;
        };
        let job = self.clones.jobs.remove(at);
        match job.order {
            Some(mut order) => {
                // Its folder may have been taken since.
                let parent = order.folder.parent().unwrap_or(&order.folder);
                let held = self.clones.held();
                match clone::landing(parent, &order.address, &held) {
                    Some(clone::Landing::Free(folder) | clone::Landing::Beside(folder)) => {
                        order.folder = folder;
                        self.run_clone(order, window, cx);
                    }
                    Some(clone::Landing::Here(folder)) => self.open_cloned(folder, window, cx),
                    None => {
                        self.error = Some(format!("{} not cloned: no free folder name", job.name));
                    }
                }
            }
            None => self.fill_history(job.folder, cx),
        }
        // An empty menu would still catch the next click.
        self.clones.open &= !self.clones.jobs.is_empty();
        cx.notify();
    }

    /// The status bar's entry while anything is cloned.
    pub(crate) fn clone_item(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let jobs = &self.clones.jobs;
        let first = jobs.first()?;
        let failed = jobs.iter().any(|job| matches!(job.state, State::Failed(_)));
        let tint = if failed {
            Tone::Danger.solid()
        } else {
            token::text_muted()
        };
        let text = match (&first.state, jobs.len()) {
            (_, 2..) => format!("{} clones", jobs.len()),
            (State::Cloning, _) => format!("{} {:.0}%", first.name, first.progress.percent),
            (State::Filling, _) => {
                format!("{} history {:.0}%", first.name, first.progress.percent)
            }
            (State::Failed(_), _) => format!("{} not cloned", first.name),
            (State::Unfilled(_), _) => format!("{} history incomplete", first.name),
        };
        Some(
            status_button("clones", self.clones.open)
                .relative()
                .flex_none()
                .child(measure(&self.clones.at))
                .child(
                    status_item(tint)
                        .gap(zpx(space::S6))
                        .child(glyph(icon::ARROW_DOWN, size::ICON_SMALL, tint))
                        .child(text),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    let open = !this.clones.open;
                    this.close_status_menus();
                    this.clones.open = open;
                    cx.notify();
                })),
        )
    }

    pub(crate) fn clone_menu_popup(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        if self.clones.jobs.is_empty() {
            return None;
        }
        Some(
            menu("clone-menu", MENU_WIDTH)
                .font_family(theme::SANS)
                .children(self.clone_rows(cx)),
        )
    }

    /// A row for each clone.
    pub(super) fn clone_rows(&self, cx: &mut Context<Self>) -> Vec<Div> {
        let jobs = self.clones.jobs.iter();
        jobs.map(|job| job_row(job, cx)).collect()
    }
}

fn job_row(job: &Job, cx: &mut Context<Shell>) -> Div {
    let id = job.id;
    let running = matches!(job.state, State::Cloning | State::Filling);
    let filling = job.state == State::Filling;
    let line = match &job.state {
        State::Cloning | State::Filling => meta(words(&job.progress, filling)),
        State::Failed(why) => meta_wrapped(why.clone()).text_color(Tone::Danger.solid()),
        State::Unfilled(why) => meta_wrapped(format!("Older history is missing: {why}")),
    };
    div()
        .px(zpx(9.))
        .py(zpx(space::S6))
        .flex()
        .flex_col()
        .gap(zpx(space::S4))
        .child(
            div()
                .flex()
                .items_center()
                .gap(zpx(space::S6))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(zpx(size::BODY))
                        .text_color(token::text())
                        .child(paths::tilde(&job.folder)),
                )
                .when(!running, |row| {
                    row.child(
                        icon_button(keyed("clone-retry", id), icon::REFRESH)
                            .tooltip("Try again")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.retry_clone(id, window, cx)
                            })),
                    )
                })
                .child(
                    icon_button(keyed("clone-end", id), icon::CLOSE)
                        .tooltip(if running { "Stop" } else { "Dismiss" })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if running {
                                this.cancel_clone(id);
                            } else {
                                this.dismiss_clone(id, cx);
                            }
                        })),
                ),
        )
        .when(running, |row| {
            row.child(meter(job.progress.percent, Tone::Accent.solid()))
        })
        .child(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn work_reports_as_it_goes_and_ends_once() {
        let events = work(|on| {
            on(Progress::default());
            Err::<(), _>(Failure::Cancelled)
        });
        assert!(matches!(events.recv_blocking(), Ok(Event::Progress(_))));
        assert!(matches!(
            events.recv_blocking(),
            Ok(Event::End(Err(Failure::Cancelled)))
        ));
        assert!(events.recv_blocking().is_err());
    }

    #[test]
    fn a_running_clone_holds_its_folder_until_it_fails() {
        let mut clones = Clones::default();
        let folder = PathBuf::from("/a/engine");
        let (id, _) = clones.push(folder.clone(), State::Cloning, None);
        assert_eq!(clones.held(), [folder]);
        clones.job_mut(id).unwrap().state = State::Failed("x".into());
        assert!(clones.held().is_empty());
    }
}
