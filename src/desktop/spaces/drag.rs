//! Reordering spaces by dragging them in the sidebar, or with the menu's Move
//! up and Move down.
use crate::desktop::{
    shell::Shell,
    spaces,
    ui::{
        components::{line, zpx},
        theme::{
            self, radius, size, space,
            token::{self, Tone},
        },
    },
    workspace::Space,
};
use gpui::{
    App, AppContext, Context, Div, DragMoveEvent, FontWeight, InteractiveElement, IntoElement,
    ParentElement, Pixels, Point, Render, Stateful, StatefulInteractiveElement, Styled, WeakEntity,
    Window, div, prelude::FluentBuilder,
};
use std::path::{Path, PathBuf};

/// The space being dragged; GPUI draws it under the pointer.
#[derive(Clone)]
pub(crate) struct DraggedSpace {
    pub path: PathBuf,
    name: String,
    letters: String,
    icon: Option<String>,
}

/// Where a dragged space would land: before the space at `index`, or after
/// it when `after`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct DropSpot {
    pub index: usize,
    pub after: bool,
}

/// A drag in progress.
pub(crate) struct SpaceDrag {
    pub source: PathBuf,
    pub spot: Option<DropSpot>,
}

impl Render for DraggedSpace {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(zpx(size::SIDEBAR - 32.))
            .h(zpx(size::SPACE_ROW))
            .px(zpx(space::S10))
            .flex()
            .items_center()
            .gap(zpx(space::S12))
            .rounded(zpx(radius::MD))
            .bg(token::raised())
            .border(line())
            .border_color(token::focus())
            .shadow_lg()
            .opacity(0.95)
            .font_family(theme::look::font())
            .font_weight(theme::look::weight())
            .text_size(zpx(size::BODY))
            .text_color(token::text())
            .child(crate::desktop::sidebar::space_badge(
                &self.name,
                &self.letters,
                self.icon.as_deref(),
                crate::desktop::sidebar::TILE,
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .child(self.name.clone()),
            )
    }
}

impl Shell {
    /// Let `row` start dragging `space`; not while a name is being edited.
    pub(crate) fn drag_source(
        &self,
        row: Stateful<Div>,
        space: &Space,
        letters: &str,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let shell = cx.entity().downgrade();
        let letters = letters.to_owned();
        row.when(self.renaming.is_none(), |row| {
            row.on_drag(
                Self::dragged_space(&space.path, &space.name, letters, space.icon.clone()),
                move |dragged, _, _, cx| Self::drag_preview(shell.clone(), dragged, cx),
            )
        })
    }

    /// Make a space's row or card a drop target: it dims while dragged, and
    /// a line shows where a drop lands.
    pub(crate) fn drop_target(
        &self,
        row: Stateful<Div>,
        index: usize,
        space: &Space,
        gap: f32,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let drag = self.space_drag(cx);
        let source = drag.is_some_and(|drag| drag.source == space.path);
        let mark = drag
            .and_then(|drag| drag.spot.filter(|spot| self.moves(&drag.source, *spot)))
            .filter(|spot| spot.index == index)
            .map(|spot| spot.after);
        row.when(source, |row| row.opacity(0.4))
            .when_some(mark, |row, after| {
                // A bar with a ringed end, thick enough to find at a glance.
                let mark = div()
                    .absolute()
                    .left(zpx(8.))
                    .right(zpx(2.))
                    .h(zpx(3.))
                    .rounded(zpx(radius::Radius(1.5)))
                    .bg(Tone::Accent.solid())
                    .child(
                        div()
                            .absolute()
                            .left(zpx(-8.))
                            .top(zpx(-3.))
                            .size(zpx(9.))
                            .rounded_full()
                            .bg(token::chrome())
                            .border(zpx(2.))
                            .border_color(Tone::Accent.solid()),
                    );
                let offset = -(gap + 3.) / 2.;
                row.child(if after {
                    mark.bottom(zpx(offset))
                } else {
                    mark.top(zpx(offset))
                })
            })
            .on_drag_move(
                cx.listener(move |this, event, _, cx| this.drag_over_space(index, event, cx)),
            )
    }

    /// Whether dropping `source` at `spot` changes the order; a spot right
    /// next to the source does not, and shows no mark.
    fn moves(&self, source: &Path, spot: DropSpot) -> bool {
        let Some(from) = self.snapshot.spaces.iter().position(|s| s.path == source) else {
            return false;
        };
        let to = spot.index + usize::from(spot.after);
        to != from && to != from + 1
    }

    /// The drag that is still under way; one that ended without a drop is
    /// ignored until the next starts.
    pub(crate) fn space_drag(&self, cx: &App) -> Option<&SpaceDrag> {
        self.space_drag.as_ref().filter(|_| cx.has_active_drag())
    }

