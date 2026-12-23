//! Files and diffs open in tabs beside the terminals. A file's pane key is
//! `file:` and its absolute path, a diff's comes from [`diff::key`];
//! the tab belongs to the space being shown.
use super::open;
use crate::desktop::{
    git::{
        diff::Source,
        pulls::{PullAsk, Target},
    },
    settings::Settings,
    shell::{Dialog, Shell},
    tabs::Mode,
    terminal::{OpenFile, PaneCommand},
    ui::{
        components::{glyph, line, meta, modal_button, modal_panel, zpx},
        paths,
        theme::{self, icon, radius, size, space, token},
    },
    views::{
        diff::{self, DiffView},
        file::{Dirtied, FileView, Place},
        image::{ImageView, is_image},
        pull::{self, PullEvent, PullView},
    },
};
use gpui::{
    AnyView, App, AppContext, Context, Entity, Focusable, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, StatefulInteractiveElement, Styled, Subscription, Window, div,
};
use std::path::{Path, PathBuf};

const PREFIX: &str = "file:";
const DIALOG_WIDTH: f32 = 460.;

/// A file's pane key.
pub(crate) fn file_key(path: &Path) -> String {
    format!("{PREFIX}{}", path.display())
}

/// The file a pane key names, if it names one.
pub(crate) fn file_path(key: &str) -> Option<&Path> {
    key.strip_prefix(PREFIX)
        .map(Path::new)
        .filter(|path| path.is_absolute())
}

fn moved_path(path: &Path, from: &Path, to: &Path) -> Option<PathBuf> {
    let rest = path.strip_prefix(from).ok()?;
    Some(if rest.as_os_str().is_empty() {
        to.to_path_buf()
    } else {
        to.join(rest)
    })
}

/// Whether a pane key names a file, diff or pull request, not a session.
pub(crate) fn is_document(key: &str) -> bool {
    file_path(key).is_some() || diff::parse_key(key).is_some() || pull::parse_key(key).is_some()
}

/// Whether a pane is one a space reopens on: a session. A window starts on
/// a session, so a file or diff focused at close must not replace the
/// session last used there.
pub(crate) fn remembered(key: &str) -> bool {
    !key.is_empty() && !is_document(key)
}

/// A file or diff tab's view, kept while any tab holds it.
pub(crate) struct FileTab {
    pub(crate) view: Doc,
    _subscriptions: Vec<Subscription>,
}

#[derive(Clone)]
pub(crate) enum Doc {
    File(Entity<FileView>),
    Diff(Entity<DiffView>),
    Image(Entity<ImageView>),
    Pull(Entity<PullView>),
}

impl Doc {
    pub(crate) fn any(&self) -> AnyView {
        match self {
            Doc::File(view) => view.clone().into(),
            Doc::Diff(view) => view.clone().into(),
            Doc::Image(view) => view.clone().into(),
            Doc::Pull(view) => view.clone().into(),
        }
    }

    pub(crate) fn file(&self) -> Option<&Entity<FileView>> {
        match self {
            Doc::File(view) => Some(view),
            Doc::Diff(_) | Doc::Image(_) | Doc::Pull(_) => None,
        }
    }

    pub(crate) fn picture(&self, cx: &App) -> Option<crate::desktop::editor::Picture> {
        match self {
            Doc::File(view) => view.read(cx).editor()?.read(cx).picture(),
            Doc::Diff(view) => view.read(cx).picture(),
            Doc::Image(_) | Doc::Pull(_) => None,
        }
    }

    /// Where the tab is now: caret and scroll, if it keeps one.
    pub(crate) fn place(&self, cx: &App) -> Option<Place> {
        match self {
            Doc::File(view) => view.read(cx).place(cx),
            Doc::Diff(view) => Some(view.read(cx).place()),
            Doc::Image(_) | Doc::Pull(_) => None,
        }
    }

    /// Unsaved edits; a diff never has any.
    pub(crate) fn dirty(&self, cx: &App) -> bool {
        self.file().is_some_and(|view| view.read(cx).dirty(cx))
    }

