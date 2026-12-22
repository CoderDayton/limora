//! One pull request in a tab or pane: its state and what can be done to it,
//! the conversation, checks, commits, and its files as a diff.
mod body;
pub(crate) mod compose;
mod parts;
mod text;

use super::{diff::DiffView, file::editor_theme};
use crate::desktop::{
    editor::{
        CodeEditor, EditorOptions,
        hover::{self, Docs},
    },
    git::{
        diff::Source,
        pulls::{
            data::{self, Detail, Entry, Op, Pull, Repo, Verdict},
            github::{Client, Error},
            stale_after,
        },
    },
    settings::Settings,
    terminal::{OpenFile, PaneCommand},
    ui::components::Spinners,
};
use gpui::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, ListAlignment,
    ListState, SharedString, Subscription, Task, Window, px,
};
use limora_git::pull::{self, Place, Slug};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    time::Instant,
};

const PREFIX: &str = "pull:";

/// A pull request's pane key: its number and the folder it was opened in.
pub(crate) fn key(cwd: &Path, number: u64) -> String {
    format!("{PREFIX}{number}:{}", cwd.display())
}

pub(crate) fn parse_key(key: &str) -> Option<(&Path, u64)> {
    let (number, cwd) = key.strip_prefix(PREFIX)?.split_once(':')?;
    let cwd = Path::new(cwd);
    let number = number.parse().ok().filter(|number| *number > 0)?;
    cwd.is_absolute().then_some((cwd, number))
}

/// What the view asks of the window around it.
pub(crate) enum PullEvent {
    Run(Pull, Op),
    Merge(Pull, Repo),
    Close(Pull),
    Checkout(Pull),
    /// A commit's diff in its own tab.
    Commit(String),
    /// Its title or state is known, or changed.
    Named,
    SignIn,
    SignedOut,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tab {
    Talk,
    Checks,
    Commits,
    Files,
}

/// What the box at the bottom sends.
#[derive(Clone, Debug, PartialEq)]
enum Compose {
    Comment,
    Reply { thread: String, to: String },
}

/// One entry's comments, parsed once.
struct Read {
    entry: Entry,
    notes: Vec<Option<Docs>>,
    /// Its first comment in one line, for a folded thread.
    gist: SharedString,
}

pub(crate) struct PullView {
    cwd: PathBuf,
    number: u64,
    client: Client,
    place: Option<Place>,
    detail: Option<Detail>,
    description: Option<Docs>,
    entries: Vec<Read>,
    error: Option<String>,
    signed_out: bool,
    at: Option<Instant>,
    busy: Option<&'static str>,
    tab: Tab,
    list: ListState,
    /// Resolved threads opened by hand.
    unfolded: HashSet<String>,
    compose: Option<Compose>,
    input: Option<Entity<CodeEditor>>,
    menu: bool,
    files: Option<Entity<DiffView>>,
    /// The base and head the files on screen are of.
    files_of: Option<(String, String)>,
    files_error: Option<String>,
    _files_events: Vec<Subscription>,
    focus: FocusHandle,
    settings: Settings,
    look: EditorOptions,
    spinners: Spinners,
    _load: Option<Task<()>>,
    _fetch: Option<Task<()>>,
}

impl EventEmitter<PaneCommand> for PullView {}
impl EventEmitter<OpenFile> for PullView {}
impl EventEmitter<PullEvent> for PullView {}

impl Focusable for PullView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// How the text of comments looks.
fn prose_options(settings: &Settings) -> EditorOptions {
    let font = settings.editor_font();
    EditorOptions {
        theme: editor_theme(),
        font_family: font.family,
        font_size: font.size,
        line_height: font.line_height,
        ..Default::default()
    }
}

fn read(body: &str) -> Option<Docs> {
    hover::docs(&text::clean(body), "")
}

fn notes(entry: &Entry) -> &[data::Note] {
    match entry {
        Entry::Comment(note) | Entry::Review(_, note) => std::slice::from_ref(note),
        Entry::Thread(thread) => &thread.notes,
    }
}

impl PullView {
    pub(crate) fn new(
        cwd: PathBuf,
        number: u64,
        client: Client,
        settings: &Settings,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self {
            cwd,
            number,
            client,
            place: None,
            detail: None,
            description: None,
            entries: Vec::new(),
            error: None,
            signed_out: false,
            at: None,
            busy: None,
            tab: Tab::Talk,
            list: ListState::new(0, ListAlignment::Top, px(600.)),
            unfolded: HashSet::new(),
            compose: None,
            input: None,
            menu: false,
            files: None,
            files_of: None,
            files_error: None,
            _files_events: Vec::new(),
            focus: cx.focus_handle(),
            settings: settings.clone(),
            look: prose_options(settings),
            spinners: Spinners::default(),
            _load: None,
            _fetch: None,
        };
        this.reload(cx);
        this
    }

