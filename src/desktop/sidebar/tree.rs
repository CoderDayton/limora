use super::{
    ROW_GAP, SidebarAction,
    rows::{Row, SpaceRow, TabRow, has_new},
    session_row::COMPACT_ROW,
    space_badge,
    temporary::TEMPORARY_ROW,
    worktree_head::{BRANCH_GLYPH, WORKTREE_HEAD},
};
use crate::desktop::{
    shell::Shell,
    ui::{
        components::{Glow, clipped, keyed, line, new_mark, zpx},
        theme::{radius, size, space, token},
    },
    workspace::Space,
};
use gpui::{
    AnyElement, Context, Div, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, div, prelude::FluentBuilder,
};

const TREE_TILE: f32 = 20.;
const TREE_HEAD: f32 = 34.;
const TREE_GAP: f32 = 4.;
const FOLD_BOX: f32 = size::ROW - 8.;
// Children hang from under the fold chevron, not the tile, to keep the indent shallow.
const SPACE_STEM: f32 = space::S4 + FOLD_BOX / 2.;
const SPACE_LEAD: f32 = (TREE_HEAD - FOLD_BOX) / 2.;
const BRANCH_STEM: f32 = space::S10 + BRANCH_GLYPH / 2.;
const BRANCH_LEAD: f32 = (WORKTREE_HEAD - BRANCH_GLYPH) / 2.;
const ELBOW: f32 = 6.;
const REACH: f32 = ELBOW + space::S10 - space::S4;

struct Branch<'r, T> {
    head: Option<&'r Row<T>>,
    rows: Vec<&'r Row<T>>,
}

fn branches<T>(rows: &[Row<T>]) -> Vec<Branch<'_, T>> {
    let mut branches: Vec<Branch<T>> = Vec::new();
    for row in rows {
        match row {
            Row::Head(..) | Row::Fold(..) => branches.push(Branch {
                head: Some(row),
                rows: Vec::new(),
            }),
            _ => match branches.last_mut() {
                Some(branch) => branch.rows.push(row),
                None => branches.push(Branch {
                    head: None,
                    rows: vec![row],
                }),
            },
        }
    }
    branches
}

fn hang(item: AnyElement, center: f32, lead: f32, last: bool) -> Div {
    let rule = || {
        div()
            .absolute()
            .left(zpx(-ELBOW))
            .border_color(token::border())
    };
    div()
        .relative()
        .ml(zpx(ELBOW))
        .child(item)
        .child(
            rule()
                .top(zpx(-(ROW_GAP + lead)))
                .h(zpx(ROW_GAP + lead + center))
                .w(zpx(REACH))
                .border_l(line())
                .border_b(line())
                .rounded_bl(zpx(radius::SM)),
        )
        .when(!last, |hung| {
            hung.child(
                div()
                    .absolute()
                    .left(zpx(-ELBOW))
                    .top(zpx(center))
                    .bottom_0()
                    .w(line())
                    .bg(token::border()),
            )
        })
}

fn guide(stem: f32, lead: f32, items: Vec<(AnyElement, f32)>) -> Div {
    let last = items.len().saturating_sub(1);
    div()
        .ml(zpx(stem))
        .flex()
        .flex_col()
        .gap(zpx(ROW_GAP))
        .children(items.into_iter().enumerate().map(|(at, (item, center))| {
            hang(item, center, if at == 0 { lead } else { 0. }, at == last)
        }))
}

impl Shell {
    pub(super) fn tree(&self, model: &[SpaceRow], cx: &mut Context<Self>) -> Div {
        let spaces = model.iter().map(|row| self.tree_space(row, cx)).collect();
        div().flex().flex_col().child(self.spaces_head(cx)).child(
            self.space_list("spaces-tree", spaces, cx)
                .px(zpx(space::S8))
                .pb(zpx(space::S10))
                .gap(zpx(TREE_GAP)),
        )
    }

    fn tree_space(&self, row: &SpaceRow, cx: &mut Context<Self>) -> AnyElement {
        let block = div()
            .id(("space-tree", row.index))
            .relative()
            .flex()
            .flex_col()
            .gap(zpx(ROW_GAP))
            .child(self.tree_head(row, cx))
            .when(row.open, |block| {
                block.child(self.tree_children(row.space, &row.rows, cx))
            });
        self.drop_target(block, row.index, row.space, TREE_GAP, cx)
            .into_any_element()
    }