    pub(crate) fn focused(&self, window: &Window, cx: &App) -> bool {
        match self {
            Doc::File(view) => view.read(cx).focused(window, cx),
            Doc::Diff(view) => view.read(cx).focused(window, cx),
            Doc::Image(view) => view.read(cx).focused(window, cx),
            Doc::Pull(view) => view.read(cx).focused(window, cx),
        }
    }

    pub(crate) fn focus(&self, window: &mut Window, cx: &mut App) {
        match self {
            Doc::File(view) => view.update(cx, |view, cx| view.focus(window, cx)),
            Doc::Diff(view) => {
                let focus = view.read(cx).focus_handle(cx);
                window.focus(&focus, cx);
            }
            Doc::Image(view) => view.update(cx, |view, cx| view.focus(window, cx)),
            Doc::Pull(view) => view.update(cx, |view, cx| view.focus(window, cx)),
        }
    }

    fn restyle(&self, settings: &Settings, window: &Window, cx: &mut App) {
        match self {
            Doc::File(view) => view.update(cx, |view, cx| view.restyle(settings, window, cx)),
            Doc::Diff(view) => view.update(cx, |view, cx| view.restyle(settings, cx)),
            Doc::Image(_) => {}
            Doc::Pull(view) => view.update(cx, |view, cx| view.restyle(settings, cx)),
        }
    }
}

/// What closes once unsaved files are dealt with.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Closing {
    Pane(String),
    /// Tabs, by their ids.
    Tabs(Vec<u64>),
    /// The whole window.
    Window,
}