    pub(crate) fn focused(&self, window: &Window, cx: &App) -> bool {
        self.focus.contains_focused(window, cx)
    }

    pub(crate) fn focus(&self, window: &mut Window, cx: &mut App) {
        match (&self.input, &self.files, self.tab) {
            (Some(input), _, Tab::Talk) if self.compose.is_some() => {
                input.update(cx, |input, cx| input.focus(window, cx));
            }
            (_, Some(files), Tab::Files) => {
                let focus = files.read(cx).focus_handle(cx);
                window.focus(&focus, cx);
            }
            _ => window.focus(&self.focus, cx),
        }
    }

    /// "#12 Fix the panel", once it is known.
    pub(crate) fn title(&self) -> SharedString {
        match &self.detail {
            Some(detail) => format!("#{} {}", self.number, detail.pull.title).into(),
            None => format!("Pull request #{}", self.number).into(),
        }
    }

    pub(crate) fn key(&self) -> String {
        key(&self.cwd, self.number)
    }

    pub(crate) fn folder(&self) -> &Path {
        &self.cwd
    }

    pub(crate) fn slug(&self) -> Option<&Slug> {
        self.place.as_ref().map(|place| &place.slug)
    }

    pub(crate) fn shows(&self, slug: &Slug, number: u64) -> bool {
        self.number == number && self.slug() == Some(slug)
    }

    pub(crate) fn restyle(&mut self, settings: &Settings, cx: &mut Context<Self>) {
        self.settings = settings.clone();
        self.look = prose_options(settings);
        if let Some(input) = &self.input {
            compose::restyle(input, settings, cx);
        }
        if let Some(files) = &self.files {
            files.update(cx, |files, cx| files.restyle(settings, cx));
        }
        self.list.remeasure();
        cx.notify();
    }

    /// A login was found, or there is none.
    pub(crate) fn signed(&mut self, found: bool, cx: &mut Context<Self>) {
        self.signed_out = !found;
        if found {
            self.reload(cx);
        }
        cx.notify();
    }

    /// Read it again when what is shown is old.
    pub(crate) fn refresh_old(&mut self, cx: &mut Context<Self>) {
        let running = self
            .detail
            .as_ref()
            .is_some_and(|detail| detail.pull.checks.running > 0);
        let old = self
            .at
            .is_some_and(|at| at.elapsed() >= stale_after(running));
        if old && self._load.is_none() && !self.signed_out {
            self.reload(cx);
        }
    }

    pub(crate) fn started(&mut self, what: &'static str, cx: &mut Context<Self>) {
        self.busy = Some(what);
        self.error = None;
        cx.notify();
    }

    /// `op` is done, or failed; what was typed for it stays if it failed.
    pub(crate) fn finished(&mut self, op: &Op, error: Option<String>, cx: &mut Context<Self>) {
        self.busy = None;
        self.error = error;
        let typed = matches!(op, Op::Comment(_) | Op::Reply { .. } | Op::Review(..));
        if typed && self.error.is_none() {
            self.compose = None;
            self.input = None;
        }
        // Even a failure can mean that what is shown is out of date.
        self.load(cx);
        cx.notify();
    }

