//! A file open in a tab: the code editor over the file's text, saving with
//! Ctrl+S, an unsaved marker, and reloading when the file changes on disk.
use super::image::is_svg;
use crate::desktop::{
    bench,
    editor::{
        Assist, CodeEditor, EditorEvent, EditorOptions, EditorTheme, Formatter, ServerConfig,
        ServerInfo,
        core::{LineType, Rope, buffer::Selection, rope_identity},
        servers,
    },
    git::diff::common_ends,
    platform::keys::{MAC, held},
    settings::Settings,
    terminal::{
        OpenFile, PaneCommand,
        input::pane_shortcut,
        links::{self, Target},
    },
    ui::{
        components::{empty, icon_button, line, modal_button, toolbar, zpx},
        theme::{
            self, Slot, color, icon, size, space,
            token::{self, Tone},
        },
    },
};
use anyhow::{Context as _, Result, bail};

mod find;
use gpui::{prelude::*, *};
use std::{
    ops::Range,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime},
};

/// The largest file opened here; the editor stops highlighting past it anyway.
const MAX_BYTES: u64 = 32 * 1024 * 1024;
/// How often the file is checked for changes made elsewhere.
const WATCH: Duration = Duration::from_secs(2);
/// The longest Ctrl+S waits on Format on save before saving anyway.
const FORMAT_WAIT: Duration = Duration::from_secs(2);

/// The auto save delay, when auto save is on.
fn auto_save(settings: &Settings) -> Option<Duration> {
    settings.flag("editor.auto_save").then(|| {
        let ms = settings.number("editor.auto_save_delay", 1000.);
        Duration::from_millis(ms.clamp(200., 10_000.) as u64)
    })
}

fn external_format(settings: &Settings) -> bool {
    settings.text("editor.formatter") != "server"
}

/// Where a file or diff tab was left, saved so the next launch returns to it.
/// A file's `line` and `column` are the caret's, 1-based, and `top` the first
/// line in view; a diff's `line` is its top row and `top` the offset in it.
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(crate) struct Place {
    pub line: u32,
    pub column: u32,
    pub top: f32,
}

enum Content {
    Loading,
    Ready(Entity<CodeEditor>),
    /// Why it cannot be shown here: missing, binary, too large, not UTF-8.
    Failed(String),
}

/// The text as read from or written to disk, and when the file was changed.
struct Disk {
    text: Rope,
    modified: Option<SystemTime>,
}

