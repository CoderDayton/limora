mod cards;
mod rail;
mod rows;
mod session_row;
mod space_head;
mod tree;
mod worktree_head;

pub(super) use rows::hidden_count;

use super::{
    Shell, session_menu::SessionMenu, space_drag::DraggedSpace, window_chrome::drag_region,
};
use crate::desktop::{
    components::{Glow, card_header, dot, glyph, keep_focus, key, meta, meta_style, panel, zpx},
    programs,
    theme::{self, icon, radius, size, space, token},
    workspace::Space,
};
use gpui::{
    AnyElement, App, Context, Div, Entity, FontWeight, Hsla, InteractiveElement, IntoElement,
    MouseDownEvent, ParentElement, Pixels, Point, SharedString, Stateful,
    StatefulInteractiveElement, Styled, Window, div, img, prelude::FluentBuilder,
};
use rows::{Row, TabRow};
use std::path::PathBuf;

pub(super) const TILE: f32 = 24.;
const ROW_GAP: f32 = 2.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SidebarLayout {
    Cards,
    Tree,
    Rail,
}

impl SidebarLayout {
    fn named(name: &str) -> Self {
        match name {
            "tree" => Self::Tree,
            "rail" => Self::Rail,
            _ => Self::Cards,
        }
    }
}

#[derive(Clone, Debug)]
pub(super) enum SidebarAction {
    Open(String),
    End(String),
    ToggleFold(PathBuf),
    EnterSpace(PathBuf),
    NewTab { space: PathBuf, folder: PathBuf },
    OpenWorktree { space: PathBuf, worktree: PathBuf },
    SpaceMenu(PathBuf, Point<Pixels>),
    ToggleSpaceMenu(PathBuf),
    WorktreeMenu(PathBuf, Point<Pixels>),
    SessionMenu(SessionMenu),
}

pub(super) fn space_badge(name: &str, icon: Option<&str>, tile: f32) -> Div {
    let initial = name
        .chars()
        .next()
        .unwrap_or('?')
        .to_uppercase()
        .to_string();
    let tint = theme::badge(name);
    let mark = icon.and_then(theme::space_icon);
    div()
        .size(zpx(tile))
        .flex_none()
        .rounded(zpx(tile / 3.5))
        .bg(tint.opacity(0.16))
        .flex()
        .items_center()
        .justify_center()
        .text_size(zpx(tile * 0.54))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(tint)
        .map(|badge| match mark {
            Some(path) => badge.child(glyph(path, tile * 0.62, tint)),
            None => badge.child(initial),
        })
}

pub(super) fn row_hover_listener(
    key: SharedString,
    cx: &mut Context<Shell>,
) -> impl Fn(&bool, &mut Window, &mut App) + 'static {
    cx.listener(move |this, over: &bool, _, cx| {
        if *over {
            this.row_hover = Some(key.clone());
        } else if this.row_hover.as_ref() == Some(&key) {
            this.row_hover = None;
        }
        cx.notify();
    })
}

fn fine(text: impl Into<SharedString>) -> Div {
    fine_line().child(text.into())
}

fn fine_line() -> Div {
    meta_style()
        .truncate()
        .text_size(zpx(size::LABEL))
        .line_height(zpx(17.))
}

fn pip(tint: Hsla, hidden: bool) -> Div {
    let pip = dot(tint).size(zpx(8.));
    if hidden {
        pip.bg(token::raised()).border(zpx(1.5)).border_color(tint)
    } else {
        pip
    }
}

impl Shell {
    fn hover_glow(&self, key_text: &str, tint: Hsla, cx: &mut App) -> Entity<Glow> {
        self.glows
            .get(key("row-glow", key_text), (tint, radius::MD), cx)
    }

    fn row(
        &self,
        space: &Space,
        row: &Row<TabRow>,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match row {
            Row::Head(at, empty) => self.worktree_head(space, *at, *empty, cx),
            Row::Item(tab) => self.session_row(space, tab, compact, cx),
        }
    }

