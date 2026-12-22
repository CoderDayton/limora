//! The panel's pull requests: what is loaded, when it is read again, and
//! what is done to one.
pub(crate) mod data;
mod dialog;
pub(crate) mod github;
mod panel;

use crate::desktop::{
    files::{FilesView, tabs::Doc},
    shell::Shell,
    ui::components::{Changed, InputState},
    views::pull::PullView,
};
use data::{Ask, Checks, Filter, Listing, Method, Op, Pull, Repo, Reviews, Status, Verdict};
pub(crate) use dialog::PullAsk;
use github::{Client, Error, KEYRING};
use gpui::{AppContext, Context, Entity, Pixels, Point, Subscription, Window};
use limora_git::pull::{self, Place, Slug};
pub(crate) use panel::{action, age, checks_bar, outcome_look, overall, status_look};
use std::{
    cell::RefCell,
    collections::HashMap,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// How many pull requests one load brings.
const PAGE: usize = 50;
/// The most GitHub gives at once; the rest is on its site.
const MOST: usize = 100;
/// A list this new is not asked for again by coming back to it.
const FRESH: Duration = Duration::from_secs(20);
const TICK: Duration = Duration::from_secs(15);

/// How long a list or pull request stays as it is on screen: less while its
/// checks run.
pub(crate) fn stale_after(running: bool) -> Duration {
    Duration::from_secs(if running { 30 } else { 90 })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Access {
    /// Not looked for yet.
    Unknown,
    Looking,
    In,
    Out,
}

struct Loaded {
    ask: Ask,
    listing: Listing,
    at: Instant,
}

/// A pull request with the repository it is in, for an action on it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Target {
    pub(crate) slug: Slug,
    pub(crate) pull: Pull,
}

#[derive(Clone)]
pub(crate) struct PullMenu {
    pub(crate) at: Point<Pixels>,
    target: Target,
}

pub(crate) struct PullPanel {
    pub(crate) client: Client,
    access: Access,
    /// The folder last looked at, and its place on GitHub if it has one.
    here: Option<(PathBuf, Option<Place>)>,
    /// The folder and its refs when `here` was read.
    seen: Option<(PathBuf, Option<u64>)>,
    /// What this branch has that the default one does not.
    ahead: Vec<String>,
    loaded: HashMap<(Slug, Filter), Loaded>,
    filter: Filter,
    first: usize,
    loading: Option<Ask>,
    error: Option<Error>,
    /// The pull request something is being done to, and what.
    busy: Option<(u64, &'static str)>,
    pub(crate) menu: Option<PullMenu>,
    find: Entity<InputState>,
    list: gpui::ListState,
    rows: RefCell<Vec<panel::Row>>,
    token: Entity<InputState>,
    checking: bool,
    token_error: Option<String>,
    _changes: [Subscription; 2],
    method: Option<Method>,
    delete_branch: bool,
    form: Option<dialog::Form>,
}

impl PullPanel {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Shell>) -> Self {
        let find = cx.new(|cx| InputState::new("Find pull requests", window, cx));
        let token = cx.new(|cx| InputState::new("Paste a token", window, cx));
        let changes = [
            cx.subscribe_in(&find, window, |_, _, _: &Changed, _, cx| cx.notify()),
            cx.subscribe_in(&token, window, |this: &mut Shell, _, _: &Changed, _, cx| {
                this.pulls.token_error = None;
                cx.notify()
            }),
        ];
        Self {
            client: Client::default(),
            access: Access::Unknown,
            here: None,
            seen: None,
            ahead: Vec::new(),
            loaded: HashMap::new(),
            filter: Filter::default(),
            first: PAGE,
            loading: None,
            error: None,
            busy: None,
            menu: None,
            find,
            list: gpui::ListState::new(0, gpui::ListAlignment::Top, gpui::px(400.)).measure_all(),
            rows: RefCell::default(),
            token,
            checking: false,
            token_error: None,
            _changes: changes,
            method: None,
            delete_branch: false,
            form: None,
        }
    }

    fn place(&self) -> Option<&Place> {
        self.here.as_ref()?.1.as_ref()
    }

    /// The list on screen, from before if a newer one is still loading.
    fn shown(&self) -> Option<&Loaded> {
        let slug = self.place()?.slug.clone();
        self.loaded.get(&(slug, self.filter))
    }

    fn repo(&self) -> Option<&Repo> {
        let slug = &self.place()?.slug;
        let mut loaded = self.loaded.iter().filter(|((of, _), _)| of == slug);
        loaded.next().map(|(_, loaded)| &loaded.listing.repo)
    }

    /// Whether the panel has a list to search.
    pub(crate) fn listed_here(&self) -> bool {
        self.access == Access::In && self.place().is_some()
    }

    /// How many are open, once known.
    pub(crate) fn open(&self) -> usize {
        self.shown().map_or(0, |loaded| loaded.listing.open)
    }

    /// The pull request of the checked-out branch.
    fn current(&self) -> Option<&Pull> {
        let place = self.place()?;
        let mut loaded: Vec<&Loaded> = self
            .loaded
            .values()
            .filter(|loaded| loaded.ask.slug == place.slug)
            .collect();
        loaded.sort_by_key(|loaded| std::cmp::Reverse(loaded.at));
        loaded.iter().find_map(|loaded| {
            let listing = &loaded.listing;
            of_branch(place, listing.heads.iter().chain(&listing.pulls))
        })
    }

    /// Whether the checked-out branch is one to open a pull request from.
    fn can_create(&self) -> bool {
        let branch = self.place().and_then(|place| place.branch.as_deref());
        match (branch, self.repo()) {
            (Some(branch), Some(repo)) => branch != repo.default_branch,
            _ => false,
        }
    }
}

/// The one pull request of the branch checked out at `place`. Forks reuse
/// branch names, so a name alone does not make it this branch's.
pub(crate) fn of_branch<'a>(
    place: &Place,
    pulls: impl Iterator<Item = &'a Pull>,
) -> Option<&'a Pull> {
    let branch = place.branch.as_deref()?;
    let same_head = |pull: &Pull| place.head.as_ref() == Some(&pull.head_id);
    pulls
        .filter(|pull| {
            let owned =
                pull.head == branch && (place.owners.contains(&pull.head_owner) || same_head(pull));
            // A finished one stops counting once the branch moves on.
            place.pull == Some(pull.number) || (owned && (pull.status.live() || same_head(pull)))
        })
        .max_by_key(|pull| (pull.status.live(), pull.number))
}

