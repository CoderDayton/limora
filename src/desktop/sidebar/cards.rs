use super::{
    ROW_GAP, RULE, row_hover_listener,
    rows::{Row, SpaceRow, TabRow, has_new},
    space_badge,
    space_head::tally,
    temporary::TEMPORARY_ROW,
    worktree_head::WORKTREE_HEAD,
    worktree_rule,
};
use crate::desktop::{
    shell::Shell,
    ui::{
        components::{SNAPPY, clipped, keyed, line, new_mark, zpx},
        theme::{radius, size, space, token},
    },
    workspace::Space,
};
use gpui::{
    AnimationExt, AnyElement, Context, Div, FontWeight, InteractiveElement, IntoElement,
    ParentElement, SharedString, SpringAnimation, StatefulInteractiveElement, Styled, div,
    prelude::FluentBuilder,
};

const CARD_TILE: f32 = 28.;
const CLOSED_HEAD: f32 = size::SPACE_ROW - 8.;
const WHERE: f32 = 17.;
const CARD_GAP: f32 = 12.;

#[derive(Debug, PartialEq)]
pub(super) enum Block<'r, T> {
    Row(&'r Row<T>),
    Rule,
}

pub(super) fn blocks<T>(rows: &[Row<T>]) -> Vec<Block<'_, T>> {
    let mut blocks = Vec::new();
    for row in rows {
        if matches!(row, Row::Head(..) | Row::Fold(..)) && !blocks.is_empty() {
            blocks.push(Block::Rule);
        }
        blocks.push(Block::Row(row));
    }
    blocks
}

impl Shell {
    pub(super) fn cards(&self, model: &[SpaceRow], cx: &mut Context<Self>) -> Div {
        let cards = model.iter().map(|row| self.space_card(row, cx)).collect();
        div().flex().flex_col().child(self.spaces_head(cx)).child(
            self.space_list("spaces", cards, cx)
                .px(zpx(space::S12))
                .pt(zpx(space::S2))
                .pb(zpx(space::S10))
                .gap(zpx(space::S4)),
        )
    }

    fn space_card(&self, row: &SpaceRow, cx: &mut Context<Self>) -> AnyElement {
        let (space, open) = (row.space, row.open);
        let group = SharedString::from(format!("space-{}", row.index));
        let spring = |part: &'static str| keyed(part, &space.path);
        let ease = || SpringAnimation::new(SNAPPY).to(open);
        let lit = self.row_hover.as_ref() == Some(&group);
        let glow = div()
            .absolute()
            .inset_0()
            .rounded(zpx(radius::XL))
            .with_spring(
                spring("glow"),
                SpringAnimation::new(SNAPPY).to(lit),
                |glow, phase| glow.bg(token::wash(token::text()).opacity(phase.0.clamp(0., 1.))),
            );
        let full = self.card_height(row, cx);
        let rows: Vec<AnyElement> = blocks(&row.rows)
            .into_iter()
            .map(|block| self.card_block(space, block, cx))
            .collect();
        let header = self.card_header(row, group, cx);
        let body = div()
            .overflow_hidden()
            .child(
                div()
                    .pt(zpx(ROW_GAP))
                    .flex()
                    .flex_col()
                    .gap(zpx(ROW_GAP))
                    .children(rows),
            )
            .with_spring(spring("body"), ease(), move |body, phase| {
                let shown = phase.0.clamp(0., 1.);
                body.h(zpx(full * shown)).opacity(shown)
            });
        let card = div()
            .id(("space-card", row.index))
            .relative()
            .my(zpx(space::S4))
            .p(zpx(space::S4))
            .flex()
            .flex_col()
            .rounded(zpx(radius::XL))
            .bg(token::raised())
            .border(line())
            .border_color(token::border_subtle())
            .child(glow)
            .child(header)
            .child(body);
        self.drop_target(card, row.index, space, CARD_GAP, cx)
            .into_any_element()
    }

