use super::{
    ROW_GAP, SidebarAction,
    cards::{Block, blocks},
    rows::{SpaceRow, has_new, rollup},
    space_badge, worktree_rule,
};
use crate::desktop::{
    shell::Shell,
    ui::{
        components::{Tip, Tooltip, clipped, glyph, keep_focus, keyed, line, meta, zpx},
        theme::{icon, radius, size, space, token},
    },
};
use gpui::{
    AnyElement, Context, Div, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, div, prelude::FluentBuilder,
};

const RAIL: f32 = 56.;
const RAIL_TILE: f32 = 34.;
const RAIL_BOX: f32 = RAIL_TILE + 6.;
const RAIL_GAP: f32 = 8.;
const RAIL_HEAD: f32 = 52.;

fn tile_label(row: &SpaceRow) -> String {
    let tabs = row.tabs();
    let mut label = format!(
        "{} · {tabs} tab{}",
        row.space.name,
        if tabs == 1 { "" } else { "s" }
    );
    let waiting = row.lights.iter().filter(|light| light.urgent).count();
    if waiting > 0 {
        label.push_str(&format!(
            " · {waiting} need{} you",
            if waiting == 1 { "s" } else { "" }
        ));
    }
    if has_new(row.space) {
        label.push_str(" · new worktree");
    }
    label
}

impl Shell {
    pub(super) fn rail(&self, model: &[SpaceRow], cx: &mut Context<Self>) -> Div {
        let shown = model.iter().find(|row| row.selected);
        div().flex().child(self.rail_tiles(model, cx)).child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .map(|content| match shown {
                    Some(row) => content.child(self.rail_space(row, cx)),
                    None => content.child(self.rail_none()),
                }),
        )
    }

    fn rail_none(&self) -> impl IntoElement {
        let hint = if self.snapshot.spaces.is_empty() {
            "no spaces yet"
        } else {
            "pick a space"
        };
        div()
            .h(zpx(RAIL_HEAD))
            .flex_none()
            .mt(zpx(space::S6))
            .pl(zpx(space::S12))
            .pr(zpx(space::S8))
            .flex()
            .items_center()
            .child(div().flex_1().min_w_0().child(meta(hint)))
    }

    fn rail_tiles(&self, model: &[SpaceRow], cx: &mut Context<Self>) -> impl IntoElement {
        let tiles: Vec<AnyElement> = model.iter().map(|row| self.rail_tile(row, cx)).collect();
        let column = keep_focus(div())
            .id("rail-tiles")
            .w_full()
            .flex_1()
            .min_h_0()
            .pt(zpx(space::S12))
            .flex()
            .flex_col()
            .items_center()
            .gap(zpx(RAIL_GAP))
            .overflow_y_scroll()
            .child(
                div()
                    .id("rail-top")
                    .h(zpx(1.))
                    .w_full()
                    .flex_none()
                    .on_drag_move(
                        cx.listener(|this, event, _, cx| this.drag_above_spaces(event, cx)),
                    ),
            )
            .children(tiles)
            .child(
                div()
                    .w(zpx(RAIL_TILE * 0.6))
                    .h(zpx(1.))
                    .flex_none()
                    .bg(token::border()),
            )
            .child(self.rail_add(cx))
            .child(
                div()
                    .id("rail-end")
                    .w_full()
                    .flex_1()
                    .min_h(zpx(size::ROW))
                    .on_drag_move(
                        cx.listener(|this, event, _, cx| this.drag_below_spaces(event, cx)),
                    ),
            );
        div()
            .w(zpx(RAIL))
            .flex_none()
            .flex()
            .flex_col()
            .items_center()
            .border_r(line())
            .border_color(token::border_subtle())
            .child(column)
            .child(
                div()
                    .flex_none()
                    .py(zpx(space::S8))
                    .child(self.sidebar_options(true, cx)),
            )
    }

    fn rail_tile(&self, row: &SpaceRow, cx: &mut Context<Self>) -> AnyElement {
        let space = row.space;
        let label: SharedString = tile_label(row).into();
        let tile = div()
            .id(("rail-tile", row.index))
            .relative()
            .size(zpx(RAIL_BOX))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(zpx(radius::LG))
            .cursor_pointer()
            .border(zpx(1.5))
            .border_color(if row.selected {
                token::focus()
            } else {
                gpui::transparent_black()
            })
            .when(!row.selected, |tile| {
                tile.hover(|tile| tile.bg(token::hover()))
            })
            .child(space_badge(
                &space.name,
                &row.letters,
                space.icon.as_deref(),
                RAIL_TILE,
            ))
            .children(rollup(&row.lights).map(|light| {
                div()
                    .absolute()
                    .right(zpx(-2.))
                    .bottom(zpx(-2.))
                    .size(zpx(11.))
                    .rounded_full()
                    .bg(light.tint)
                    .border(zpx(2.))
                    .border_color(token::chrome())
            }))
            .tip(Tooltip::new(label).beside())
            .on_click(self.click(SidebarAction::EnterSpace(space.path.clone()), cx));
        let tile = if row.selected {
            self.space_menu_trigger(tile, space, cx)
        } else {
            self.space_menu_at(tile, space, RAIL_BOX, false, cx)
        };
        let tile = self.drag_source(tile, space, &row.letters, cx);
        self.drop_target(tile, row.index, space, RAIL_GAP, cx)
            .into_any_element()
    }

    fn rail_add(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("rail-add")
            .size(zpx(RAIL_BOX))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(zpx(radius::LG))
            .border(line())
            .border_color(token::border())
            .cursor_pointer()
            .hover(|tile| tile.bg(token::hover()))
            .child(glyph(icon::PLUS, size::ICON_SMALL, token::text_muted()))
            .tip(Tooltip::new("Add a space").beside())
            .on_click(cx.listener(|this, _, window, cx| this.show_add_space(window, cx)))
    }

    fn rail_space(&self, row: &SpaceRow, cx: &mut Context<Self>) -> impl IntoElement {
        let space = row.space;
        let group = SharedString::from(format!("rail-head-{}", space.path.display()));
        let head = div()
            .id(group.clone())
            .group(group.clone())
            .relative()
            .h(zpx(RAIL_HEAD))
            .flex_none()
            .mt(zpx(space::S6))
            .pl(zpx(space::S12))
            .pr(zpx(space::S8))
            .flex()
            .flex_col()
            .justify_center()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(zpx(space::S6))
                    .child(clipped(
                        keyed("space-name", &space.path),
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(zpx(size::BODY))
                            .font_weight(FontWeight::SEMIBOLD),
                        space.name.clone(),
                    ))
                    .child(self.space_more_on_hover(space, group, cx))
                    .children(self.space_new_worktree(space, cx)),
            )
            .child(self.space_where(row).mt(zpx(-space::S4)));
        let head = self.space_menu_at(head, space, RAIL_HEAD - 2., true, cx);
        let rows: Vec<AnyElement> = blocks(&row.rows)
            .into_iter()
            .map(|block| match block {
                Block::Row(item) => self.row(space, item, false, cx),
                Block::Rule => worktree_rule().into_any_element(),
            })
            .collect();
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(head)
            .child(
                keep_focus(div())
                    .id("rail-rows")
                    .flex_1()
                    .min_h_0()
                    .px(zpx(space::S8))
                    .pt(zpx(space::S4))
                    .pb(zpx(space::S10))
                    .flex()
                    .flex_col()
                    .gap(zpx(ROW_GAP))
                    .overflow_y_scroll()
                    .children(rows),
            )
    }
}
