//! Reordering tabs by dragging them along the strip. Pinned tabs stay ahead
//! of the rest; see [`tabs::move_tab`].
use super::Tab;
use crate::desktop::{
    files::drag::DraggedFile,
    shell::Shell,
    tabs,
    terminal::card::{tab_face, tab_label},
    ui::{
        components::{count_badge, dot, glyph, zpx},
        theme::{
            self, icon, radius, size,
            token::{self, Tone},
        },
    },
};
use gpui::{
    App, AppContext, Context, DragMoveEvent, InteractiveElement, IntoElement, ParentElement,
    Render, Stateful, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
};

/// The tab being dragged, by id; drops and drag-moves carry it.
#[derive(Clone)]
pub(crate) struct DraggedTab {
    pub(crate) id: u64,
}

/// The tab under the pointer during a drag, drawn exactly as it sits in the
/// strip. Built when the drag starts, not on every render.
pub(crate) struct TabPreview {
    /// `None` when the tab was gone by the time the drag began.
    tab: Option<Tab>,
    active: bool,
    name: String,
    unsaved: bool,
    light: Option<gpui::Hsla>,
}

impl Render for TabPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        // The strip's fill behind it, so it reads as it does there.
        div()
            .rounded(zpx(radius::MD))
            .bg(token::pane())
            .font_family(theme::look::font())
            .font_weight(theme::look::weight())
            .children(self.tab.as_ref().map(|tab| {
                let count = tab.panes().len();
                // The pin, or the close button an active tab always shows.
                let trailing = if tab.pinned {
                    Some(icon::PIN)
                } else {
                    self.active.then_some(icon::CLOSE)
                };
                tab_face(tab, self.active)
                    .child(tab_label(self.name.clone(), self.active, self.unsaved))
                    .children(self.light.map(|tint| dot(tint).size(zpx(7.))))
                    .when(count > 1, |tab| tab.child(count_badge(count, None)))
                    .children(trailing.map(|trailing| {
                        div()
                            .size(zpx(size::ICON_SMALL + 4.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(glyph(trailing, size::ICON_SMALL, token::text_faint()))
                    }))
            }))
    }
}

impl Shell {
    pub(crate) fn put_tab_beside(&mut self, pane: &str, beside: Option<(u64, bool)>) {
        let Some((target, after)) = beside else {
            return;
        };
        let lone = self
            .tabs
            .iter()
            .find(|tab| tab.panes() == [pane])
            .map(|tab| tab.id);
        if let Some(id) = lone {
            tabs::move_tab(&mut self.tabs, id, target, after);
        }
    }

    /// The drag preview for tab `id`, as it looks in the strip now.
    fn tab_preview(&self, id: u64, cx: &App) -> Option<TabPreview> {
        let index = self.tabs.iter().position(|tab| tab.id == id)?;
        let tab = &self.tabs[index];
        Some(TabPreview {
            tab: Some(tab.clone()),
            active: tab.contains(&self.focus),
            name: self.pane_title(&tab.focus),
            unsaved: self.unsaved(&tab.focus, cx),
            light: self.tab_light(index, cx),
        })
    }

    /// Make the tab at `index` draggable and a drop target: it dims while
    /// dragged, and a bar shows which side a drop lands.
    pub(crate) fn tab_drag_target(
        &self,
        element: Stateful<gpui::Div>,
        index: usize,
        cx: &mut Context<Self>,
    ) -> Stateful<gpui::Div> {
        let key = self.tabs[index].id;
        let dragging = cx.has_active_drag();
        let source = dragging && self.tab_drop.is_some_and(|drop| drop.source == Some(key));
        let mark = self
            .tab_drop
            .filter(|drop| dragging && drop.target == key && drop.source != Some(key))
            .map(|drop| {
                let strip = self.space_tabs();
                let end = if drop.after {
                    strip.last()
                } else {
                    strip.first()
                };
                (drop.after, end == Some(&index))
            });
        let shell = cx.entity().downgrade();
        element
            .when(self.renaming.is_none(), |element| {
                element.on_drag(
                    DraggedTab { id: key },
                    move |dragged, _, _, cx: &mut App| {
                        let source = dragged.id;
                        let preview = shell
                            .update(cx, |this, cx| {
                                this.tab_menu = None;
                                this.tab_drop = Some(TabDrop {
                                    source: Some(source),
                                    target: source,
                                    after: false,
                                });
                                cx.notify();
                                this.tab_preview(source, cx)
                            })
                            .ok()
                            .flatten();
                        cx.new(|_| {
                            preview.unwrap_or(TabPreview {
                                tab: None,
                                active: false,
                                name: String::new(),
                                unsaved: false,
                                light: None,
                            })
                        })
                    },
                )
            })
            .when(source, |element| element.opacity(0.4))
            .when_some(mark, |element, (after, end)| {
                element.child(drop_bar(after, end))
            })
            .on_drag_move(
                cx.listener(move |this, event: &DragMoveEvent<DraggedTab>, _, cx| {
                    let position = event.event.position;
                    if !event.bounds.contains(&position) {
                        return;
                    }
                    let after = position.x > event.bounds.center().x;
                    // Back on the strip: no pane drop is pending.
                    if this.pane_drop.take().is_some() {
                        cx.notify();
                    }
                    if let Some(drop) = &mut this.tab_drop
                        && (drop.target, drop.after) != (key, after)
                    {
                        drop.target = key;
                        drop.after = after;
                        cx.notify();
                    }
                }),
            )
            .on_drag_move(
                cx.listener(move |this, event: &DragMoveEvent<DraggedFile>, _, cx| {
                    this.drag_file_over_tab(key, event, cx)
                }),
            )
            .on_drop(cx.listener(move |this, dragged: &DraggedTab, _, cx| {
                let tracked = this.tab_drop.take().filter(|drop| drop.target == key);
                // Without a drag-move over this tab, land on the side the
                // tab was dragged towards.
                let after = tracked.map_or_else(
                    || {
                        let at = |id| this.tabs.iter().position(|tab| tab.id == id);
                        at(dragged.id) < at(key)
                    },
                    |drop| drop.after,
                );
                tabs::move_tab(&mut this.tabs, dragged.id, key, after);
                cx.notify();
            }))
    }
}

fn drop_bar(after: bool, end: bool) -> gpui::Div {
    let bar = div()
        .absolute()
        .top(zpx(4.))
        .bottom(zpx(4.))
        .w(zpx(2.))
        .rounded(zpx(radius::Radius(1.)))
        .bg(Tone::Accent.solid());
    let offset = zpx(if end { 0. } else { -3. });
    if after {
        bar.right(offset)
    } else {
        bar.left(offset)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct TabDrop {
    pub source: Option<u64>,
    pub target: u64,
    pub after: bool,
}
