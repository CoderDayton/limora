use super::{drag::DraggedFile, ops};
use crate::desktop::{
    shell::{Dialog, Shell},
    terminal::OpenFile,
    ui::{
        components::{
            Input, InputState, glyph, line, menu, menu_item, menu_separator, meta, modal_button,
            modal_panel, zpx,
        },
        paths,
        theme::{
            icon, radius, size, space,
            token::{self, Tone},
        },
    },
};
use gpui::{
    AppContext, ClipboardItem, Context, Entity, InteractiveElement, IntoElement, KeyDownEvent,
    ParentElement, Pixels, Point, StatefulInteractiveElement, Styled, Window, div,
};
use std::path::{Path, PathBuf};

const MENU_WIDTH: f32 = 272.;
const DIALOG_WIDTH: f32 = 460.;
const ERROR_SHOWN: std::time::Duration = std::time::Duration::from_secs(4);

#[derive(Clone)]
pub(crate) struct FileMenu {
    pub path: PathBuf,
    pub directory: bool,
    pub root: bool,
    pub at: Point<Pixels>,
}

#[derive(Clone, PartialEq)]
pub(crate) enum FileEditKind {
    Rename(PathBuf),
    New { parent: PathBuf, folder: bool },
}

#[derive(Clone, Debug, PartialEq)]
enum FileAction {
    New(PathBuf, bool),
    Copy(String),
    Duplicate(PathBuf),
    Open(PathBuf),
    Reveal(PathBuf),
    Rename(PathBuf),
    Trash(PathBuf),
}

struct MenuEntry {
    id: &'static str,
    icon: &'static str,
    text: &'static str,
    danger: bool,
    action: FileAction,
}

fn entry(
    id: &'static str,
    icon: &'static str,
    text: &'static str,
    action: FileAction,
) -> MenuEntry {
    MenuEntry {
        id,
        icon,
        text,
        danger: false,
        action,
    }
}

fn file_menu_items(open: &FileMenu, cwd: &Path) -> Vec<Vec<MenuEntry>> {
    let path = &open.path;
    let folder = if open.directory {
        path.clone()
    } else {
        path.parent().map(Path::to_path_buf).unwrap_or_default()
    };
    let create = vec![
        entry(
            "file-new",
            icon::FILE_ADD,
            "New file",
            FileAction::New(folder.clone(), false),
        ),
        entry(
            "folder-new",
            icon::FOLDER_ADD,
            "New folder",
            FileAction::New(folder.clone(), true),
        ),
    ];
    let full = FileAction::Copy(path.to_string_lossy().into_owned());
    if open.root {
        return vec![
            create,
            vec![
                entry("file-copy-path", icon::COPY, "Copy path", full),
                entry(
                    "file-reveal",
                    icon::REVEAL,
                    "Open in file manager",
                    FileAction::Reveal(folder),
                ),
            ],
        ];
    }
    let copy = vec![
        entry("file-copy-path", icon::COPY, "Copy path", full),
        entry(
            "file-copy-relative",
            icon::COPY,
            "Copy relative path",
            FileAction::Copy(ops::relative(path, cwd)),
        ),
        entry(
            "file-duplicate",
            icon::DUPLICATE,
            "Duplicate",
            FileAction::Duplicate(path.clone()),
        ),
    ];
    let mut open_with = Vec::new();
    if !open.directory {
        open_with.push(entry(
            "file-open",
            icon::FILE,
            "Open",
            FileAction::Open(path.clone()),
        ));
    }
    // TODO: add "Open in browser" here once the browser pane exists.
    let reveal = path.parent().map(Path::to_path_buf).unwrap_or(folder);
    open_with.push(entry(
        "file-reveal",
        icon::REVEAL,
        "Open containing folder",
        FileAction::Reveal(reveal),
    ));
    let change = vec![
        entry(
            "file-rename",
            icon::PENCIL,
            "Rename",
            FileAction::Rename(path.clone()),
        ),
        MenuEntry {
            danger: true,
            ..entry(
                "file-delete",
                icon::TRASH,
                "Move to trash…",
                FileAction::Trash(path.clone()),
            )
        },
    ];
    vec![create, copy, open_with, change]
}