    fn tree_head(&self, row: &SpaceRow, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (space, open) = (row.space, row.open);
        let group = SharedString::from(format!("tree-space-{}", space.path.display()));
        let glow = self.hover_glow(&group, token::row_glow(), cx);
        let head = div()
            .id(group.clone())
            .group(group.clone())
            .relative()
            .h(zpx(TREE_HEAD))
            .flex_none()
            .pl(zpx(space::S4))
            .pr(zpx(space::S8))
            .flex()
            .items_center()
            .gap(zpx(space::S8))
            .rounded(zpx(radius::MD))
            .cursor_pointer()
            .on_hover(Glow::hover(&glow))
            .child(glow)
            .child(self.space_fold(row, cx))
            .child(space_badge(
                &space.name,
                &row.letters,
                space.icon.as_deref(),
                TREE_TILE,
            ))
            .child(clipped(
                keyed("space-name", &space.path),
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(zpx(size::SMALL))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(if open || row.selected {
                        token::text()
                    } else {
                        token::text_secondary()
                    }),
                space.name.clone(),
            ))
            .when(!open && has_new(space), |head| head.child(new_mark()))
            .children(
                (open && !row.grouped())
                    .then(|| self.line_counts(space))
                    .flatten(),
            )
            .child(self.space_trail(row, group, cx));
        let head = self
            .space_menu_at(head, space, TREE_HEAD - 2., true, cx)
            .on_click(self.click(SidebarAction::ToggleFold(space.path.clone()), cx));
        self.drag_source(head, space, &row.letters, cx)
    }

    fn tree_children(
        &self,
        space: &Space,
        rows: &[Row<TabRow>],
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let mut top: Vec<(AnyElement, f32)> = Vec::new();
        for branch in branches(rows) {
            let mut items: Vec<(AnyElement, f32)> = Vec::new();
            let mut rows = branch.rows.into_iter().peekable();
            while let Some(row) = rows.next() {
                let height = match row {
                    Row::Item(tab) => self.tab_height(space, tab, true, cx),
                    Row::Made(_) | Row::Loose(_) => TEMPORARY_ROW,
                    Row::Head(..) | Row::Fold(..) => COMPACT_ROW,
                };
                // An agent's worktrees hang from it, not from the guide.
                let mut stack = vec![self.row(space, row, true, cx)];
                while let Some(made) = rows.next_if(|row| matches!(row, Row::Made(_))) {
                    stack.push(self.row(space, made, true, cx));
                }
                let item = div().flex().flex_col().gap(zpx(ROW_GAP)).children(stack);
                items.push((item.into_any_element(), height / 2.));
            }
            match branch.head {
                Some(head) => top.push((
                    div()
                        .flex()
                        .flex_col()
                        .gap(zpx(ROW_GAP))
                        .child(self.row(space, head, true, cx))
                        .when(!items.is_empty(), |branch| {
                            branch.child(guide(BRANCH_STEM, BRANCH_LEAD, items))
                        })
                        .into_any_element(),
                    WORKTREE_HEAD / 2.,
                )),
                None => top.extend(items),
            }
        }
        guide(SPACE_STEM, SPACE_LEAD, top)
    }
}

#[cfg(test)]
mod tests {
    use super::{Row, branches};

    #[test]
    fn each_worktree_head_nests_the_rows_after_it() {
        let rows = vec![
            Row::Head(0, false),
            Row::Item("a"),
            Row::Head(1, false),
            Row::Item("b"),
        ];
        let laid: Vec<_> = branches(&rows)
            .into_iter()
            .map(|branch| (branch.head, branch.rows))
            .collect();
        assert_eq!(
            laid,
            [
                (Some(&rows[0]), vec![&rows[1]]),
                (Some(&rows[2]), vec![&rows[3]]),
            ]
        );
        let plain = vec![Row::Item("a"), Row::Item("b")];
        let laid: Vec<_> = branches(&plain)
            .into_iter()
            .map(|branch| (branch.head, branch.rows))
            .collect();
        assert_eq!(laid, [(None, vec![&plain[0], &plain[1]])]);
    }
}