    pub(crate) fn reload(&mut self, cx: &mut Context<Self>) {
        self.error = None;
        self.load(cx);
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let (cwd, client, number) = (self.cwd.clone(), self.client.clone(), self.number);
        self.at = Some(Instant::now());
        self._load = Some(cx.spawn(async move |this, cx| {
            // Read each time: the branch may have changed.
            let place = cx
                .background_executor()
                .spawn(async move { pull::place(&cwd) })
                .await;
            let Some(place) = place else {
                let _ = this.update(cx, |this, cx| {
                    this._load = None;
                    this.error = Some("This folder is not on GitHub".into());
                    cx.notify();
                });
                return;
            };
            let slug = place.slug.clone();
            let _ = this.update(cx, |this, _| this.place = Some(place));
            let found = cx
                .background_executor()
                .spawn(async move {
                    let detail = data::detail(&client, &slug, number)?;
                    let description = read(&detail.body);
                    let entries = detail.entries.iter().map(|entry| Read {
                        entry: entry.clone(),
                        notes: notes(entry).iter().map(|note| read(&note.body)).collect(),
                        gist: match entry {
                            Entry::Thread(thread) => thread.notes.first(),
                            _ => None,
                        }
                        .map(|note| text::gist(&note.body))
                        .unwrap_or_default()
                        .into(),
                    });
                    let entries: Vec<Read> = entries.collect();
                    Ok::<_, Error>((detail, description, entries))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this._load = None;
                match found {
                    Ok((detail, description, entries)) => {
                        this.show(detail, description, entries, cx);
                    }
                    Err(Error::SignedOut) => cx.emit(PullEvent::SignedOut),
                    Err(error) => this.error = Some(error.to_string()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn show(
        &mut self,
        detail: Detail,
        description: Option<Docs>,
        entries: Vec<Read>,
        cx: &mut Context<Self>,
    ) {
        self.signed_out = false;
        let named = self
            .detail
            .as_ref()
            .is_none_or(|old| old.pull.title != detail.pull.title);
        let same = self
            .entries
            .iter()
            .zip(&entries)
            .take_while(|(old, new)| old.entry == new.entry)
            .count();
        self.detail = Some(detail);
        self.description = description;
        // The state and the description come before the entries.
        let old = self.list.item_count();
        let new = entries.len() + body::BEFORE;
        self.entries = entries;
        if old == 0 {
            self.list.reset(new);
        } else {
            let from = same + body::BEFORE;
            self.list.splice(from..old, new - from);
            self.list.remeasure_items(0..body::BEFORE);
        }
        if named {
            cx.emit(PullEvent::Named);
        }
        if self.tab == Tab::Files {
            self.fetch_files(cx);
        }
    }

    fn choose(&mut self, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        self.tab = tab;
        if tab == Tab::Files {
            self.fetch_files(cx);
        }
        self.focus(window, cx);
        cx.notify();
    }

    /// Get both ends of it from GitHub, unless what is shown is of them.
    fn fetch_files(&mut self, cx: &mut Context<Self>) {
        let (Some(detail), Some(place)) = (&self.detail, &self.place) else {
            return;
        };
        let ends = detail.pull.ends();
        let of = (ends.base_id.clone(), ends.head_id.clone());
        if self.files_of.as_ref() == Some(&of) {
            return;
        }
        self.files_of = Some(of.clone());
        self.files_error = None;
        let (cwd, remote) = (self.cwd.clone(), place.remote.clone());
        self._fetch = Some(cx.spawn(async move |this, cx| {
            let dir = cwd.clone();
            let range = cx
                .background_executor()
                .spawn(async move { pull::range(&dir, &remote, &ends) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this._fetch = None;
                match range {
                    Ok((base, head)) => {
                        let source = Source::Range { base, head };
                        let settings = this.settings.clone();
                        let files = cx.new(|cx| DiffView::new(cwd, source, &settings, cx));
                        this._files_events = vec![
                            cx.subscribe(&files, |_, _, command: &PaneCommand, cx| {
                                cx.emit(*command);
                            }),
                            cx.subscribe(&files, |_, _, link: &OpenFile, cx| {
                                cx.emit(link.clone());
                            }),
                        ];
                        this.files = Some(files);
                    }
                    Err(error) => {
                        this.files_of = None;
                        this.files_error = Some(error.to_string());
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn open_box(&mut self, compose: Compose, window: &mut Window, cx: &mut Context<Self>) {
        let input = self
            .input
            .get_or_insert_with(|| compose::text_box("", &self.settings, window, cx))
            .clone();
        self.compose = Some(compose);
        input.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    /// Put the box away; what was typed is there when it opens again.
    fn close_box(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.compose = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn typed(&self, cx: &App) -> String {
        self.input
            .as_ref()
            .map(|input| compose::written(input, cx))
            .unwrap_or_default()
    }

    /// Send what is in the box, as a review when there is a `verdict`.
    fn send(&mut self, verdict: Option<Verdict>, cx: &mut Context<Self>) {
        let text = self.typed(cx);
        let op = match (&self.compose, verdict) {
            // Only an approval says enough on its own.
            (_, Some(Verdict::Approved)) => Op::Review(Verdict::Approved, text),
            _ if text.is_empty() => return,
            (_, Some(verdict)) => Op::Review(verdict, text),
            (Some(Compose::Reply { thread, .. }), None) => Op::Reply {
                thread: thread.clone(),
                body: text,
            },
            _ => Op::Comment(text),
        };
        self.run(op, cx);
    }

    fn run(&mut self, op: Op, cx: &mut Context<Self>) {
        self.menu = false;
        if let Some(detail) = &self.detail
            && self.busy.is_none()
        {
            cx.emit(PullEvent::Run(detail.pull.clone(), op));
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{key, parse_key};
    use std::path::Path;

    #[test]
    fn keys_round_trip() {
        let cwd = Path::new("/home/me/a:b");
        assert_eq!(parse_key(&key(cwd, 12)), Some((cwd, 12)));
        for bad in ["pull:0:/a", "pull:x:/a", "pull:1:a", "pull:1", "file:/a"] {
            assert_eq!(parse_key(bad), None, "{bad}");
        }
    }
}