pub(crate) struct FileView {
    path: PathBuf,
    content: Content,
    disk: Option<Disk>,
    /// Where the caret goes once the file has loaded.
    pending: Option<(u32, Option<u32>, Option<u32>)>,
    /// Where the tab was left, applied once the file has loaded.
    restore: Option<Place>,
    /// The file changed on disk while this tab had unsaved edits.
    conflict: bool,
    saving: bool,
    /// Each save's number, the newest one finished, and the newest written
    /// to disk: a slow save never lands over a newer one.
    generation: u64,
    saved_generation: u64,
    written: Arc<Mutex<u64>>,
    /// The unsaved state last announced with [`Dirtied`].
    was_dirty: bool,
    error: Option<String>,
    focus: FocusHandle,
    font: (String, f32, f32),
    tab_size: usize,
    blink: bool,
    minimap: bool,
    hard_tabs: bool,
    show_whitespace: bool,
    word_wrap: bool,
    assist: Assist,
    /// Save this long after the last edit; `None` when auto save is off.
    auto_save: Option<Duration>,
    auto_save_task: Option<Task<()>>,
    format_on_save: bool,
    language_servers: bool,
    downloads: bool,
    external_format: bool,
    format_error: Option<String>,
    find: find::FindBar,
    _watch: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<PaneCommand> for FileView {}

/// The tab gained or lost unsaved edits.
pub(crate) struct Dirtied;

impl EventEmitter<Dirtied> for FileView {}

impl EventEmitter<OpenFile> for FileView {}

impl FileView {
    pub(crate) fn new(
        path: PathBuf,
        settings: &Settings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let font = settings.editor_font();
        let watch = cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(WATCH).await;
                if this
                    .update_in(cx, |this, window, cx| this.check_disk(window, cx))
                    .is_err()
                {
                    break;
                }
            }
        });
        let mut this = Self {
            path,
            content: Content::Loading,
            disk: None,
            pending: None,
            restore: None,
            conflict: false,
            saving: false,
            generation: 0,
            saved_generation: 0,
            written: Arc::default(),
            was_dirty: false,
            error: None,
            focus: cx.focus_handle(),
            blink: font.blink,
            tab_size: font.tab_size,
            hard_tabs: font.hard_tabs,
            show_whitespace: font.show_whitespace,
            word_wrap: font.word_wrap,
            assist: settings.editor_assist(),
            auto_save: auto_save(settings),
            auto_save_task: None,
            format_on_save: settings.flag("editor.format_on_save"),
            language_servers: settings.flag("editor.language_servers"),
            downloads: settings.flag("editor.download_servers"),
            external_format: external_format(settings),
            format_error: None,
            minimap: settings.flag("files.minimap"),
            find: find::FindBar::new(window, cx),
            font: (font.family, font.size, font.line_height),
            _watch: watch,
            _subscriptions: Vec::new(),
        };
        this.load(window, cx);
        this
    }

    /// The editor, once the file has loaded.
    pub(crate) fn editor(&self) -> Option<&Entity<CodeEditor>> {
        match &self.content {
            Content::Ready(editor) => Some(editor),
            _ => None,
        }
    }

    /// Unsaved edits: the text is no longer the one read or written. Undo
    /// back to it counts as clean, since snapshots share their rope.
    pub(crate) fn dirty(&self, cx: &App) -> bool {
        match (&self.content, &self.disk) {
            (Content::Ready(editor), Some(disk)) => {
                !rope_identity(&disk.text, editor.read(cx).text())
            }
            _ => false,
        }
    }

    pub(crate) fn focused(&self, window: &Window, cx: &App) -> bool {
        match &self.content {
            Content::Ready(editor) => {
                editor
                    .read(cx)
                    .focus_handle(cx)
                    .contains_focused(window, cx)
                    || self.find.focused(window, cx)
            }
            _ => self.focus.is_focused(window),
        }
    }

    pub(crate) fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        match &self.content {
            Content::Ready(editor) => editor.update(cx, |editor, cx| editor.focus(window, cx)),
            _ => window.focus(&self.focus, cx),
        }
    }

    /// Where the caret and the view are; what was asked for while loading.
    pub(crate) fn place(&self, cx: &App) -> Option<Place> {
        let Some(editor) = self.editor() else {
            return self.restore;
        };
        let editor = editor.read(cx);
        let head = editor.selections().first()?.head;
        let (line, column) = line_column(editor.text(), head);
        Some(Place {
            line,
            column,
            top: editor.scroll_y / editor.options.line_height.max(1.),
        })
    }

    /// Return to where the tab was left, now or once loaded. The view stays
    /// where it was scrolled, even with the caret out of it.
    pub(crate) fn restore(&mut self, place: Place, window: &mut Window, cx: &mut Context<Self>) {
        let Content::Ready(editor) = &self.content else {
            self.restore = Some(place);
            return;
        };
        editor.update(cx, |editor, cx| {
            let byte = byte_at(editor.text(), place.line, Some(place.column));
            let _ = editor.set_selections(vec![Selection::caret(byte)], window, cx);
            editor.scroll_y = place.top.max(0.) * editor.options.line_height;
            editor.reveal = false;
            cx.notify();
        });
    }

    /// Put the caret or selection on 1-based character columns, now or once loaded.
    pub(crate) fn go_to(
        &mut self,
        line: u32,
        column: Option<u32>,
        end_column: Option<u32>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Content::Ready(editor) = &self.content else {
            self.pending = Some((line, column, end_column));
            return;
        };
        editor.update(cx, |editor, cx| {
            let anchor = byte_at(editor.text(), line, column);
            let head = end_column.map_or(anchor, |end| byte_at(editor.text(), line, Some(end)));
            let _ = editor.set_selections(vec![Selection { anchor, head }], window, cx);
        });
    }

    /// Follow the editor settings and the theme.
    pub(crate) fn restyle(&mut self, settings: &Settings, window: &Window, cx: &mut Context<Self>) {
        let font = settings.editor_font();
        self.font = (font.family, font.size, font.line_height);
        self.blink = font.blink;
        self.tab_size = font.tab_size;
        self.hard_tabs = font.hard_tabs;
        self.show_whitespace = font.show_whitespace;
        self.word_wrap = font.word_wrap;
        self.assist = settings.editor_assist();
        self.auto_save = auto_save(settings);
        self.format_on_save = settings.flag("editor.format_on_save");
        let servers = settings.flag("editor.language_servers");
        let downloads = settings.flag("editor.download_servers");
        let external = external_format(settings);
        let tools_changed = downloads != self.downloads || external != self.external_format;
        let servers_changed = servers != self.language_servers || downloads != self.downloads;
        (self.language_servers, self.downloads) = (servers, downloads);
        self.external_format = external;
        if servers_changed {
            self.follow_language_servers(window, cx);
        }
        if tools_changed {
            self.follow_formatter(window, cx);
        }
        self.minimap = settings.flag("files.minimap");
        if let Content::Ready(editor) = &self.content {
            let (family, size, height) = self.font.clone();
            let (blink, minimap, tab_size) = (self.blink, self.minimap, self.tab_size);
            let (hard_tabs, show_whitespace) = (self.hard_tabs, self.show_whitespace);
            let (word_wrap, assist) = (self.word_wrap, self.assist);
            editor.update(cx, |editor, cx| {
                editor.set_assist(assist, cx);
                editor.set_font(&family, size, height, cx);
                editor.set_tab_size(tab_size, cx);
                editor.set_whitespace(hard_tabs, show_whitespace, cx);
                editor.set_word_wrap(word_wrap, cx);
                editor.set_theme(editor_theme(), cx);
                editor.set_blink(blink, window, cx);
                editor.set_minimap(minimap, cx);
            });
        }
    }

    /// Start or drop this file's server when the setting changes.
    fn follow_language_servers(&self, window: &Window, cx: &mut Context<Self>) {
        let Content::Ready(editor) = &self.content else {
            return;
        };
        if !self.language_servers {
            editor.update(cx, |editor, cx| editor.disconnect_server(cx));
            return;
        }
        let (editor, path, downloads) = (editor.downgrade(), self.path.clone(), self.downloads);
        cx.spawn_in(window, async move |_, cx| {
            let server = cx
                .background_executor()
                .spawn(async move { servers::for_file(&path, downloads) })
                .await;
            if let Some(server) = server {
                let _ = editor.update(cx, |editor, cx| {
                    if editor.server_info().is_none() {
                        editor.connect(server, cx);
                    }
                });
            }
        })
        .detach();
    }

    pub(crate) fn tools_removed(&self, window: &Window, cx: &mut Context<Self>) {
        let Content::Ready(editor) = &self.content else {
            return;
        };
        let (formatter, server) = editor.read(cx).lost_programs();
        if server {
            editor.update(cx, |editor, cx| editor.disconnect_server(cx));
            self.follow_language_servers(window, cx);
        }
        if formatter {
            self.follow_formatter(window, cx);
        }
    }

    fn follow_formatter(&self, window: &Window, cx: &mut Context<Self>) {
        let Content::Ready(editor) = &self.content else {
            return;
        };
        let (editor, path) = (editor.downgrade(), self.path.clone());
        let (downloads, wanted) = (self.downloads, self.external_format);
        cx.spawn_in(window, async move |_, cx| {
            let formatter = cx
                .background_executor()
                .spawn(async move { wanted.then(|| Formatter::for_file(&path, downloads))? })
                .await;
            let _ = editor.update(cx, |editor, cx| editor.set_formatter(formatter, cx));
        })
        .detach();
    }

    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (path, downloads) = (self.path.clone(), self.downloads);
        let servers = self.language_servers;
        cx.spawn_in(window, async move |this, cx| {
            let (read, server) = cx
                .background_executor()
                .spawn(async move {
                    let read = read_text(&path);
                    let server = (servers && read.is_ok())
                        .then(|| servers::for_file(&path, downloads))
                        .flatten();
                    (read, server)
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| this.loaded(read, server, window, cx));
        })
        .detach();
    }

    fn loaded(
        &mut self,
        read: Result<(String, Option<SystemTime>)>,
        server: Option<ServerConfig>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (text, modified) = match read {
            Ok(read) => read,
            Err(error) => {
                self.content = Content::Failed(format!("{error:#}"));
                cx.notify();
                return;
            }
        };
        let had_focus = self.focus.is_focused(window);
        let (family, size, height) = self.font.clone();
        let options = EditorOptions {
            language: language(&self.path),
            source: text,
            theme: editor_theme(),
            font_family: family,
            font_size: size,
            line_height: height,
            tab_size: self.tab_size,
            hard_tabs: self.hard_tabs,
            show_whitespace: self.show_whitespace,
            word_wrap: self.word_wrap,
            assist: self.assist,
            server,
            blink: self.blink,
            minimap: self.minimap,
            ..Default::default()
        };
        let dir = self.path.parent().map(Path::to_path_buf);
        let editor = cx.new(|cx| {
            let mut editor = CodeEditor::new(options, window, cx);
            if let Some(dir) = dir {
                editor.set_link_finder(Rc::new(move |line: &str, at: usize| {
                    links::in_source(line, at, &dir).map(|(chars, _)| chars)
                }));
            }
            editor
        });
        self.disk = Some(Disk {
            text: editor.read(cx).text().clone(),
            modified,
        });
        // Typing changes the unsaved marker the tab shows.
        self._subscriptions.push(
            cx.subscribe(&editor, |this, editor, event: &EditorEvent, cx| {
                match event {
                    EditorEvent::Follow { byte } => this.follow(&editor, *byte, cx),
                    EditorEvent::Definition(found) => this.open_definition(found, cx),
                    EditorEvent::Changed { .. } => {
                        if this.format_error.take().is_some() {
                            cx.notify();
                        }
                        this.announce_dirty(cx);
                        this.schedule_auto_save(cx);
                    }
                    // The status bar shows the server's state.
                    EditorEvent::ServerStatus(_) => cx.emit(Dirtied),
                    EditorEvent::Formatted(error) => {
                        this.format_error = error.as_ref().map(|e| format!("Not formatted: {e}"));
                        cx.notify();
                    }
                }
            }),
        );
        self.content = Content::Ready(editor);
        self.follow_formatter(window, cx);
        if let Some(place) = self.restore.take() {
            self.restore(place, window, cx);
        }
        if let Some((line, column, end_column)) = self.pending.take() {
            self.go_to(line, column, end_column, window, cx);
        }
        if had_focus {
            self.focus(window, cx);
        }
        cx.notify();
    }

    fn follow(&mut self, editor: &Entity<CodeEditor>, byte: usize, cx: &mut Context<Self>) {
        let line = editor.read(cx).line_at(byte);
        let found = self
            .path
            .parent()
            .and_then(|dir| links::in_source(&line.text, line.column, dir))
            .map(|(_, target)| target);
        match found {
            Some(Target::Url(url)) => cx.open_url(&url),
            Some(Target::File { path, .. }) if path.is_dir() => cx.open_with_system(&path),
            Some(Target::File { path, line, column }) => cx.emit(OpenFile {
                path,
                line,
                column,
                end_column: None,
            }),
            None => editor.update(cx, |editor, cx| editor.request_definition(cx)),
        }
    }

    fn open_definition(&mut self, found: &[lsp_types::LocationLink], cx: &mut Context<Self>) {
        let Some(link) = found.first() else {
            return;
        };
        let Some(path) = links::file_of_uri(link.target_uri.as_str()) else {
            return;
        };
        let at = link.target_selection_range.start;
        cx.emit(OpenFile {
            path,
            line: Some(at.line + 1),
            column: Some(at.character + 1),
            end_column: None,
        });
    }

    /// Write the text to disk: beside the file, then renamed over it, so a
    /// failed write never leaves it half written.
    pub(crate) fn save(&mut self, cx: &mut Context<Self>) {
        let Content::Ready(editor) = &self.content else {
            return;
        };
        if self.saving {
            return;
        }
        self.saving = true;
        let text = editor.read(cx).text().clone();
        let path = self.path.clone();
        self.generation += 1;
        let (generation, lock) = (self.generation, self.written.clone());
        cx.spawn(async move |this, cx| {
            let written = text.clone();
            let saved = cx
                .background_executor()
                .spawn(async move { write_newest(&lock, generation, &path, &written) })
                .await;
            let _ = this.update(cx, |this, cx| this.saved(generation, text, saved, cx));
        })
        .detach();
    }

    /// The language server behind this file, if it has one.
    pub(crate) fn server_info(&self, cx: &App) -> Option<ServerInfo> {
        self.editor()?.read(cx).server_info()
    }

    /// Stop or restart this file's language server.
    pub(crate) fn control_server(&self, restart: bool, cx: &mut Context<Self>) {
        if let Some(editor) = self.editor() {
            editor.update(cx, |editor, cx| {
                if restart {
                    editor.restart_server(cx);
                } else {
                    editor.stop_server(cx);
                }
            });
        }
    }

    /// Ctrl+S: formatted first when Format on save is on and the file's
    /// language server can.
    fn save_formatted(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Content::Ready(editor) = &self.content else {
            return;
        };
        if !self.format_on_save || !editor.read(cx).can_format() {
            self.save(cx);
            return;
        }
        let format = editor.update(cx, |editor, cx| editor.format(window, cx));
        cx.spawn(async move |this, cx| {
            // A slow formatter never holds the save up for long; its late
            // result is dropped with the task, so the saved text stays.
            let wait = cx.background_executor().timer(FORMAT_WAIT);
            let finished = futures_lite::future::race(
                async {
                    format.await;
                    true
                },
                async {
                    wait.await;
                    false
                },
            )
            .await;
            let _ = this.update(cx, |this, cx| {
                if !finished {
                    let limit = FORMAT_WAIT.as_secs();
                    this.format_error = Some(format!(
                        "Not formatted: took longer than {limit} s, saved as is"
                    ));
                }
                this.save(cx);
            });
        })
        .detach();
    }

    /// Save once the edits pause for the auto save delay.
    fn schedule_auto_save(&mut self, cx: &mut Context<Self>) {
        let Some(delay) = self.auto_save else {
            self.auto_save_task = None;
            return;
        };
        self.auto_save_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let _ = this.update(cx, |this, cx| {
                if this.saving {
                    // Tried again when this save finishes.
                    return;
                }
                if this.dirty(cx) && !this.conflict {
                    this.save(cx);
                }
            });
        }));
    }

    /// Save now, before the tab closes. False when the write failed; the
    /// tab then shows why.
    pub(crate) fn save_now(&mut self, cx: &mut Context<Self>) -> bool {
        let Content::Ready(editor) = &self.content else {
            return true;
        };
        let text = editor.read(cx).text().clone();
        self.generation += 1;
        let generation = self.generation;
        let saved = write_newest(&self.written, generation, &self.path, &text);
        let ok = saved.is_ok();
        self.saved(generation, text, saved, cx);
        ok
    }

    fn saved(
        &mut self,
        generation: u64,
        text: Rope,
        saved: Result<Option<SystemTime>>,
        cx: &mut Context<Self>,
    ) {
        if generation == self.generation {
            self.saving = false;
        }
        // A newer save already finished; this one's text is out of date.
        if generation < self.saved_generation {
            return;
        }
        self.saved_generation = generation;
        match saved {
            Ok(modified) => {
                if let Some(editor) = self.editor() {
                    let saved = text.clone();
                    editor.update(cx, |editor, cx| editor.did_save(saved, cx));
                }
                self.disk = Some(Disk { text, modified });
                self.conflict = false;
                self.error = None;
            }
            Err(error) => self.error = Some(format!("Not saved: {error:#}")),
        }
        self.announce_dirty(cx);
        // Edits made while this save ran.
        if self.error.is_none() && self.dirty(cx) {
            self.schedule_auto_save(cx);
        }
        cx.notify();
    }

    /// Tell the shell when the unsaved marker should change.
    fn announce_dirty(&mut self, cx: &mut Context<Self>) {
        let dirty = self.dirty(cx);
        if dirty != self.was_dirty {
            self.was_dirty = dirty;
            cx.emit(Dirtied);
        }
    }

    /// Reload a file changed elsewhere, unless this tab has unsaved edits:
    /// then ask instead.
    fn check_disk(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving || self.conflict {
            return;
        }
        let Some(disk) = &self.disk else {
            return;
        };
        let now = std::fs::metadata(&self.path)
            .and_then(|meta| meta.modified())
            .ok();
        if now.is_none() || now == disk.modified {
            return;
        }
        if !self.dirty(cx) {
            self.reload(window, cx);
        } else if !self.merge_disk(window, cx) {
            self.conflict = true;
            cx.notify();
        }
    }

    /// Bring a change made elsewhere into a tab with unsaved edits, when the
    /// two changed different lines. The tab's own edits stay unsaved, and
    /// saving no longer undoes the other change. False when they overlap.
    fn merge_disk(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let (Content::Ready(editor), Some(disk)) = (&self.content, &self.disk) else {
            return false;
        };
        let Ok((theirs, modified)) = read_text(&self.path) else {
            return false;
        };
        let base = disk.text.to_string();
        let ours = editor.read(cx).text().to_string();
        let Some(edit) = merge_edit(&base, &ours, &theirs) else {
            return false;
        };
        // Undo and redo states take the change in too, so undo never drops it.
        let rebase = |past: &str| merge_edit(&base, past, &theirs);
        if let Some((range, with)) = edit
            && editor
                .update(cx, |editor, cx| {
                    editor.apply_outside(range, &with, &rebase, window, cx)
                })
                .is_err()
        {
            return false;
        }
        self.disk = Some(Disk {
            text: Rope::from(theirs.as_str()),
            modified,
        });
        self.announce_dirty(cx);
        cx.notify();
        true
    }

    /// Replace the text with the file's, keeping the caret where it was.
    fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Content::Ready(editor) = &self.content else {
            return;
        };
        let read = match read_text(&self.path) {
            Ok(read) => read,
            Err(error) => {
                self.error = Some(format!("Not reloaded: {error:#}"));
                cx.notify();
                return;
            }
        };
        // The caret keeps its line and column, not its byte.
        let text = editor.update(cx, |editor, cx| {
            let (line, column) = line_column(editor.text(), editor.selections()[0].head);
            let _ = editor.set_value(&read.0, window, cx);
            let caret = byte_at(editor.text(), line, Some(column));
            let _ = editor.set_selections(vec![Selection::caret(caret)], window, cx);
            editor.text().clone()
        });
        self.disk = Some(Disk {
            text,
            modified: read.1,
        });
        self.conflict = false;
        self.error = None;
        self.announce_dirty(cx);
        cx.notify();
    }

    /// Keep this tab's text and stop asking until the file changes again.
    fn keep_mine(&mut self, cx: &mut Context<Self>) {
        if let Some(disk) = &mut self.disk {
            disk.modified = std::fs::metadata(&self.path)
                .and_then(|m| m.modified())
                .ok();
        }
        self.conflict = false;
        cx.notify();
    }

    /// Workspace shortcuts and Ctrl+S, before the editor sees the key.
    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        if let Some(command) = pane_shortcut(key, cx) {
            cx.emit(command);
            cx.stop_propagation();
        } else if held(key.modifiers) && !key.modifiers.shift && key.key == "s" {
            self.save_formatted(window, cx);
            cx.stop_propagation();
        } else if held(key.modifiers) && matches!(key.key.as_str(), "f" | "h") {
            // Cmd+H hides a Mac app, so replacing is Cmd+Option+F there.
            let replace = key.key == "h" || MAC && key.modifiers.alt;
            self.open_find(replace, window, cx);
            cx.stop_propagation();
        } else if key.key == "f3" {
            self.find_again(!key.modifiers.shift, window, cx);
            cx.stop_propagation();
        } else if key.key == "escape" && self.find.open {
            self.close_find(window, cx);
        }
    }

    fn banner(&self, cx: &mut Context<Self>) -> Option<Div> {
        let bar = || {
            div()
                .flex_none()
                .px(zpx(space::S12))
                .py(zpx(space::S6))
                .flex()
                .items_center()
                .gap(zpx(space::S10))
                .border_b(line())
                .border_color(token::border())
                .bg(token::raised())
                .text_size(zpx(size::SMALL))
        };
        if self.conflict {
            return Some(
                bar()
                    .child(
                        div()
                            .flex_1()
                            .text_color(Tone::Warn.solid())
                            .child("The file changed on disk."),
                    )
                    .child(
                        modal_button("reload", "Reload", Some(Tone::Accent))
                            .on_click(cx.listener(|this, _, window, cx| this.reload(window, cx))),
                    )
                    .child(
                        modal_button("keep", "Keep mine", None)
                            .on_click(cx.listener(|this, _, _, cx| this.keep_mine(cx))),
                    ),
            );
        }
        let error = self.error.clone().or_else(|| self.format_error.clone())?;
        Some(bar().child(div().text_color(Tone::Danger.solid()).child(error)))
    }
}