    fn click<E: 'static>(
        &self,
        action: SidebarAction,
        cx: &mut Context<Self>,
    ) -> impl Fn(&E, &mut Window, &mut App) + 'static {
        cx.listener(move |this, _: &E, window, cx| {
            cx.stop_propagation();
            this.act(action.clone(), window, cx);
        })
    }

    fn right_click(
        &self,
        action: impl Fn(Point<Pixels>) -> SidebarAction + 'static,
        cx: &mut Context<Self>,
    ) -> impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static {
        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
            cx.stop_propagation();
            this.act(action(event.position), window, cx);
        })
    }

    fn act(&mut self, action: SidebarAction, window: &mut Window, cx: &mut Context<Self>) {
        match action {
            SidebarAction::Open(selector) => self.open(selector, window, cx),
            SidebarAction::End(selector) => self.end_session(selector, window, cx),
            SidebarAction::ToggleFold(path) => self.toggle_space(&path),
            SidebarAction::EnterSpace(path) => self.enter_space(path, window, cx),
            SidebarAction::NewTab { space, folder } => {
                self.open_worktree(&space, &folder, cx);
                self.space_path = Some(space);
                self.start_in(folder, None, window, cx);
            }
            SidebarAction::OpenWorktree { space, worktree } => {
                self.open_worktree(&space, &worktree, cx)
            }
            SidebarAction::SpaceMenu(path, at) => {
                self.close_menus();
                self.space_menu = Some(path);
                self.menu_point = Some(at);
            }
            SidebarAction::ToggleSpaceMenu(path) => self.toggle_space_menu(path, cx),
            SidebarAction::WorktreeMenu(path, at) => {
                self.close_menus();
                self.worktree_menu = Some(path);
                self.menu_point = Some(at);
            }
            SidebarAction::SessionMenu(menu) => {
                self.close_menus();
                self.session_menu = Some(menu);
            }
        }
        cx.notify();
    }

    pub(super) fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let _bench = crate::desktop::bench::render(crate::desktop::bench::View::Sidebar);
        let layout = SidebarLayout::named(&self.settings.text("sidebar.layout"));
        let model = self.sidebar_model(layout, cx);
        let body = match layout {
            SidebarLayout::Cards => self.cards(&model, cx),
            SidebarLayout::Tree => self.tree(&model, cx),
            SidebarLayout::Rail => self.rail(&model, cx),
        };
        panel()
            .bg(token::chrome())
            .id("sidebar-panel")
            .child(self.brand(cx))
            .child(body.flex_1().min_h_0())
            .child(self.sidebar_footer(cx))
            .on_drop(
                cx.listener(|this, dragged: &DraggedSpace, _, cx| this.drop_space(dragged, cx)),
            )
            .w(zpx(self.sidebar_width))
            .flex_none()
    }

    fn brand(&self, cx: &mut Context<Self>) -> impl IntoElement {
        card_header()
            .bg(token::chrome())
            .pl(zpx(20.))
            .pr(zpx(space::S12))
            .gap(zpx(space::S12))
            .child(img(programs::logo()).w(zpx(46.)).h(zpx(34.)).flex_none())
            .child(drag_region(
                div()
                    .flex_1()
                    .h_full()
                    .flex()
                    .items_center()
                    .text_size(zpx(19.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Limora"),
            ))
            .child(self.action_button(
                "hide-sidebar",
                icon::SIDEBAR,
                "Hide sidebar",
                cx,
                |this, _, cx| {
                    this.sidebar = false;
                    cx.notify();
                },
            ))
    }

    fn spaces_head(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        div()
            .id("spaces-head")
            .flex_none()
            .mt(zpx(space::S14))
            .mb(zpx(space::S6))
            .h(zpx(36.))
            .pl(zpx(22.))
            .pr(zpx(space::S12))
            .flex()
            .items_center()
            .justify_between()
            .on_drag_move(cx.listener(|this, event, _, cx| this.drag_above_spaces(event, cx)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(zpx(space::S8))
                    .child(
                        div()
                            .text_size(zpx(size::SMALL - 1.5))
                            .text_color(token::text_secondary())
                            .child("Spaces"),
                    )
                    .child(
                        div()
                            .px(zpx(7.))
                            .h(zpx(18.))
                            .flex()
                            .items_center()
                            .rounded_full()
                            .bg(token::raised())
                            .text_size(zpx(size::LABEL - 1.))
                            .text_color(token::text_muted())
                            .child(self.snapshot.spaces.len().to_string()),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(zpx(space::S2))
                    .child(self.sidebar_options(cx))
                    .child(self.add_space_button(cx)),
            )
    }

    fn add_space_button(&self, cx: &mut Context<Self>) -> impl IntoElement {
        self.action_button(
            "add-space",
            icon::PLUS,
            "Add a space",
            cx,
            |this, window, cx| this.show_add_space(window, cx),
        )
    }

    fn space_list(
        &self,
        id: &'static str,
        spaces: Vec<AnyElement>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        keep_focus(div())
            .id(id)
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .children(spaces)
            .when(self.snapshot.spaces.is_empty(), |list| {
                list.child(div().px(zpx(space::S10)).child(meta("no spaces yet")))
            })
            .child(
                div()
                    .id("spaces-end")
                    .flex_1()
                    .min_h(zpx(size::ROW))
                    .on_drag_move(
                        cx.listener(|this, event, _, cx| this.drag_below_spaces(event, cx)),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::SidebarLayout;

    #[test]
    fn the_layout_setting_names_one_of_three_and_defaults_to_cards() {
        assert_eq!(SidebarLayout::named("cards"), SidebarLayout::Cards);
        assert_eq!(SidebarLayout::named("tree"), SidebarLayout::Tree);
        assert_eq!(SidebarLayout::named("rail"), SidebarLayout::Rail);
        assert_eq!(SidebarLayout::named(""), SidebarLayout::Cards);
        assert_eq!(SidebarLayout::named("grid"), SidebarLayout::Cards);
    }
}