pub(crate) struct FileEdit {
    pub kind: FileEditKind,
    pub input: Entity<InputState>,
    pub error: Option<String>,
}

impl Shell {
    pub(crate) fn open_file_menu(
        &mut self,
        path: PathBuf,
        directory: bool,
        root: bool,
        at: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.close_menus();
        self.file_menu = Some(FileMenu {
            path,
            directory,
            root,
            at,
        });
        cx.notify();
    }

    pub(crate) fn file_menu_popup(
        &self,
        open: &FileMenu,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let cwd = self.cwd().unwrap_or_default();
        let mut popup = menu("file-menu", MENU_WIDTH);
        for (group, items) in file_menu_items(open, &cwd).into_iter().enumerate() {
            if group > 0 {
                popup = popup.child(menu_separator());
            }
            for item in items {
                let action = item.action;
                popup = popup.child(
                    menu_item(item.id, item.icon, item.text, item.danger).on_click(cx.listener(
                        move |this, _, window, cx| {
                            this.file_menu = None;
                            this.run_file_action(action.clone(), window, cx);
                            cx.notify();
                        },
                    )),
                );
            }
        }
        popup
    }

    fn run_file_action(&mut self, action: FileAction, window: &mut Window, cx: &mut Context<Self>) {
        match action {
            FileAction::New(parent, folder) => self.start_new_entry(parent, folder, window, cx),
            FileAction::Copy(text) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
            FileAction::Duplicate(path) => {
                self.in_background(move || ops::duplicate(&path).map(drop), cx)
            }
            FileAction::Open(path) => self.open_entry(path, window, cx),
            FileAction::Reveal(folder) => cx.open_with_system(&folder),
            FileAction::Rename(path) => self.start_rename_entry(path, window, cx),
            FileAction::Trash(path) => self.show_dialog(Dialog::DeleteFile(path), window, cx),
        }
    }

    pub(crate) fn open_entry(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let link = OpenFile {
            path,
            line: None,
            column: None,
            end_column: None,
        };
        self.edit_file(link, window, cx);
    }

    fn start_new_entry(
        &mut self,
        parent: PathBuf,
        folder: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.cwd().as_ref() != Some(&parent) {
            self.expanded.insert(parent.clone());
            self.refresh(cx);
        }
        let hint = if folder { "Folder name" } else { "File name" };
        self.begin_file_edit(FileEditKind::New { parent, folder }, hint, "", window, cx);
        self.reveal_new_entry();
    }

    fn start_rename_entry(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.begin_file_edit(FileEditKind::Rename(path), "New name", &name, window, cx);
    }

    fn begin_file_edit(
        &mut self,
        kind: FileEditKind,
        hint: &'static str,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = cx.new(|cx| InputState::new(hint, window, cx));
        input.update(cx, |input, cx| input.set_text(text, cx));
        InputState::focus(&input, window, cx);
        self.files_error = None;
        self.file_edit = Some(FileEdit {
            kind,
            input,
            error: None,
        });
        cx.notify();
    }

    pub(crate) fn file_edit_input(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let edit = self.file_edit.as_ref()?;
        Some(
            Input::new(&edit.input)
                .invalid(edit.error.is_some())
                .h(zpx(size::ROW - 6.))
                .flex_1()
                .on_key_down(cx.listener(Self::file_edit_key)),
        )
    }

    pub(crate) fn editing_entry(&self, path: &Path) -> bool {
        matches!(
            &self.file_edit,
            Some(FileEdit { kind: FileEditKind::Rename(at), .. }) if at == path
        )
    }

    pub(crate) fn new_entry_under(&self) -> Option<(PathBuf, bool)> {
        match &self.file_edit.as_ref()?.kind {
            FileEditKind::New { parent, folder } => Some((parent.clone(), *folder)),
            FileEditKind::Rename(_) => None,
        }
    }