impl Shell {
    /// The view for a file or diff pane, opened on first use. `None` for a
    /// key that names neither.
    pub(crate) fn file_tab(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Doc> {
        if let Some(tab) = self.editors.get(key) {
            return Some(tab.view.clone());
        }
        let (view, subscriptions) = if let Some(path) =
            file_path(key).filter(|p| is_image(p) && !self.sources.contains(key))
        {
            let path = path.to_owned();
            let view = cx.new(|cx| ImageView::new(path, window, cx));
            let commands = self.follow_commands(key, &view, window, cx);
            (Doc::Image(view), vec![commands])
        } else if let Some(path) = file_path(key) {
            let path = path.to_owned();
            let place = self.places.get(key).copied();
            let view = cx.new(|cx| {
                let mut view = FileView::new(path, &self.settings, window, cx);
                if let Some(place) = place {
                    view.restore(place, window, cx);
                }
                view
            });
            // Only the unsaved marker in the chrome follows the file.
            let dirtied = cx.subscribe(&view, |_, _, _: &Dirtied, cx| cx.notify());
            let opens = cx.subscribe_in(&view, window, |this, _, link: &OpenFile, window, cx| {
                this.edit_file(link.clone(), window, cx)
            });
            let commands = self.follow_commands(key, &view, window, cx);
            (Doc::File(view), vec![commands, dirtied, opens])
        } else if let Some((cwd, number)) = pull::parse_key(key) {
            let (cwd, client) = (cwd.to_owned(), self.github.client.clone());
            let view = cx.new(|cx| PullView::new(cwd, number, client, &self.settings, cx));
            let opens = cx.subscribe_in(&view, window, |this, _, link: &OpenFile, window, cx| {
                this.edit_file(link.clone(), window, cx)
            });
            let asks = cx.subscribe_in(&view, window, Self::pull_event);
            let commands = self.follow_commands(key, &view, window, cx);
            (Doc::Pull(view), vec![commands, opens, asks])
        } else {
            let (cwd, source) = diff::parse_key(key)?;
            let cwd = cwd.to_owned();
            let place = self.places.get(key).copied();
            let view = cx.new(|cx| {
                let mut view = DiffView::new(cwd, source, &self.settings, cx);
                if let Some(place) = place {
                    view.restore(place);
                }
                view
            });
            let opens = cx.subscribe_in(&view, window, |this, _, link: &OpenFile, window, cx| {
                this.edit_file(link.clone(), window, cx)
            });
            let commands = self.follow_commands(key, &view, window, cx);
            (Doc::Diff(view), vec![commands, opens])
        };
        self.editors.insert(
            key.to_owned(),
            FileTab {
                view: view.clone(),
                _subscriptions: subscriptions,
            },
        );
        Some(view)
    }

    /// Run the workspace commands a file or diff tab sends; a click in it
    /// makes it the focused pane.
    fn follow_commands<V: gpui::EventEmitter<PaneCommand>>(
        &self,
        key: &str,
        view: &Entity<V>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Subscription {
        let key = key.to_owned();
        cx.subscribe_in(
            view,
            window,
            move |this, _, command, window, cx| match command {
                PaneCommand::Activate => {
                    if key != this.focus && this.editors.contains_key(&key) {
                        this.open(key.clone(), window, cx);
                        this.pane_reveal.set(false);
                    }
                }
                PaneCommand::ShowSource(source) => this.show_source(&key, *source, window, cx),
                command => this.command(*command, window, cx),
            },
        )
    }

    fn show_source(
        &mut self,
        key: &str,
        source: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if source {
            self.sources.insert(key.to_owned());
        } else {
            if let Some(view) = self
                .editors
                .get(key)
                .and_then(|tab| tab.view.file())
                .cloned()
                && view.read(cx).dirty(cx)
                && !view.update(cx, |view, cx| view.save_now(cx))
            {
                return;
            }
            self.sources.remove(key);
        }
        self.editors.remove(key);
        if let Some(doc) = self.file_tab(key, window, cx) {
            doc.focus(window, cx);
        }
        cx.notify();
    }

    /// Open a diff of the folder shown in a tab, or the tab that has it,
    /// read again; scrolled to `reveal` when given.
    pub(crate) fn open_diff(
        &mut self,
        source: Source,
        reveal: Option<std::path::PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(cwd) = self.cwd() else {
            return;
        };
        let key = diff::key(&cwd, &source);
        let existed = self.editors.contains_key(&key);
        self.open_document(key.clone(), window, cx);
        if let Some(Doc::Diff(view)) = self.editors.get(&key).map(|tab| &tab.view) {
            view.update(cx, |view, cx| {
                if existed {
                    view.reload(cx);
                }
                if let Some(path) = reveal {
                    view.reveal(path, cx);
                }
            });
        }
    }

    /// Open a pull request of the folder shown in a tab, or the tab that has
    /// it, read again.
    pub(crate) fn open_pull(&mut self, number: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(cwd) = self.cwd() else {
            return;
        };
        let key = pull::key(&cwd, number);
        let existed = self.editors.contains_key(&key);
        self.open_document(key.clone(), window, cx);
        if existed && let Some(Doc::Pull(view)) = self.editors.get(&key).map(|tab| &tab.view) {
            view.update(cx, |view, cx| view.reload(cx));
        }
    }

    /// Do what a pull request's tab asks for.
    fn pull_event(
        &mut self,
        view: &Entity<PullView>,
        event: &PullEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let slug = view.read(cx).slug().cloned();
        let target = |pull: &crate::desktop::git::pulls::data::Pull| {
            let pull = pull.clone();
            slug.clone().map(|slug| Target { slug, pull })
        };
        match event {
            PullEvent::Run(pull, op) => {
                if let Some(target) = target(pull) {
                    self.run_pull(target, op.clone(), cx);
                }
            }
            PullEvent::Merge(pull, repo) => {
                if let Some(target) = target(pull) {
                    let ask = PullAsk::Merge(Box::new((target, repo.clone())));
                    self.ask_pull(ask, window, cx);
                }
            }
            PullEvent::Close(pull) => {
                if let Some(target) = target(pull) {
                    self.ask_pull(PullAsk::Close(Box::new(target)), window, cx);
                }
            }
            PullEvent::Checkout(pull) => {
                let cwd = view.read(cx).folder().to_owned();
                self.checkout_pull(&cwd, pull, cx);
            }
            PullEvent::Commit(id) => {
                let key = diff::key(view.read(cx).folder(), &Source::Commit(id.clone()));
                self.open_document(key, window, cx);
            }
            PullEvent::Named => {
                let (key, title) = (view.read(cx).key(), view.read(cx).title().to_string());
                self.titles.insert(key, title);
                cx.notify();
            }
            PullEvent::SignIn => {
                self.files = true;
                self.files_view = super::FilesView::Pulls;
                self.refresh_pulls(false, cx);
                cx.notify();
            }
            PullEvent::SignedOut => self.find_login(cx),
        }
    }

    /// Attach a pane's view, a terminal, a file or a diff, on first use.
    pub(crate) fn mount(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        if is_document(key) {
            self.file_tab(key, window, cx);
        } else {
            self.attached(key, window, cx);
        }
    }

    /// Open a file as Sidebar & files says: in a tab here, or with the
    /// editor command.
    pub(crate) fn edit_file(
        &mut self,
        link: OpenFile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.settings.text("files.open_in") == "command" && !is_image(&link.path) {
            let template = self.settings.text("files.editor");
            match open::in_editor(&template, &link.path, link.line, link.column) {
                Ok(true) => {}
                Ok(false) => cx.open_with_system(&link.path),
                Err(error) => self.error = Some(error),
            }
            cx.notify();
            return;
        }
        self.open_file(
            &link.path,
            link.line,
            link.column,
            link.end_column,
            window,
            cx,
        );
    }

    /// Open a file in a tab of the space being shown, or focus the tab that
    /// has it, and put the caret or selection at the requested columns.
    pub(crate) fn open_file(
        &mut self,
        path: &Path,
        line: Option<u32>,
        column: Option<u32>,
        end_column: Option<u32>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let path: PathBuf = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
        let key = file_key(&path);
        self.open_document(key.clone(), window, cx);
        if let (Some(line), Some(view)) =
            (line, self.editors.get(&key).and_then(|tab| tab.view.file()))
        {
            view.update(cx, |view, cx| {
                view.go_to(line, column, end_column, window, cx)
            });
        }
        self.focus_pane(window, cx);
    }

    /// Open a file or diff not open yet as Sidebar & files says: in a new
    /// tab, or split off the focused pane when there is room for it. One
    /// already open is focused where it is.
    fn open_document(&mut self, key: String, window: &mut Window, cx: &mut Context<Self>) {
        let split = self.settings.text("files.open_as") == "split"
            && !self.tabs.iter().any(|tab| tab.contains(&key));
        if split && let Some(index) = self.active_tab() {
            let axis = self.new_pane_axis(cx);
            let tab = &self.tabs[index];
            let fits = tab.mode != Mode::Tiled
                || tab
                    .split_rect(axis)
                    .is_none_or(|rect| self.pane_fits(tab, rect, window, cx));
            if fits {
                self.tabs[index].split(key.clone(), axis);
            }
        }
        self.open(key, window, cx);
    }

    /// Whether a file pane has unsaved edits.
    pub(crate) fn unsaved(&self, key: &str, cx: &App) -> bool {
        self.editors.get(key).is_some_and(|tab| tab.view.dirty(cx))
    }

    /// Focus the visible pane, or the chrome when there is none.
    pub(crate) fn focus_pane(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(terminal) = &self.terminal {
            terminal.update(cx, |terminal, cx| terminal.focus(window, cx));
        } else if let Some(tab) = self.editors.get(&self.focus) {
            tab.view.focus(window, cx);
        } else {
            window.focus(&self.chrome_focus, cx);
        }
    }

    /// Whether the visible file pane has keyboard focus.
    pub(crate) fn file_focused(&self, window: &Window, cx: &App) -> bool {
        self.editors
            .get(&self.focus)
            .is_some_and(|tab| tab.view.focused(window, cx))
    }

    /// Ask first when closing would drop unsaved edits; true when it asked.
    pub(crate) fn ask_unsaved(
        &mut self,
        panes: &[String],
        closing: Closing,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let unsaved: Vec<String> = panes
            .iter()
            .filter(|pane| self.unsaved(pane, cx))
            .cloned()
            .collect();
        if unsaved.is_empty() {
            return self.ask_running(closing, window, cx);
        }
        self.show_dialog(Dialog::Unsaved(unsaved, closing), window, cx);
        true
    }

    /// Close the window, asking first about any file tab's unsaved edits.
    pub(crate) fn close_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let files: Vec<String> = self.editors.keys().cloned().collect();
        if !self.ask_unsaved(&files, Closing::Window, window, cx) {
            self.quit(cx);
        }
    }

    /// Save or drop the unsaved files, then close. A failed save keeps
    /// everything open.
    fn finish_unsaved(&mut self, save: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Dialog::Unsaved(files, closing)) = self.dialog.clone() else {
            return;
        };
        self.close_dialog(window, cx);
        if save {
            for key in &files {
                let Some(view) = self.editors.get(key).and_then(|tab| tab.view.file()) else {
                    continue;
                };
                if !view.update(cx, |view, cx| view.save_now(cx)) {
                    self.open(key.clone(), window, cx);
                    return;
                }
            }
        }
        if self.ask_running(closing.clone(), window, cx) {
            return;
        }
        self.perform_close(closing, window, cx);
    }