/// Reviews arrive after the list: what was known stays until they do.
fn keep_reviews(listing: &mut Listing, old: &Listing) {
    let known: Reviews = old
        .pulls
        .iter()
        .chain(&old.heads)
        .map(|pull| (pull.number, pull.decision, pull.asked))
        .collect();
    set_reviews(listing, &known);
}

fn set_reviews(listing: &mut Listing, reviews: &Reviews) {
    let by_number: HashMap<u64, _> = reviews
        .iter()
        .map(|(number, decision, asked)| (*number, (*decision, *asked)))
        .collect();
    for pull in listing.pulls.iter_mut().chain(&mut listing.heads) {
        if let Some((decision, asked)) = by_number.get(&pull.number) {
            (pull.decision, pull.asked) = (*decision, *asked);
        }
    }
}

fn busy_text(op: &Op) -> &'static str {
    match op {
        Op::Merge { .. } => "Merging…",
        Op::AutoMerge(Some(_)) => "Turning on auto-merge…",
        Op::AutoMerge(None) => "Turning off auto-merge…",
        Op::Enqueue => "Adding to the merge queue…",
        Op::Draft(true) => "Converting to a draft…",
        Op::Draft(false) => "Marking as ready…",
        Op::Open(true) => "Reopening…",
        Op::Open(false) => "Closing…",
        Op::UpdateBranch => "Updating the branch…",
        Op::Comment(_) | Op::Reply { .. } => "Commenting…",
        Op::Review(Verdict::Approved, _) => "Approving…",
        Op::Review(..) => "Sending the review…",
        Op::Resolve { on: true, .. } => "Resolving…",
        Op::Resolve { on: false, .. } => "Reopening the thread…",
        Op::Rerun(_) => "Starting the failed checks again…",
    }
}

impl Shell {
    pub(crate) fn pulls_shown(&self) -> bool {
        self.files && self.files_view == FilesView::Pulls
    }