    fn file_edit_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event.keystroke.key.as_str() {
            "escape" => self.cancel_file_edit(window, cx),
            "enter" => self.commit_file_edit(window, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    pub(crate) fn cancel_file_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.file_edit.take().is_some() {
            self.focus_pane(window, cx);
            cx.notify();
        }
    }

    fn commit_file_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = self.file_edit.as_mut() else {
            return;
        };
        let name = edit.input.read(cx).text();
        let kind = edit.kind.clone();
        let made = match &kind {
            FileEditKind::Rename(path) => self
                .move_entry(path, window, cx, |path| ops::rename(path, &name).map(Some))
                .map(|moved| moved.unwrap_or_else(|| path.clone())),
            FileEditKind::New { parent, folder } => ops::create(parent, &name, *folder),
        };
        match made {
            Ok(path) => {
                self.file_edit = None;
                self.refresh(cx);
                if matches!(kind, FileEditKind::New { folder: false, .. }) {
                    self.open_entry(path, window, cx);
                } else {
                    self.focus_pane(window, cx);
                }
            }
            Err(error) => {
                if let Some(edit) = self.file_edit.as_mut() {
                    edit.error = Some(error);
                }
            }
        }
        cx.notify();
    }

    fn move_entry(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
        act: impl FnOnce(&Path) -> ops::Outcome<Option<PathBuf>>,
    ) -> ops::Outcome<Option<PathBuf>> {
        let from = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
        if !self.save_files_under(&from, cx) {
            return Err("Could not save its open tab first, so it was not moved.".into());
        }
        let Some(target) = act(path)? else {
            return Ok(None);
        };
        self.rekey_expanded(path, &target);
        let to = std::fs::canonicalize(&target).unwrap_or_else(|_| target.clone());
        self.follow_files(&from, &to, window, cx);
        Ok(Some(target))
    }

    pub(crate) fn file_edit_error(&self) -> Option<String> {
        self.file_edit
            .as_ref()
            .and_then(|edit| edit.error.clone())
            .or_else(|| self.files_error.clone())
    }

    pub(crate) fn drop_into(
        &mut self,
        file: &DraggedFile,
        folder: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if file.commit.is_some() || file.path == folder {
            return;
        }
        let moved = self
            .move_entry(&file.path, window, cx, |path| ops::move_into(path, &folder))
            .map(|_| ());
        if moved.is_ok() && folder != self.cwd().unwrap_or_default() {
            self.expanded.insert(folder);
        }
        self.after_file_change(moved, cx);
    }

    fn rekey_expanded(&mut self, from: &Path, to: &Path) {
        let inside: Vec<PathBuf> = self
            .expanded
            .iter()
            .filter(|open| open.starts_with(from))
            .cloned()
            .collect();
        for old in inside {
            self.expanded.remove(&old);
            let rest = old.strip_prefix(from).unwrap_or(Path::new(""));
            self.expanded.insert(if rest.as_os_str().is_empty() {
                to.to_path_buf()
            } else {
                to.join(rest)
            });
        }
    }