    /// Close what `closing` names, its sessions ended with it.
    pub(crate) fn perform_close(
        &mut self,
        closing: Closing,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match closing {
            Closing::Pane(pane) => {
                self.close_pane(&pane, window, cx);
                self.terminate(&[pane], cx);
            }
            Closing::Tabs(ids) => self.drop_tabs(&ids, window, cx),
            Closing::Window => self.quit(cx),
        }
        cx.notify();
    }

    pub(crate) fn unsaved_dialog(
        &self,
        files: &[String],
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let title = match files {
            [one] => format!(
                "Save changes to “{}”?",
                file_path(one)
                    .and_then(Path::file_name)
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default()
            ),
            many => format!("Save changes to {} files?", many.len()),
        };
        modal_panel("unsaved", DIALOG_WIDTH)
            .track_focus(&self.dialog_focus)
            .on_key_down(cx.listener(Self::unsaved_key))
            .child(self.dialog_header(title, cx))
            .children(files.iter().filter_map(|key| file_path(key)).map(|path| {
                div()
                    .px(zpx(space::S12))
                    .py(zpx(space::S8))
                    .flex()
                    .items_center()
                    .gap(zpx(space::S10))
                    .rounded(zpx(radius::MD))
                    .bg(token::raised())
                    .border(line())
                    .border_color(token::border())
                    .child(glyph(icon::FILE, size::ICON_SMALL, token::text_muted()))
                    .child(meta(paths::tilde(path)).min_w_0().truncate())
            }))
            .child(
                div()
                    .text_size(zpx(size::SMALL))
                    .text_color(token::text_muted())
                    .child("Edits that are not saved are lost when the tab closes."),
            )
            .child(
                div()
                    .mt(zpx(space::S4))
                    .flex()
                    .justify_end()
                    .gap(zpx(space::S8))
                    .child(
                        modal_button("unsaved-cancel", "Cancel", None).on_click(
                            cx.listener(|this, _, window, cx| this.close_dialog(window, cx)),
                        ),
                    )
                    .child(
                        modal_button("unsaved-discard", "Don’t save", None).on_click(cx.listener(
                            |this, _, window, cx| this.finish_unsaved(false, window, cx),
                        )),
                    )
                    .child(
                        modal_button("unsaved-save", "Save", Some(theme::token::Tone::Accent))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.finish_unsaved(true, window, cx)
                            })),
                    ),
            )
    }

    fn unsaved_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event.keystroke.key.as_str() {
            "escape" => self.close_dialog(window, cx),
            "enter" => self.finish_unsaved(true, window, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    pub(crate) fn save_files_under(&mut self, from: &Path, cx: &mut Context<Self>) -> bool {
        let views: Vec<Entity<FileView>> = self
            .editors
            .iter()
            .filter(|(key, _)| file_path(key).is_some_and(|path| path.starts_with(from)))
            .filter_map(|(_, tab)| tab.view.file().cloned())
            .collect();
        views
            .into_iter()
            .all(|view| !view.read(cx).dirty(cx) || view.update(cx, |view, cx| view.save_now(cx)))
    }

    pub(crate) fn follow_files(
        &mut self,
        from: &Path,
        to: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let panes = self
            .tabs
            .iter()
            .flat_map(|tab| tab.panes())
            .map(str::to_owned)
            .chain(self.editors.keys().cloned());
        let moved: std::collections::BTreeMap<String, String> = panes
            .filter_map(|key| {
                let new = file_key(&moved_path(file_path(&key)?, from, to)?);
                Some((key, new))
            })
            .collect();
        if moved.is_empty() {
            return;
        }
        let mounted: Vec<&String> = moved
            .iter()
            .filter(|(old, _)| self.editors.contains_key(*old))
            .map(|(_, new)| new)
            .collect();
        for (old, new) in &moved {
            self.rekey_file(old, new, cx);
        }
        for key in mounted {
            self.file_tab(key, window, cx);
        }
        self.persist_soon(cx);
        cx.notify();
    }

    pub(crate) fn close_files_under(
        &mut self,
        from: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let keys: std::collections::BTreeSet<String> = self
            .tabs
            .iter()
            .flat_map(|tab| tab.panes())
            .map(str::to_owned)
            .chain(self.editors.keys().cloned())
            .filter(|key| file_path(key).is_some_and(|path| path.starts_with(from)))
            .collect();
        if keys.is_empty() {
            return;
        }
        for key in &keys {
            self.places.remove(key);
            self.sources.remove(key);
            self.close_pane(key, window, cx);
        }
        self.persist_soon(cx);
        cx.notify();
    }

    fn rekey_file(&mut self, old: &str, new: &str, cx: &mut Context<Self>) {
        if let Some(place) = self.places.remove(old) {
            self.places.insert(new.to_owned(), place);
        }
        if let Some(place) = self.editors.remove(old).and_then(|tab| tab.view.place(cx)) {
            self.places.insert(new.to_owned(), place);
        }
        if self.sources.remove(old) {
            self.sources.insert(new.to_owned());
        }
        for tab in &mut self.tabs {
            tab.rename(old, new);
        }
        for pane in std::iter::once(&mut self.focus).chain(self.maximized.as_mut()) {
            if pane == old {
                *pane = new.to_owned();
            }
        }
    }

    /// Follow new font and theme settings in every file tab.
    pub(crate) fn restyle_files(&self, window: &Window, cx: &mut Context<Self>) {
        for tab in self.editors.values() {
            tab.view.restyle(&self.settings, window, cx);
        }
    }

    pub(crate) fn tools_removed(&self, window: &Window, cx: &mut Context<Self>) {
        for tab in self.editors.values() {
            if let Doc::File(view) = &tab.view {
                view.update(cx, |view, cx| view.tools_removed(window, cx));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{file_key, file_path, moved_path, remembered};
    use std::path::Path;

    #[test]
    fn a_moved_file_or_folder_carries_the_files_inside_it() {
        let at = |path: &str, from: &str, to: &str| {
            moved_path(Path::new(path), Path::new(from), Path::new(to))
        };
        assert_eq!(at("/p/a.rs", "/p/a.rs", "/p/b.rs"), Some("/p/b.rs".into()));
        assert_eq!(
            at("/p/src/main.rs", "/p/src", "/p/lib"),
            Some("/p/lib/main.rs".into())
        );
        assert_eq!(at("/p/srcx/main.rs", "/p/src", "/p/lib"), None);
        assert_eq!(at("/p/other.rs", "/p/a.rs", "/p/b.rs"), None);
    }

    #[test]
    fn file_keys_round_trip_and_sessions_are_not_files() {
        let path = Path::new("/home/me/a b/main.rs");
        assert_eq!(file_path(&file_key(path)), Some(path));
        assert_eq!(file_path("limora-1234"), None);
        // A relative path is no file key: it could be a session folder.
        assert_eq!(file_path("file:main.rs"), None);
        // A space reopens on its last session, never on a document.
        assert!(remembered("session-1"));
        assert!(!remembered("") && !remembered("file:/src/main.rs"));
    }
}