impl Focusable for FileView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match &self.content {
            Content::Ready(editor) => editor.read(cx).focus_handle(cx),
            _ => self.focus.clone(),
        }
    }
}

impl Render for FileView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _bench = bench::render(bench::View::File);
        let body = match &self.content {
            Content::Ready(editor) => div().flex_1().min_h_0().child(editor.clone()),
            Content::Loading => div().flex_1().track_focus(&self.focus),
            Content::Failed(reason) => {
                let path = self.path.clone();
                div().flex_1().track_focus(&self.focus).child(
                    empty(icon::FILE, "Cannot open this file here", reason.clone()).child(
                        div().mt(zpx(space::S16)).child(
                            modal_button("open-system", "Open in default app", None)
                                .on_click(move |_, _, cx| cx.open_with_system(&path)),
                        ),
                    ),
                )
            }
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .key_context("FileView")
            .on_key_down(cx.listener(Self::key_down))
            .on_any_mouse_down(cx.listener(|_, _, _, cx| cx.emit(PaneCommand::Activate)))
            .when(is_svg(&self.path), |view| {
                view.child(
                    toolbar().child(div().flex_1()).child(
                        icon_button("file-preview", icon::SHOW)
                            .tooltip("Preview")
                            .on_click(
                                cx.listener(|_, _, _, cx| cx.emit(PaneCommand::ShowSource(false))),
                            ),
                    ),
                )
            })
            .children(self.banner(cx))
            .children(self.find_bar(window, cx))
            .child(body)
    }
}