    fn card_header(
        &self,
        row: &SpaceRow,
        group: SharedString,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (space, open) = (row.space, row.open);
        let spring = |part: &'static str| keyed(part, &space.path);
        let ease = || SpringAnimation::new(SNAPPY).to(open);
        let name = clipped(
            spring("space-name"),
            div()
                .truncate()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(if open || row.selected {
                    token::text()
                } else {
                    token::text_secondary()
                }),
            space.name.clone(),
        );
        let under = div()
            .overflow_hidden()
            .child(self.space_where(row))
            .with_spring(spring("where"), ease(), |under, phase| {
                let shown = phase.0.clamp(0., 1.);
                under.h(zpx(WHERE * shown)).opacity(shown)
            });
        let header = div()
            .id(group.clone())
            .group(group.clone())
            .relative()
            .pl(zpx(space::S8))
            .pr(zpx(space::S6))
            .flex()
            .items_center()
            .gap(zpx(space::S12))
            .rounded(zpx(radius::MD))
            .on_hover(row_hover_listener(group.clone(), cx))
            .child(space_badge(
                &space.name,
                &row.letters,
                space.icon.as_deref(),
                CARD_TILE,
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(zpx(1.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(zpx(space::S6))
                            .child(name.flex_1().min_w_0())
                            .child(self.card_controls(row, group, cx)),
                    )
                    .child(under),
            );
        let height = if open {
            size::SPACE_HEADER
        } else {
            CLOSED_HEAD
        };
        let header = self
            .space_menu_at(header, space, height - 2., true, cx)
            .on_click(self.click(super::SidebarAction::ToggleFold(space.path.clone()), cx));
        self.drag_source(header, space, &row.letters, cx)
            .with_spring(spring("head"), ease(), |header, phase| {
                let shown = phase.0.clamp(0., 1.);
                header.h(zpx(CLOSED_HEAD + (size::SPACE_HEADER - CLOSED_HEAD) * shown))
            })
    }

    fn card_controls(&self, row: &SpaceRow, group: SharedString, cx: &mut Context<Self>) -> Div {
        let (space, open) = (row.space, row.open);
        let more_shown = self.row_hover.as_ref() == Some(&group)
            || self.space_menu.as_ref() == Some(&space.path);
        let count = tally(&row.lights).filter(|_| !open && !row.blank && !more_shown);
        div()
            .flex_none()
            .flex()
            .items_center()
            .when(!open && has_new(space), |slot| {
                slot.child(new_mark().mr(zpx(space::S6)))
            })
            .child(
                div()
                    .flex_none()
                    .child(self.space_more(space, cx))
                    .with_spring(
                        keyed("more", &space.path),
                        SpringAnimation::new(SNAPPY).to(more_shown),
                        |slot, phase| slot.opacity(phase.0.clamp(0., 1.)),
                    ),
            )
            .map(|slot| match count {
                Some(count) => slot.child(
                    div()
                        .min_w(zpx(size::ROW - 8.))
                        .flex()
                        .justify_end()
                        .child(count),
                ),
                None => slot.child(self.space_fold(row, cx)),
            })
    }

    fn card_height(&self, row: &SpaceRow, cx: &gpui::App) -> f32 {
        let height = |item: &Row<TabRow>| match item {
            Row::Head(..) | Row::Fold(..) => WORKTREE_HEAD,
            Row::Made(_) | Row::Loose(_) => TEMPORARY_ROW,
            Row::Item(tab) => self.tab_height(row.space, tab, false, cx),
        };
        blocks(&row.rows)
            .iter()
            .map(|block| match block {
                Block::Row(item) => ROW_GAP + height(item),
                Block::Rule => RULE,
            })
            .sum()
    }

    fn card_block(
        &self,
        space: &Space,
        block: Block<TabRow>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match block {
            Block::Row(row) => self.row(space, row, false, cx),
            Block::Rule => worktree_rule().into_any_element(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Block, Row, blocks};

    #[test]
    fn a_rule_separates_each_worktree_from_the_one_above() {
        let rows = vec![
            Row::Head(0, false),
            Row::Item("a"),
            Row::Head(1, false),
            Row::Item("b"),
            Row::Item("c"),
            Row::Head(2, true),
        ];
        let laid = blocks(&rows);
        assert_eq!(
            laid,
            [
                Block::Row(&rows[0]),
                Block::Row(&rows[1]),
                Block::Rule,
                Block::Row(&rows[2]),
                Block::Row(&rows[3]),
                Block::Row(&rows[4]),
                Block::Rule,
                Block::Row(&rows[5]),
            ]
        );
        let plain = vec![Row::Item("a"), Row::Item("b")];
        assert_eq!(
            blocks(&plain),
            [Block::Row(&plain[0]), Block::Row(&plain[1])]
        );
    }
}