    /// Read the folder's place on GitHub again, then its pull requests:
    /// always when `force`, else only when they are old or it moved.
    pub(crate) fn refresh_pulls(&mut self, force: bool, cx: &mut Context<Self>) {
        let Some(cwd) = self.cwd() else {
            return;
        };
        self.pulls.seen = Some((cwd.clone(), self.refs_for(&cwd)));
        cx.spawn(async move |this, cx| {
            let dir = cwd.clone();
            let place = cx
                .background_executor()
                .spawn(async move { pull::place(&dir) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.cwd().as_ref() != Some(&cwd) {
                    return;
                }
                let here = Some((cwd, place));
                let moved = this.pulls.here != here;
                if moved {
                    let slug = |here: &Option<(PathBuf, Option<Place>)>| {
                        Some(here.as_ref()?.1.as_ref()?.slug.clone())
                    };
                    if slug(&this.pulls.here) != slug(&here) {
                        this.pulls.first = PAGE;
                    }
                    this.pulls.here = here;
                    this.pulls.error = None;
                    this.pulls.ahead.clear();
                    this.count_ahead(cx);
                }
                this.load_pulls(force || moved, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// After a read of the folder: follow it when its branch or refs moved.
    pub(crate) fn follow_pulls(&mut self, cx: &mut Context<Self>) {
        if !self.pulls_shown() {
            return;
        }
        let now = self.cwd().map(|cwd| {
            let refs = self.refs_for(&cwd);
            (cwd, refs)
        });
        if now.is_some() && now != self.pulls.seen {
            self.refresh_pulls(false, cx);
        }
    }

    fn load_pulls(&mut self, force: bool, cx: &mut Context<Self>) {
        let Some(place) = self.pulls.place() else {
            return;
        };
        let ask = Ask {
            slug: place.slug.clone(),
            filter: self.pulls.filter,
            first: self.pulls.first,
            branch: place.branch.clone(),
        };
        match self.pulls.access {
            Access::Unknown => return self.find_login(cx),
            Access::Looking | Access::Out => return,
            Access::In => {}
        }
        let key = (ask.slug.clone(), ask.filter);
        let fresh = self
            .pulls
            .loaded
            .get(&key)
            .is_some_and(|loaded| loaded.ask == ask && loaded.at.elapsed() < FRESH);
        if self.pulls.loading.as_ref() == Some(&ask) || (fresh && !force) {
            return;
        }
        self.pulls.loading = Some(ask.clone());
        let ask_client = |ask: &Ask| (self.pulls.client.clone(), ask.clone());
        let (list, reviews) = (ask_client(&ask), ask_client(&ask));
        let list = cx
            .background_executor()
            .spawn(async move { data::list(&list.0, &list.1) });
        let reviews = cx
            .background_executor()
            .spawn(async move { data::reviews(&reviews.0, &reviews.1) });
        cx.spawn(async move |this, cx| {
            let listing = list.await;
            let listed = listing.is_ok();
            let _ = this.update(cx, |this, cx| this.listed(&ask, listing, cx));
            // Without them the rows only lack their review marks.
            if let Ok(reviews) = reviews.await
                && listed
            {
                let _ = this.update(cx, |this, cx| {
                    if let Some(loaded) = this.pulls.loaded.get_mut(&key) {
                        set_reviews(&mut loaded.listing, &reviews);
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    fn listed(&mut self, ask: &Ask, listing: Result<Listing, Error>, cx: &mut Context<Self>) {
        let current = self.pulls.loading.as_ref() == Some(ask);
        if current {
            self.pulls.loading = None;
        }
        match listing {
            Ok(mut listing) => {
                let key = (ask.slug.clone(), ask.filter);
                if let Some(old) = self.pulls.loaded.get(&key) {
                    keep_reviews(&mut listing, &old.listing);
                }
                self.pulls.error = None;
                self.pulls.loaded.insert(
                    key,
                    Loaded {
                        ask: ask.clone(),
                        listing,
                        at: Instant::now(),
                    },
                );
                self.count_ahead(cx);
            }
            Err(Error::SignedOut) => self.find_login(cx),
            Err(error) if current => self.pulls.error = Some(error),
            Err(_) => {}
        }
        cx.notify();
    }

    fn count_ahead(&mut self, cx: &mut Context<Self>) {
        let (Some(cwd), Some(place), Some(repo)) =
            (self.cwd(), self.pulls.place(), self.pulls.repo())
        else {
            return;
        };
        let (remote, base) = (place.remote.clone(), repo.default_branch.clone());
        cx.spawn(async move |this, cx| {
            let dir = cwd.clone();
            let ahead = cx
                .background_executor()
                .spawn(async move { pull::ahead(&dir, &remote, &base) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.cwd() == Some(cwd) && this.pulls.ahead != ahead {
                    this.pulls.ahead = ahead;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Look for a login on this machine, then in the keyring.
    pub(crate) fn find_login(&mut self, cx: &mut Context<Self>) {
        if self.pulls.access == Access::Looking {
            return;
        }
        self.pulls.access = Access::Looking;
        cx.notify();
        let client = self.pulls.client.clone();
        cx.spawn(async move |this, cx| {
            let finder = client.clone();
            let mut found = cx
                .background_executor()
                .spawn(async move { finder.find() })
                .await;
            if !found && let Ok(saved) = this.update(cx, |_, cx| cx.read_credentials(KEYRING)) {
                // No keyring reads as no login: the panel asks for one.
                found = matches!(saved.await, Ok(Some((_, token))) if client.restore(&token));
            }
            let _ = this.update(cx, |this, cx| this.signed(found, cx));
        })
        .detach();
    }

    fn signed(&mut self, found: bool, cx: &mut Context<Self>) {
        self.pulls.access = if found { Access::In } else { Access::Out };
        self.pulls.error = None;
        if found {
            self.load_pulls(true, cx);
        }
        for tab in self.editors.values() {
            if let Doc::Pull(view) = &tab.view {
                view.update(cx, |view, cx| view.signed(found, cx));
            }
        }
        cx.notify();
    }

    /// Check the pasted token, then keep it in the system keyring.
    fn submit_token(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let token = self.pulls.token.read(cx).text().trim().to_owned();
        if token.is_empty() || self.pulls.checking {
            return;
        }
        self.pulls.checking = true;
        self.pulls.token_error = None;
        cx.notify();
        let client = self.pulls.client.clone();
        cx.spawn_in(window, async move |this, cx| {
            let (check, given) = (client.clone(), token.clone());
            let checked = cx
                .background_executor()
                .spawn(async move { check.try_token(&given) })
                .await;
            let name = match checked {
                Ok(name) => name,
                Err(error) => {
                    let _ = this.update(cx, |this, cx| {
                        this.pulls.checking = false;
                        this.pulls.token_error = Some(error.to_string());
                        cx.notify();
                    });
                    return;
                }
            };
            let Ok(saving) = this.update_in(cx, |this, window, cx| {
                this.pulls.checking = false;
                let input = this.pulls.token.clone();
                input.update(cx, |input, cx| input.clear(cx));
                this.focus_pane(window, cx);
                this.signed(true, cx);
                cx.write_credentials(KEYRING, &name, token.as_bytes())
            }) else {
                return;
            };
            if saving.await.is_err() {
                let _ = this.update(cx, |this, cx| {
                    let text = "Signed in until limora closes: no system keyring to keep it in";
                    this.git_failed(text.into(), cx);
                });
            }
        })
        .detach();
    }

    /// Forget the token limora keeps; other programs' logins stay.
    fn sign_out(&mut self, cx: &mut Context<Self>) {
        self.pulls.client.forget();
        self.pulls.access = Access::Out;
        self.pulls.loaded.clear();
        let deleting = cx.delete_credentials(KEYRING);
        cx.spawn(async move |this, cx| {
            if let Err(error) = deleting.await {
                let _ = this.update(cx, |this, cx| {
                    this.git_failed(format!("The token is still in the keyring: {error}"), cx);
                });
            }
        })
        .detach();
        cx.notify();
    }

    /// Read again what is on screen once it is old, while limora is in front.
    pub(crate) fn watch_pulls(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                let ticked = this.update(cx, |this, cx| {
                    if cx.active_window().is_none() {
                        return;
                    }
                    let old = this.pulls.shown().is_some_and(|loaded| {
                        let running = |pull: &Pull| pull.checks.running > 0;
                        let running = loaded.listing.pulls.iter().any(running);
                        loaded.at.elapsed() >= stale_after(running)
                    });
                    if this.pulls_shown() && (old || this.pulls.error.is_some()) {
                        this.refresh_pulls(true, cx);
                    }
                    for pane in this.shown_panes() {
                        if let Some(Doc::Pull(view)) = this.editors.get(&pane).map(|tab| &tab.view)
                        {
                            view.update(cx, |view, cx| view.refresh_old(cx));
                        }
                    }
                });
                if ticked.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn filter_pulls(&mut self, filter: Filter, cx: &mut Context<Self>) {
        self.pulls.filter = filter;
        self.pulls.first = PAGE;
        self.pulls.error = None;
        self.load_pulls(false, cx);
        cx.notify();
    }

    fn more_pulls(&mut self, cx: &mut Context<Self>) {
        self.pulls.first = MOST;
        self.load_pulls(true, cx);
        cx.notify();
    }

    /// Do `op` to a pull request on GitHub, then read it again.
    pub(crate) fn run_pull(&mut self, target: Target, op: Op, cx: &mut Context<Self>) {
        if self.pulls.busy.is_some() {
            return;
        }
        let number = target.pull.number;
        self.pulls.busy = Some((number, busy_text(&op)));
        self.git_panel.error = None;
        self.tell_view(&target.slug, number, cx, |view, cx| {
            view.started(busy_text(&op), cx)
        });
        cx.notify();
        let client = self.pulls.client.clone();
        cx.spawn(async move |this, cx| {
            let (at, job) = (target.clone(), op.clone());
            let done = cx
                .background_executor()
                .spawn(async move { data::run(&client, &at.slug, &at.pull, &job) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.pulls.busy = None;
                let error = done.as_ref().err().map(ToString::to_string);
                this.tell_view(&target.slug, number, cx, |view, cx| {
                    view.finished(&op, error.clone(), cx)
                });
                if let Some(error) = error
                    && !this.pull_in_view(&target.slug, number, cx)
                {
                    this.git_failed(error, cx);
                }
                if done == Err(Error::SignedOut) {
                    this.find_login(cx);
                } else if this.pulls_shown() {
                    this.refresh_pulls(true, cx);
                } else {
                    this.pulls.loaded.clear();
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Whether its own tab or pane is on screen to say how things went.
    fn pull_in_view(&self, slug: &Slug, number: u64, cx: &Context<Self>) -> bool {
        self.shown_panes().into_iter().any(|pane| {
            matches!(self.editors.get(&pane).map(|tab| &tab.view),
                Some(Doc::Pull(view)) if view.read(cx).shows(slug, number))
        })
    }

    fn tell_view(
        &self,
        slug: &Slug,
        number: u64,
        cx: &mut Context<Self>,
        tell: impl Fn(&mut PullView, &mut Context<PullView>),
    ) {
        for tab in self.editors.values() {
            if let Doc::Pull(view) = &tab.view
                && view.read(cx).shows(slug, number)
            {
                view.update(cx, |view, cx| tell(view, cx));
            }
        }
    }

    fn reload_views(&self, folder: &Path, cx: &mut Context<Self>) {
        for tab in self.editors.values() {
            if let Doc::Pull(view) = &tab.view
                && view.read(cx).folder() == folder
            {
                view.update(cx, |view, cx| view.reload(cx));
            }
        }
    }

    /// Switch the folder to a pull request's branch.
    pub(crate) fn checkout_pull(&mut self, cwd: &Path, pull: &Pull, cx: &mut Context<Self>) {
        if self.git_panel.busy.is_some() {
            return;
        }
        self.git_panel.busy = Some("Checking out…");
        self.git_panel.error = None;
        cx.notify();
        let (dir, ends) = (cwd.to_owned(), pull.ends());
        let folder = dir.clone();
        cx.spawn(async move |this, cx| {
            let done = cx
                .background_executor()
                .spawn(async move {
                    let place = pull::place(&dir)
                        .ok_or_else(|| "This folder is not on GitHub".to_owned())?;
                    pull::checkout(&dir, &place.remote, &ends).map_err(|error| error.to_string())
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.git_panel.busy = None;
                match done {
                    Ok(_) => this.reload_views(&folder, cx),
                    Err(error) => this.git_failed(error, cx),
                }
                this.read_soon(cx);
                cx.notify();
            });
        })
        .detach();
    }
}

/// "3 passed, 1 failed", or nothing without checks.
pub(crate) fn checks_text(checks: Checks) -> String {
    let parts = [
        (checks.failed, "failed"),
        (checks.running, "running"),
        (checks.passed, "passed"),
        (checks.skipped, "skipped"),
    ];
    let said: Vec<String> = parts
        .iter()
        .filter(|(count, _)| *count > 0)
        .map(|(count, what)| format!("{count} {what}"))
        .collect();
    said.join(", ")
}

/// Whether merging it is offered at all.
pub(crate) fn can_merge(repo: &Repo, pull: &Pull) -> bool {
    repo.can_write && !repo.methods.is_empty() && pull.status == Status::Open && !pull.conflicts
}

#[cfg(test)]
mod tests {
    use super::*;
    use data::Decision;
    use std::time::SystemTime;

    pub(super) fn pull(number: u64, status: Status, head: &str, owner: &str) -> Pull {
        Pull {
            id: String::new(),
            number,
            title: "Fix the panel".into(),
            status,
            url: String::new(),
            created: SystemTime::UNIX_EPOCH,
            updated: SystemTime::UNIX_EPOCH,
            base: "main".into(),
            base_id: "b".into(),
            head: head.into(),
            head_id: format!("{owner}-{head}"),
            head_owner: owner.into(),
            head_ref: None,
            fork: owner != "ada",
            mine: false,
            author: owner.into(),
            added: 1,
            removed: 1,
            conflicts: false,
            comments: 0,
            labels: Vec::new(),
            checks: Checks::default(),
            decision: None,
            asked: false,
        }
    }

    fn place(branch: &str) -> Place {
        Place {
            remote: "origin".into(),
            slug: Slug {
                owner: "ada".into(),
                name: "proj".into(),
            },
            owners: vec!["ada".into()],
            branch: Some(branch.into()),
            head: Some("local".into()),
            pull: None,
            pushed: true,
        }
    }

    #[test]
    fn a_branch_finds_its_own_pull_request_among_forks() {
        let number =
            |place: &Place, pulls: &[Pull]| of_branch(place, pulls.iter()).map(|p| p.number);
        let theirs = pull(9, Status::Open, "fix", "bob");
        let ours = pull(4, Status::Open, "fix", "ada");
        let here = place("fix");
        assert_eq!(number(&here, &[theirs.clone(), ours.clone()]), Some(4));
        assert_eq!(number(&here, std::slice::from_ref(&theirs)), None);
        let from = Place {
            pull: Some(9),
            ..place("bob/fix")
        };
        assert_eq!(number(&from, &[theirs, ours]), Some(9));
    }

    #[test]
    fn a_merged_one_counts_until_the_branch_moves_on() {
        let merged = pull(4, Status::Merged, "fix", "ada");
        let mut here = place("fix");
        assert_eq!(of_branch(&here, std::iter::once(&merged)), None);
        here.head = Some(merged.head_id.clone());
        assert!(of_branch(&here, std::iter::once(&merged)).is_some());
        let open = pull(3, Status::Draft, "fix", "ada");
        assert_eq!(
            of_branch(&here, [&merged, &open].into_iter()).map(|p| p.number),
            Some(3)
        );
    }

    #[test]
    fn a_reload_keeps_reviews_until_new_ones_come() {
        let listing = |pulls: Vec<Pull>| Listing {
            viewer: "ada".into(),
            repo: Repo {
                id: String::new(),
                url: String::new(),
                can_write: true,
                methods: vec![Method::Squash],
                auto_merge: false,
                deletes_branch: false,
                queue: false,
                default_branch: "main".into(),
                template: String::new(),
            },
            open: 1,
            total: 1,
            pulls,
            heads: Vec::new(),
        };
        let mut old = listing(vec![pull(1, Status::Open, "a", "ada")]);
        set_reviews(&mut old, &vec![(1, Some(Decision::Approved), true)]);
        let mut new = listing(vec![
            pull(2, Status::Open, "b", "ada"),
            pull(1, Status::Open, "a", "ada"),
        ]);
        keep_reviews(&mut new, &old);
        let marks: Vec<_> = new.pulls.iter().map(|p| (p.decision, p.asked)).collect();
        assert_eq!(marks, [(None, false), (Some(Decision::Approved), true)]);
        assert!(can_merge(&new.repo, &new.pulls[0]));
        assert!(!can_merge(&new.repo, &pull(1, Status::Draft, "a", "ada")));
    }

    #[test]
    fn checks_read_worst_first() {
        let checks = Checks {
            passed: 12,
            failed: 1,
            running: 0,
            skipped: 2,
        };
        assert_eq!(checks_text(checks), "1 failed, 12 passed, 2 skipped");
        assert_eq!(checks_text(Checks::default()), "");
    }
}