    /// Start dragging a space: remember it, so its row dims and its tabs
    /// list collapses, and build the preview that follows the pointer.
    pub(crate) fn drag_preview(
        shell: WeakEntity<Self>,
        dragged: &DraggedSpace,
        cx: &mut App,
    ) -> gpui::Entity<DraggedSpace> {
        let source = dragged.path.clone();
        let _ = shell.update(cx, |this, cx| {
            this.space_menu = None;
            this.space_drag = Some(SpaceDrag { source, spot: None });
            cx.notify();
        });
        let dragged = dragged.clone();
        cx.new(|_| dragged)
    }

    pub(crate) fn dragged_space(
        path: &Path,
        name: &str,
        letters: String,
        icon: Option<String>,
    ) -> DraggedSpace {
        DraggedSpace {
            path: path.to_path_buf(),
            name: name.to_owned(),
            letters,
            icon,
        }
    }

    /// Track the drop spot while the pointer is over the space at `index`:
    /// its top half drops before it, the bottom half after.
    pub(crate) fn drag_over_space(
        &mut self,
        index: usize,
        event: &DragMoveEvent<DraggedSpace>,
        cx: &mut Context<Self>,
    ) {
        let position: Point<Pixels> = event.event.position;
        if !event.bounds.contains(&position) {
            return;
        }
        let after = position.y > event.bounds.center().y;
        let spot = Some(DropSpot { index, after });
        if let Some(drag) = &mut self.space_drag
            && drag.spot != spot
        {
            drag.spot = spot;
            cx.notify();
        }
    }

    /// Over the list's heading, above the first space, a drop goes first.
    pub(crate) fn drag_above_spaces(
        &mut self,
        event: &DragMoveEvent<DraggedSpace>,
        cx: &mut Context<Self>,
    ) {
        if self.snapshot.spaces.is_empty() || !event.bounds.contains(&event.event.position) {
            return;
        }
        let spot = Some(DropSpot {
            index: 0,
            after: false,
        });
        if let Some(drag) = &mut self.space_drag
            && drag.spot != spot
        {
            drag.spot = spot;
            cx.notify();
        }
    }

    /// In the empty list area below the last space, a drop goes to the end.
    pub(crate) fn drag_below_spaces(
        &mut self,
        event: &DragMoveEvent<DraggedSpace>,
        cx: &mut Context<Self>,
    ) {
        let Some(last) = self.snapshot.spaces.len().checked_sub(1) else {
            return;
        };
        if event.bounds.contains(&event.event.position) {
            let spot = Some(DropSpot {
                index: last,
                after: true,
            });
            if let Some(drag) = &mut self.space_drag
                && drag.spot != spot
            {
                drag.spot = spot;
                cx.notify();
            }
        }
    }

    /// Drop the dragged space at the tracked spot.
    pub(crate) fn drop_space(&mut self, dragged: &DraggedSpace, cx: &mut Context<Self>) {
        let spot = self.space_drag.take().and_then(|drag| drag.spot);
        let Some(DropSpot { index, after }) = spot else {
            cx.notify();
            return;
        };
        let before = self
            .snapshot
            .spaces
            .get(index + usize::from(after))
            .map(|space| space.path.clone());
        self.move_space(dragged.path.clone(), before, cx);
    }

    /// Move a space one place up or down.
    pub(crate) fn nudge_space(&mut self, path: PathBuf, down: bool, cx: &mut Context<Self>) {
        self.space_menu = None;
        let spaces = &self.snapshot.spaces;
        let Some(index) = spaces.iter().position(|space| space.path == path) else {
            return;
        };
        let before = if down {
            match spaces.get(index + 2) {
                Some(space) => Some(space.path.clone()),
                None if index + 1 < spaces.len() => None,
                None => return,
            }
        } else {
            match index.checked_sub(1) {
                Some(above) => Some(spaces[above].path.clone()),
                None => return,
            }
        };
        self.move_space(path, before, cx);
    }

    /// Reorder at once, then save; the next refresh reads the saved order.
    fn move_space(&mut self, path: PathBuf, before: Option<PathBuf>, cx: &mut Context<Self>) {
        spaces::move_before(
            &mut self.snapshot.spaces,
            |space| &space.path,
            &path,
            before.as_deref(),
        );
        let root = self.root.clone();
        cx.spawn(async move |this, cx| {
            let saved = cx
                .background_executor()
                .spawn(async move { spaces::reorder(&root, &path, before.as_deref()) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Err(error) = saved {
                    this.error = Some(format!("Reorder not saved: {error:#}"));
                }
                this.refresh(cx);
            });
        })
        .detach();
        cx.notify();
    }
}
