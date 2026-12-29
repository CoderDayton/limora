//! The window layout: docked side panels and the terminal card in a row
//! above the status bar. The sidebar and
//! Files are dragged wider or narrower by their inner edge.
use super::{Shell, state};
use crate::desktop::{
    bench,
    sidebar::help,
    status_bar,
    ui::{
        components::{Tooltip, dismiss_layer, icon_button, line, menu_at, zpx},
        theme::{self, size, token},
    },
};
use gpui::{
    AnyElement, AppContext, Context, DragMoveEvent, InteractiveElement, IntoElement, ParentElement,
    Render, StatefulInteractiveElement, Styled, Window, deferred, div, prelude::FluentBuilder,
};

/// A side panel edge being dragged. Nothing follows the pointer.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum DraggedEdge {
    Sidebar,
    Files,
}

impl Render for DraggedEdge {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

impl Shell {
    /// `text` with the shortcut set under `key` in Settings.
    pub(crate) fn key_tip(&self, text: &'static str, key: &str) -> Tooltip {
        Tooltip::new(text).keys(self.settings.text(key))
    }

    /// An [`icon_button`] that runs `action` on the shell when clicked.
    pub(crate) fn action_button(
        &self,
        id: &'static str,
        icon: &'static str,
        tooltip: impl Into<Tooltip>,
        cx: &mut Context<Self>,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> impl IntoElement {
        icon_button(id, icon)
            .tooltip(tooltip)
            .on_click(cx.listener(move |this, _, window, cx| action(this, window, cx)))
    }

    /// A side panel with a grip over the gap at its inner edge. A double
    /// click on the grip restores the default width.
    /// Whether a panel sits left of the terminals. Moving the sidebar to
    /// the right puts the files panel on the left.
    fn menu_backdrop(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let shell = cx.entity().downgrade();
        dismiss_layer("menu-backdrop", move |window, cx| {
            let pressed = window.mouse_position();
            let _ = shell.update(cx, |this, cx| {
                if !this.menu_opened_at(pressed) {
                    let refocus = this.branch_menu.is_some() || this.changes_menu.is_some();
                    this.close_menus();
                    if refocus {
                        this.focus_pane(window, cx);
                    }
                    cx.notify();
                }
            });
        })
    }

    pub(crate) fn on_left(&self, edge: DraggedEdge) -> bool {
        let swapped = self.settings.text("sidebar.side") == "right";
        matches!(edge, DraggedEdge::Sidebar) != swapped
    }

    fn with_edge(
        &self,
        panel: impl IntoElement,
        edge: DraggedEdge,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let left = self.on_left(edge);
        let grip = div()
            .id(match edge {
                DraggedEdge::Sidebar => "sidebar-edge",
                DraggedEdge::Files => "files-edge",
            })
            .absolute()
            .top_0()
            .bottom_0()
            .w(zpx(size::GAP))
            .map(|grip| {
                if left {
                    grip.right(zpx(-size::GAP))
                } else {
                    grip.left(zpx(-size::GAP))
                }
            })
            .cursor_col_resize()
            .on_drag(edge, |edge, _, _, cx| cx.new(|_| *edge))
            .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                if event.click_count() >= 2 {
                    match edge {
                        DraggedEdge::Sidebar => this.sidebar_width = size::SIDEBAR,
                        DraggedEdge::Files => this.files_width = size::FILES,
                    }
                    cx.notify();
                }
            }));
        // A hairline divides the panel from the terminal.
        div()
            .relative()
            .flex_none()
            .flex()
            .map(|wrap| {
                if left {
                    wrap.border_r(line())
                } else {
                    wrap.border_l(line())
                }
            })
            .border_color(token::border())
            .child(panel)
            .child(grip)
            .into_any_element()
    }

    /// Follow a dragged panel edge; `event.bounds` is the row of cards.
    fn drag_edge(
        &mut self,
        event: &DragMoveEvent<DraggedEdge>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let scale = f32::from(window.rem_size()) / theme::zoom::BASE;
        let (bounds, x) = (event.bounds, event.event.position.x);
        let pixels = if self.on_left(*event.drag(cx)) {
            f32::from(x - bounds.left())
        } else {
            f32::from(bounds.right() - x)
        };
        let (width, default, min) = match *event.drag(cx) {
            DraggedEdge::Sidebar => (&mut self.sidebar_width, size::SIDEBAR, state::MIN_PANEL),
            DraggedEdge::Files => (&mut self.files_width, size::FILES, state::MIN_FILES),
        };
        let next = state::panel_width(pixels / scale, default, min);
        if next != *width {
            *width = next;
            cx.notify();
        }
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _bench = bench::render(bench::View::Shell);
        // A tab closed under its open menu takes the menu with it.
        if self
            .tab_menu
            .is_some_and(|open| !self.tabs.iter().any(|tab| tab.id == open.tab))
        {
            self.tab_menu = None;
        }
        self.drop_hidden_file_edit(window, cx);
        if self
            .session_menu
            .as_ref()
            .is_some_and(|open| self.snapshot.session(&open.session).is_none())
        {
            self.session_menu = None;
        }
        // A drag released outside every tab leaves its marker behind.
        if self.tab_drop.is_some() && !cx.has_active_drag() {
            self.tab_drop = None;
        }
        self.spinners.begin();
        self.pulses.begin();
        self.shimmers.begin();
        self.glows.begin();
        self.agent_marks.begin();
        let float = self.float_layer(window, cx);
        let shell = div()
            .track_focus(&self.chrome_focus)
            .on_key_down(cx.listener(|this, event, window, cx| this.zoom_key(event, window, cx)))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(token::app().opacity(theme::look::opacity()))
            .font_family(theme::look::font())
            .font_weight(theme::look::weight())
            .text_size(zpx(theme::look::body()))
            .when_some(theme::look::features(), |shell, features| {
                shell.font_features(features)
            })
            .line_height(zpx(size::BODY_LINE))
            .text_color(token::text())
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .when(!self.on_left(DraggedEdge::Sidebar), |cards| {
                        cards.flex_row_reverse()
                    })
                    .when(self.sidebar, |cards| {
                        let sidebar = self.sidebar(window, cx).into_any_element();
                        cards.child(self.with_edge(sidebar, DraggedEdge::Sidebar, cx))
                    })
                    .child(self.terminal_card(window, cx))
                    .when(self.files, |cards| {
                        let files = self.files_card(window, cx).into_any_element();
                        cards.child(self.with_edge(files, DraggedEdge::Files, cx))
                    })
                    .on_drag_move(
                        cx.listener(|this, event, window, cx| this.drag_edge(event, window, cx)),
                    ),
            )
            .when(self.settings.text("status.size") != "hidden", |shell| {
                shell.child(self.status_bar(cx))
            })
            .children(float)
            .children(self.resize_edges(window))
            // Under any menu, a click elsewhere closes it.
            .when(
                self.space_menu.is_some()
                    || self.tab_menu.is_some()
                    || self.session_menu.is_some()
                    || self.worktree_menu.is_some()
                    || self.file_menu.is_some()
                    || self.git_panel.menu.is_some()
                    || self.pulls.menu.is_some()
                    || self.new_tab_menu
                    || self.usage_open
                    || self.server_open
                    || self.clones.open
                    || self.branch_menu.is_some()
                    || self.changes_menu.is_some()
                    || self.help_menu
                    || self.sidebar_menu
                    || self.files_menu,
                |shell| shell.child(deferred(self.menu_backdrop(cx)).with_priority(1)),
            )
            .when_some(self.tab_menu, |shell, open| {
                shell.child(
                    deferred(menu_at(open.at).child(self.tab_menu_popup(open.tab, cx)))
                        .with_priority(2),
                )
            })
            .when_some(self.git_panel.menu.clone(), |shell, open| {
                shell.child(
                    deferred(menu_at(open.at).child(self.git_menu_popup(&open, cx)))
                        .with_priority(2),
                )
            })
            .when_some(self.pulls.menu.clone(), |shell, open| {
                shell.child(
                    deferred(menu_at(open.at).child(self.pull_menu_popup(&open, cx)))
                        .with_priority(2),
                )
            })
            .when_some(self.file_menu.clone(), |shell, open| {
                shell.child(
                    deferred(menu_at(open.at).child(self.file_menu_popup(&open, cx)))
                        .with_priority(2),
                )
            })
            .when_some(self.session_menu.clone(), |shell, open| {
                shell.child(
                    deferred(menu_at(open.at).child(self.session_menu_popup(&open.session, cx)))
                        .with_priority(2),
                )
            })
            .when(self.help_menu, |shell| {
                shell.child(
                    deferred(
                        div()
                            .absolute()
                            .left(zpx(size::GAP + 6.))
                            .bottom(zpx(size::FOOTER + help::FOOTER_ROW + 4.))
                            .child(self.help_popup(cx)),
                    )
                    .with_priority(2),
                )
            })
            .when(self.server_open, |shell| {
                shell.children(self.server_menu_popup(cx).map(|popup| {
                    deferred(status_bar::above(&self.server_at, popup, window)).with_priority(2)
                }))
            })
            .when(self.clones.open, |shell| {
                shell.children(self.clone_menu_popup(cx).map(|popup| {
                    deferred(status_bar::above(&self.clones.at, popup, window)).with_priority(2)
                }))
            })
            .children(
                self.branch_menu_popup(window, cx)
                    .map(|popup| deferred(popup).with_priority(2)),
            )
            .children(
                self.changes_menu_popup(window, cx)
                    .map(|popup| deferred(popup).with_priority(2)),
            )
            .when(self.usage_open, |shell| {
                shell.child(
                    deferred(
                        div()
                            .absolute()
                            .right(zpx(size::GAP))
                            .bottom(zpx(size::FOOTER + 4.))
                            .child(self.usage_popover(cx)),
                    )
                    .with_priority(2),
                )
            })
            .children(
                self.dialog(cx)
                    .map(|dialog| deferred(dialog).with_priority(3)),
            );
        self.spinners.end();
        self.pulses.end();
        self.shimmers.end();
        self.glows.end();
        self.agent_marks.end();
        shell
    }
}