    fn after_file_change(&mut self, done: ops::Outcome<()>, cx: &mut Context<Self>) {
        self.files_error = done.err();
        if let Some(shown) = self.files_error.clone() {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(ERROR_SHOWN).await;
                let _ = this.update(cx, |this, cx| {
                    if this.files_error.as_ref() == Some(&shown) {
                        this.files_error = None;
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        self.refresh(cx);
        cx.notify();
    }

    pub(crate) fn delete_file_dialog(
        &self,
        path: &Path,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let target = path.to_path_buf();
        modal_panel("delete-file", DIALOG_WIDTH)
            .track_focus(&self.dialog_focus)
            .on_key_down(cx.listener(Self::delete_file_key))
            .child(self.dialog_header(format!("Move “{name}” to the trash?"), cx))
            .child(
                div()
                    .px(zpx(space::S12))
                    .py(zpx(space::S10))
                    .flex()
                    .items_center()
                    .gap(zpx(space::S10))
                    .rounded(zpx(radius::MD))
                    .bg(token::raised())
                    .border(line())
                    .border_color(token::border())
                    .child(glyph(
                        if path.is_dir() {
                            icon::FOLDER
                        } else {
                            icon::FILE
                        },
                        size::ICON_SMALL,
                        token::text_muted(),
                    ))
                    .child(meta(paths::tilde(path)).min_w_0().truncate()),
            )
            .child(
                div()
                    .text_size(zpx(size::SMALL))
                    .text_color(token::text_muted())
                    .child("You can restore it from the trash."),
            )
            .child(
                div()
                    .mt(zpx(space::S4))
                    .flex()
                    .justify_end()
                    .gap(zpx(space::S8))
                    .child(
                        modal_button("delete-cancel", "Cancel", None).on_click(
                            cx.listener(|this, _, window, cx| this.close_dialog(window, cx)),
                        ),
                    )
                    .child(
                        modal_button("delete-confirm", "Move to trash", Some(Tone::Danger))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.trash_entry(target.clone(), window, cx)
                            })),
                    ),
            )
    }

    fn delete_file_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event.keystroke.key.as_str() {
            "escape" => self.close_dialog(window, cx),
            "enter" => {
                if let Some(Dialog::DeleteFile(path)) = self.dialog.clone() {
                    self.trash_entry(path, window, cx);
                }
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    fn trash_entry(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.close_dialog(window, cx);
        let from = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        if !self.save_files_under(&from, cx) {
            let why = "Could not save its open tab first, so it was not moved to the trash.";
            self.after_file_change(Err(why.into()), cx);
            return;
        }
        self.expanded.retain(|open| !open.starts_with(&path));
        cx.spawn_in(window, async move |this, cx| {
            let done = cx
                .background_executor()
                .spawn(async move { ops::trash(&path) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                if done.is_ok() {
                    this.close_files_under(&from, window, cx);
                }
                this.after_file_change(done, cx);
            });
        })
        .detach();
    }

    fn in_background(
        &mut self,
        work: impl FnOnce() -> ops::Outcome<()> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            let done = cx.background_executor().spawn(async move { work() }).await;
            let _ = this.update(cx, |this, cx| this.after_file_change(done, cx));
        })
        .detach();
    }

    pub(crate) fn drop_hidden_file_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = self.file_edit.as_ref() else {
            return;
        };
        let place = match &edit.kind {
            FileEditKind::Rename(path) => path,
            FileEditKind::New { parent, .. } => parent,
        };
        let shown = self.files_view == super::FilesView::Files
            && !self.find.active()
            && self.cwd().is_some_and(|cwd| place.starts_with(cwd));
        if !shown {
            let focused = edit.input.read(cx).focused(window);
            self.file_edit = None;
            if focused {
                self.focus_pane(window, cx);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(path: &str, directory: bool, root: bool) -> FileMenu {
        FileMenu {
            path: PathBuf::from(path),
            directory,
            root,
            at: Point::default(),
        }
    }

    fn ids(groups: &[Vec<MenuEntry>]) -> Vec<Vec<&'static str>> {
        groups
            .iter()
            .map(|group| group.iter().map(|item| item.id).collect())
            .collect()
    }

    #[test]
    fn a_file_creates_beside_itself_and_copies_its_relative_path() {
        let groups = file_menu_items(&at("/w/p/src/a.rs", false, false), Path::new("/w/p"));
        assert_eq!(
            groups[0][0].action,
            FileAction::New("/w/p/src".into(), false)
        );
        assert_eq!(groups[1][1].action, FileAction::Copy("src/a.rs".into()));
        assert_eq!(
            groups[2][0].action,
            FileAction::Open("/w/p/src/a.rs".into())
        );
        assert_eq!(groups[2][1].action, FileAction::Reveal("/w/p/src".into()));
        assert!(groups[3][1].danger);
    }

    #[test]
    fn a_folder_creates_inside_itself_and_has_no_open() {
        let groups = file_menu_items(&at("/w/p/src", true, false), Path::new("/w/p"));
        assert_eq!(
            groups[0][1].action,
            FileAction::New("/w/p/src".into(), true)
        );
        assert_eq!(ids(&groups)[2], ["file-reveal"]);
        assert_eq!(groups[2][0].action, FileAction::Reveal("/w/p".into()));
    }

    #[test]
    fn the_root_cannot_be_renamed_moved_or_trashed() {
        let groups = file_menu_items(&at("/w/p", true, true), Path::new("/w/p"));
        assert_eq!(
            ids(&groups),
            [
                vec!["file-new", "folder-new"],
                vec!["file-copy-path", "file-reveal"]
            ]
        );
    }
}
