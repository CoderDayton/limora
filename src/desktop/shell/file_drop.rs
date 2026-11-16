use super::{Shell, file_tabs, file_tabs::Doc, tab_drag::TabDrop};
use crate::desktop::{diff_view, file_drag::DraggedFile, git_diff::Source};
use gpui::{Context, DragMoveEvent, Window};
use std::path::{Path, PathBuf};

impl Shell {
    /// A drag of `path` that opens the diff of `source` at it.
    pub(super) fn diff_drag(&self, path: &Path, source: Source) -> DraggedFile {
        DraggedFile {
            path: path.to_owned(),
            directory: false,
            diff: self.cwd().map(|cwd| diff_view::key(&cwd, &source)),
            commit: None,
        }
    }

    /// The pane a dragged file would open as: its diff, or the file.
    fn dropped_key(dragged: &DraggedFile) -> Option<String> {
        if dragged.directory {
            return None;
        }
        Some(dragged.diff.clone().unwrap_or_else(|| {
            let path: PathBuf =
                std::fs::canonicalize(&dragged.path).unwrap_or_else(|_| dragged.path.clone());
            file_tabs::file_key(&path)
        }))
    }

    pub(super) fn drag_file_over_tab(
        &mut self,
        key: u64,
        event: &DragMoveEvent<DraggedFile>,
        cx: &mut Context<Self>,
    ) {
        let position = event.event.position;
        if !event.bounds.contains(&position) {
            return;
        }
        self.mark_file_drop(key, position.x > event.bounds.center().x, cx);
    }

    pub(super) fn drag_file_past_tabs(
        &mut self,
        event: &DragMoveEvent<DraggedFile>,
        cx: &mut Context<Self>,
    ) {
        if !event.bounds.contains(&event.event.position) {
            return;
        }
        if let Some(last) = self.space_tabs().last().map(|&index| self.tabs[index].id) {
            self.mark_file_drop(last, true, cx);
        }
    }

    pub(super) fn drag_file_off_strip(
        &mut self,
        event: &DragMoveEvent<DraggedFile>,
        cx: &mut Context<Self>,
    ) {
        if !event.bounds.contains(&event.event.position)
            && self.tab_drop.is_some_and(|drop| drop.source.is_none())
        {
            self.tab_drop = None;
            cx.notify();
        }
    }

    fn mark_file_drop(&mut self, target: u64, after: bool, cx: &mut Context<Self>) {
        let drop = Some(TabDrop {
            source: None,
            target,
            after,
        });
        if self.tab_drop != drop {
            self.tab_drop = drop;
            cx.notify();
        }
    }

    pub(super) fn drop_file_on_strip(
        &mut self,
        dragged: &DraggedFile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let beside = self
            .tab_drop
            .take()
            .filter(|drop| drop.source.is_none())
            .map(|drop| (drop.target, drop.after));
        if dragged.directory {
            self.start_in(dragged.path.clone(), beside, window, cx);
            cx.notify();
            return;
        }
        let Some(key) = Self::dropped_key(dragged) else {
            return;
        };
        let shown = self.tabs.iter().any(|tab| tab.contains(&key));
        let existed = self.editors.contains_key(&key);
        self.open(key.clone(), window, cx);
        if !shown {
            self.put_tab_beside(&key, beside);
        }
        if let (Some(_), None, Some(Doc::Diff(view))) = (
            dragged.diff.as_ref(),
            dragged.commit.as_ref(),
            self.editors.get(&key).map(|tab| &tab.view),
        ) {
            // A diff already open shows the tree as it is now.
            let path = dragged.path.clone();
            view.update(cx, |view, cx| {
                if existed {
                    view.reload(cx);
                }
                view.reveal(path, cx)
            });
        }
        cx.notify();
    }
}