/// The editor's colours from the app's theme.
pub(crate) fn editor_theme() -> EditorTheme {
    EditorTheme {
        background: token::pane(),
        foreground: token::text(),
        gutter: token::pane(),
        muted: token::text_faint(),
        selection: token::selected(),
        search: token::highlight(),
        caret: Tone::Accent.solid(),
        active_line: token::raised_soft(),
        popup: token::raised(),
        popup_selected: token::selected(),
        popup_border: token::border(),
        popup_text: token::text_secondary(),
        popup_font: theme::SANS.into(),
        code_background: token::pane(),
        link: Tone::Accent.solid(),
        error: Tone::Danger.solid(),
        warning: Tone::Warn.solid(),
        info: color(Slot::Function),
        hint: token::text_muted(),
        comment: color(Slot::Comment),
        string: color(Slot::Str),
        number: color(Slot::Number),
        keyword: color(Slot::Keyword),
        function: color(Slot::Function),
        type_name: color(Slot::TypeName),
        constant: color(Slot::Constant),
    }
}

/// The grammar for a file: by extension, else by name (Makefile,
/// Dockerfile); unknown names show plain text.
pub(crate) fn language(path: &Path) -> String {
    path.extension()
        .or_else(|| path.file_name())
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// A file's text and when it last changed. Refuses what would not show as
/// text: too large, binary (a NUL early on), or not UTF-8.
fn read_text(path: &Path) -> Result<(String, Option<SystemTime>)> {
    let meta = std::fs::metadata(path).with_context(|| format!("{}", path.display()))?;
    if meta.is_dir() {
        bail!("It is a folder.");
    }
    if meta.len() > MAX_BYTES {
        bail!("It is larger than {} MB.", MAX_BYTES / 1024 / 1024);
    }
    let bytes = std::fs::read(path).with_context(|| format!("{}", path.display()))?;
    if bytes.iter().take(8192).any(|&byte| byte == 0) {
        bail!("It looks like a binary file.");
    }
    let text = String::from_utf8(bytes).map_err(|_| anyhow::anyhow!("It is not UTF-8 text."))?;
    Ok((text, meta.modified().ok()))
}

/// Write `text` over the file through a temporary file beside it, keeping
/// its permissions; a symlink's target is written, not the link.
fn write_text(path: &Path, text: &Rope) -> Result<Option<SystemTime>> {
    use std::io::Write;
    let target = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    let folder = target.parent().context("the file has no folder")?;
    let name = target.file_name().context("the file has no name")?;
    let temporary = folder.join(format!(".{}.limora-save", name.to_string_lossy()));
    let result = (|| {
        let mut file = std::fs::File::create(&temporary)?;
        for chunk in text.chunks() {
            file.write_all(chunk.as_bytes())?;
        }
        if let Ok(meta) = std::fs::metadata(&target) {
            std::fs::set_permissions(&temporary, meta.permissions())?;
        }
        file.sync_all()?;
        std::fs::rename(&temporary, &target)
    })();
    if let Err(error) = result {
        let _ = std::fs::remove_file(&temporary);
        return Err(error).with_context(|| format!("{}", target.display()));
    }
    // The file is saved; some filesystems cannot sync a folder.
    if let Err(error) = limora_core::storage::sync_folder(folder) {
        log::warn!("{} not synced: {error}", folder.display());
    }
    Ok(std::fs::metadata(&target)
        .and_then(|meta| meta.modified())
        .ok())
}

/// [`write_text`] unless a newer save (a higher `generation`) already wrote;
/// `lock` holds the newest generation written.
fn write_newest(
    lock: &Mutex<u64>,
    generation: u64,
    path: &Path,
    text: &Rope,
) -> Result<Option<SystemTime>> {
    let mut newest = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if *newest > generation {
        return Ok(None);
    }
    let modified = write_text(path, text)?;
    *newest = generation;
    Ok(modified)
}

/// The one edit that brings an outside change to the file (`base` became
/// `theirs`) into a tab whose text `base` became `ours`, by lines: a byte
/// range of `ours` and its new text. `Some(None)` when the file did not
/// change; `None` when both changed the same or neighbouring lines, which
/// is the user's call.
fn merge_edit(base: &str, ours: &str, theirs: &str) -> Option<Option<(Range<usize>, String)>> {
    fn lines(text: &str) -> Vec<&str> {
        text.split_inclusive('\n').collect()
    }
    let (base, ours_lines, theirs) = (lines(base), lines(ours), lines(theirs));
    let (their_start, their_end) = common_ends(&base, &theirs);
    if their_start == base.len() && their_start == theirs.len() {
        return Some(None);
    }
    let (our_start, our_end) = common_ends(&base, &ours_lines);
    // The lines each side changed, in `base`.
    let their_span = their_start..base.len() - their_end;
    let our_span = our_start..base.len() - our_end;
    // A line with no newline joins the next one, so the last line counts as
    // touching an edit right after it.
    let touches = |a: &Range<usize>, b: &Range<usize>| a.start <= b.end && b.start <= a.end;
    if ours_lines != base && touches(&their_span, &our_span) {
        return None;
    }
    // Lines before `ours`' change sit where they did; after it, they shift.
    let shift = ours_lines.len() as isize - base.len() as isize;
    let at = |line: usize| {
        if line <= our_span.start {
            line
        } else {
            (line as isize + shift) as usize
        }
    };
    let byte = |line: usize| {
        ours_lines[..line]
            .iter()
            .map(|text| text.len())
            .sum::<usize>()
    };
    let range = byte(at(their_span.start))..byte(at(their_span.end));
    let with = theirs[their_start..theirs.len() - their_end].concat();
    Some(Some((range, with)))
}

/// The byte at a 1-based line and column (in characters), held to the
/// document and the line.
fn byte_at(text: &Rope, line: u32, column: Option<u32>) -> usize {
    let lines = text.len_lines(LineType::LF);
    let row = (line.max(1) as usize - 1).min(lines.saturating_sub(1));
    let start = text.line_to_byte_idx(row, LineType::LF);
    let chars = column.map_or(0, |column| column.max(1) as usize - 1);
    start
        + text
            .line(row, LineType::LF)
            .chars()
            .take_while(|ch| *ch != '\n' && *ch != '\r')
            .take(chars)
            .map(char::len_utf8)
            .sum::<usize>()
}

/// The 1-based line and column (in characters) of a byte.
fn line_column(text: &Rope, byte: usize) -> (u32, u32) {
    let byte = byte.min(text.len());
    let row = text.byte_to_line_idx(byte, LineType::LF);
    let start = text.line_to_byte_idx(row, LineType::LF);
    let column = text.byte_to_char_idx(byte) - text.byte_to_char_idx(start);
    (row as u32 + 1, column as u32 + 1)
}

#[cfg(test)]
mod tests {
    // Not a glob: gpui's `test` macro would shadow the std one.
    use super::{Path, Result, Rope, byte_at, language, line_column, read_text, write_text};

    #[gpui::test]
    fn match_selection_survives_loading_and_moves_in_an_open_file(cx: &mut gpui::TestAppContext) {
        use super::{FileView, Place, Settings};
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("match.txt");
        std::fs::write(&path, "first\r\n    界éNeedle tail\r\nlast").unwrap();
        let (view, cx) = cx.add_window_view(|window, cx| {
            let mut view = FileView::new(path.clone(), &Settings::default(), window, cx);
            view.restore(
                Place {
                    line: 3,
                    column: 1,
                    top: 0.,
                },
                window,
                cx,
            );
            view.go_to(1, Some(1), Some(3), window, cx);
            // A newer click while loading replaces the previous request.
            view.go_to(2, Some(6), Some(13), window, cx);
            view
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                let editor = view.editor().unwrap().read(cx);
                assert_eq!(editor.selected_text().as_deref(), Some("éNeedle"));
                view.go_to(3, Some(2), Some(5), window, cx);
                assert_eq!(
                    view.editor().unwrap().read(cx).selected_text().as_deref(),
                    Some("ast")
                );
                view.go_to(1, None, None, window, cx);
                assert_eq!(
                    view.editor().unwrap().read(cx).selections(),
                    &[super::Selection::caret(0)]
                );
            });
        });
    }

    #[gpui::test]
    fn a_change_on_disk_reloads_a_clean_tab_and_leaves_it_clean(cx: &mut gpui::TestAppContext) {
        use super::{FileView, Settings};
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("live.txt");
        std::fs::write(&path, "one\ntwo\n").unwrap();
        let (view, cx) = cx.add_window_view(|window, cx| {
            FileView::new(path.clone(), &Settings::default(), window, cx)
        });
        cx.run_until_parked();
        // Another program rewrites the file; its time moves on.
        std::fs::write(&path, "one\ntwo\nthree\n").unwrap();
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(5);
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(later)
            .unwrap();
        cx.update(|window, cx| view.update(cx, |view, cx| view.check_disk(window, cx)));
        cx.run_until_parked();
        cx.update(|_, cx| {
            let view = view.read(cx);
            assert_eq!(
                view.editor().unwrap().read(cx).text().to_string(),
                "one\ntwo\nthree\n"
            );
            assert!(!view.dirty(cx), "a reload from disk is not an unsaved edit");
            assert!(!view.was_dirty);
        });
    }

    #[gpui::test]
    fn an_outside_change_merges_into_unsaved_edits(cx: &mut gpui::TestAppContext) {
        use super::{FileView, Settings};
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("both.txt");
        std::fs::write(&path, "a\nb\nc\nd\ne\n").unwrap();
        let (view, cx) = cx.add_window_view(|window, cx| {
            FileView::new(path.clone(), &Settings::default(), window, cx)
        });
        cx.run_until_parked();
        // The user changes line 1; another program changes line 5.
        cx.update(|window, cx| {
            let editor = view.read(cx).editor().unwrap().clone();
            editor.update(cx, |editor, cx| {
                editor.replace(0..1, "A", window, cx).unwrap()
            });
        });
        std::fs::write(&path, "a\nb\nc\nd\nE\n").unwrap();
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(5);
        let file = std::fs::File::options().write(true).open(&path).unwrap();
        file.set_modified(later).unwrap();
        cx.update(|window, cx| view.update(cx, |view, cx| view.check_disk(window, cx)));
        cx.run_until_parked();
        cx.update(|_, cx| {
            let text = view.read(cx).editor().unwrap().read(cx).text().to_string();
            assert_eq!(text, "A\nb\nc\nd\nE\n");
            assert!(
                view.read(cx).dirty(cx),
                "the user's own edit is still unsaved"
            );
            assert!(!view.read(cx).conflict);
            // Undo takes back only the user's edit, redo brings it back.
            let editor = view.read(cx).editor().unwrap().clone();
            editor.update(cx, |editor, _| {
                editor.buffer.undo().unwrap();
                assert_eq!(editor.text().to_string(), "a\nb\nc\nd\nE\n");
                editor.buffer.redo().unwrap();
                assert_eq!(editor.text().to_string(), "A\nb\nc\nd\nE\n");
            });
            // Saving writes both changes.
            assert!(view.update(cx, |view, cx| view.save_now(cx)));
        });
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "A\nb\nc\nd\nE\n");
    }

    #[test]
    fn undo_states_that_clash_with_an_outside_change_are_dropped() {
        use super::merge_edit;
        use crate::desktop::editor::core::buffer::Buffer;
        let (base, theirs) = ("a\nb\nc\n", "a\nY\nc\n");
        let mut buffer = Buffer::new(base);
        // The text ends equal to base, so it merges, but the undo state
        // "a\nX\nc\n" touches the line theirs changed.
        buffer.apply(vec![(2..3, "X".into())]).expect("edit");
        buffer.apply(vec![(2..3, "b".into())]).expect("edit");
        let rebase = |past: &str| merge_edit(base, past, theirs);
        let Some(Some((range, with))) = merge_edit(base, &buffer.text().to_string(), theirs) else {
            panic!("the current text takes the change");
        };
        buffer
            .apply_outside(range, with, &rebase)
            .expect("outside edit");
        assert_eq!(buffer.text().to_string(), theirs);
        assert!(
            buffer.undo().is_none(),
            "no undo state brings back line 2's old text"
        );
    }

    #[test]
    fn outside_changes_merge_unless_they_touch_the_same_lines() {
        use super::merge_edit;
        let merged = |base: &str, ours: &str, theirs: &str| {
            merge_edit(base, ours, theirs).map(|edit| {
                let mut text = ours.to_owned();
                if let Some((range, with)) = edit {
                    text.replace_range(range, &with);
                }
                text
            })
        };
        let base = "a\nb\nc\nd\ne\n";
        // Theirs below ours, and above it.
        assert_eq!(
            merged(base, "a\nB\nc\nd\ne\n", "a\nb\nc\nd\nE\nf\n").as_deref(),
            Some("a\nB\nc\nd\nE\nf\n")
        );
        assert_eq!(
            merged(base, "a\nb\nc\nd\nE\n", "x\na\nb\nc\nd\ne\n").as_deref(),
            Some("x\na\nb\nc\nd\nE\n")
        );
        // Ours added lines, theirs changed a later one.
        assert_eq!(
            merged(base, "a\nnew\nnew\nb\nc\nd\ne\n", "a\nb\nc\nD\ne\n").as_deref(),
            Some("a\nnew\nnew\nb\nc\nD\ne\n")
        );
        // Unchanged outside: nothing to do.
        assert_eq!(merge_edit(base, "a\nB\nc\nd\ne\n", base), Some(None));
        // The same line, or lines next to each other: ask.
        assert_eq!(merge_edit(base, "a\nB\nc\nd\ne\n", "a\nX\nc\nd\ne\n"), None);
        assert_eq!(merge_edit(base, "a\nB\nc\nd\ne\n", "a\nb\nC\nd\ne\n"), None);
        // No final newline on the last line still merges by lines.
        assert_eq!(
            merged("a\nb\nc", "A\nb\nc", "a\nb\nC").as_deref(),
            Some("A\nb\nC")
        );
    }
    #[test]
    fn lines_and_columns_land_on_their_byte() {
        let text = Rope::from("fn a() {}\n  é = 1;\nlast");
        assert_eq!(byte_at(&text, 1, None), 0);
        assert_eq!(byte_at(&text, 2, Some(3)), 12);
        // Past the line's end stops at its end; past the last line, the last.
        assert_eq!(byte_at(&text, 2, Some(99)), 19);
        assert_eq!(byte_at(&text, 99, Some(2)), 21);
        assert_eq!(byte_at(&text, 0, Some(0)), 0);
        // And back.
        assert_eq!(line_column(&text, 12), (2, 3));
        assert_eq!(line_column(&text, 99), (3, 5));
    }

    #[test]
    fn saving_replaces_the_file_and_keeps_its_permissions() -> Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let folder = tempfile::tempdir()?;
        let path = folder.path().join("run.sh");
        std::fs::write(&path, "old")?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))?;
        write_text(&path, &Rope::from("new text\n"))?;
        assert_eq!(std::fs::read_to_string(&path)?, "new text\n");
        assert_eq!(
            std::fs::metadata(&path)?.permissions().mode() & 0o777,
            0o755
        );
        // Nothing is left beside it.
        assert_eq!(std::fs::read_dir(folder.path())?.count(), 1);
        Ok(())
    }

    #[test]
    fn saving_through_a_symlink_writes_its_target() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let target = folder.path().join("real.txt");
        let link = folder.path().join("link.txt");
        std::fs::write(&target, "a")?;
        std::os::unix::fs::symlink(&target, &link)?;
        write_text(&link, &Rope::from("b"))?;
        assert!(std::fs::symlink_metadata(&link)?.file_type().is_symlink());
        assert_eq!(std::fs::read_to_string(&target)?, "b");
        Ok(())
    }

    #[test]
    fn binary_large_and_folder_paths_are_refused() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let binary = folder.path().join("a.bin");
        std::fs::write(&binary, [0x7f, b'E', b'L', b'F', 0, 1])?;
        assert!(read_text(&binary).is_err());
        assert!(read_text(folder.path()).is_err());
        let text = folder.path().join("a.rs");
        std::fs::write(&text, "fn main() {}")?;
        assert_eq!(read_text(&text)?.0, "fn main() {}");
        Ok(())
    }

    #[test]
    fn grammars_come_from_the_extension_or_the_name() {
        assert_eq!(language(Path::new("/a/main.rs")), "rs");
        assert_eq!(language(Path::new("/a/Makefile")), "Makefile");
    }
}
