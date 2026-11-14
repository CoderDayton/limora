//! Files dragged from the Files panel onto a pane's edge open beside it, as
//! a pane is moved: a file in an editor (or an image), a changed file as its
//! diff. Over the middle of a terminal the path is typed, as before.
use super::{
    Shell, file_tabs,
    panes::{DropZone, PaneDrop},
    tabs::Mode,
};
use crate::desktop::{
    diff_view,
    file_drag::DraggedFile,
    git_diff::Source,
    theme::{self, color},
};
use gpui::{Context, DragMoveEvent, InteractiveElement, IntoElement, Styled, Window, div};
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

    /// Track the edge of the pane a dragged file is over; a drop there
    /// splits it. The middle is left to the pane (a terminal types it).
    pub(super) fn drag_file_over_pane(
        &mut self,
        target: &str,
        event: &DragMoveEvent<DraggedFile>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if !event.bounds.contains(&event.event.position) {
            // Leaving this pane ends its drop, so no cover or preview
            // outlives the drag.
            if self
                .pane_drop
                .as_ref()
                .is_some_and(|drop| drop.file && drop.target == target)
            {
                self.pane_drop = None;
                cx.notify();
            }
            return;
        }
        let key = Self::dropped_key(event.drag(cx));
        let tab = self.active_tab().map(|index| &self.tabs[index]);
        let spot = match (tab, key) {
            (Some(tab), Some(key))
                if tab.mode == Mode::Tiled
                    && self.settings.flag("panes.edge_split")
                    && key != target =>
            {
                let zone = DropZone::at(event.bounds, event.event.position);
                zone.split()
                    .and_then(|(axis, before)| {
                        // One already in this tab moves; one from anywhere
                        // else is new here.
                        if tab.contains(&key) {
                            tab.place_rect(&key, target, axis, before)
                        } else {
                            tab.insert_rect(&key, target, axis, before)
                        }
                    })
                    .filter(|rect| self.pane_fits(tab, *rect, window, cx))
                    .map(|rect| PaneDrop {
                        target: target.to_owned(),
                        zone,
                        rect: Some(rect),
                        file: true,
                    })
            }
            _ => None,
        };
        if self.pane_drop != spot {
            self.pane_drop = spot;
            cx.notify();
        }
    }

    /// The pane a file drop would split now, if it is `selector`.
    pub(super) fn file_split_over(&self, selector: &str, cx: &gpui::App) -> Option<String> {
        self.pane_drop
            .as_ref()
            .filter(|drop| drop.file && drop.target == selector && drop.zone != DropZone::Swap)
            .filter(|_| cx.has_active_drag())
            .map(|drop| drop.target.clone())
    }

    /// A cover over the pane while a file would split it: it takes the drop.
    pub(super) fn file_split_cover(
        &self,
        target: String,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .id("file-split-cover")
            .absolute()
            .inset_0()
            .occlude()
            .bg(color(theme::ACCENT).opacity(0.04))
            .on_drop(cx.listener(move |this, dragged: &DraggedFile, window, cx| {
                this.drop_file_on_pane(dragged, &target, window, cx)
            }))
    }

    fn drop_file_on_pane(
        &mut self,
        dragged: &DraggedFile,
        target: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let drop = self
            .pane_drop
            .take()
            .filter(|drop| drop.file && drop.target == target);
        let (Some(drop), Some(key), Some(index)) =
            (drop, Self::dropped_key(dragged), self.active_tab())
        else {
            cx.notify();
            return;
        };
        let Some((axis, before)) = drop.zone.split() else {
            cx.notify();
            return;
        };
        let id = self.tabs[index].id;
        let tab = &mut self.tabs[index];
        let placed = if tab.contains(&key) {
            tab.place_beside(&key, target, axis, before)
        } else {
            tab.insert_beside(key.clone(), target, axis, before)
        };
        if placed {
            // Open in another tab: it leaves that tab for this one, and
            // is no longer maximized there.
            if let Some(other) = self
                .tabs
                .iter()
                .position(|tab| tab.id != id && tab.contains(&key))
            {
                if !self.tabs[other].remove(&key) {
                    self.tabs.remove(other);
                }
                if self.maximized.as_deref() == Some(key.as_str()) {
                    self.maximized = None;
                }
            }
            let existed = self.editors.contains_key(&key);
            self.mount(&key, window, cx);
            self.open(key.clone(), window, cx);
            if let (Some(_), None, Some(file_tabs::Doc::Diff(view))) = (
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
            self.reveal_pane();
        }
        cx.notify();
    }
}
