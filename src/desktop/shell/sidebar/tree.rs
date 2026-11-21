use super::{
    super::Shell,
    ROW_GAP, SidebarAction, fine,
    rows::{Row, SpaceRow, TabRow, has_new},
    space_badge,
};
use crate::desktop::{
    components::{Glow, clipped, keyed, line, new_mark, zpx},
    theme::{radius, size, space, token},
    workspace::Space,
};
use gpui::{
    AnyElement, Context, Div, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, div, prelude::FluentBuilder,
};

const TREE_TILE: f32 = 20.;
const TREE_HEAD: f32 = 32.;
const TREE_GAP: f32 = 4.;
const FOLD_BOX: f32 = size::ICON_SMALL + 4.;

struct Branch<'r, T> {
    head: Option<&'r Row<T>>,
    rows: Vec<&'r Row<T>>,
}

fn branches<T>(rows: &[Row<T>]) -> Vec<Branch<'_, T>> {
    let mut branches: Vec<Branch<T>> = Vec::new();
    for row in rows {
        match row {
            Row::Head(..) => branches.push(Branch {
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

fn guide() -> Div {
    div()
        .ml(zpx(space::S4 + FOLD_BOX / 2.))
        .pl(zpx(space::S6))
        .border_l(line())
        .border_color(token::border())
        .flex()
        .flex_col()
        .gap(zpx(ROW_GAP))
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
            .pr(zpx(space::S4))
            .flex()
            .items_center()
            .gap(zpx(space::S8))
            .rounded(zpx(radius::MD))
            .cursor_pointer()
            .on_hover(Glow::hover(&glow))
            .child(glow)
            .child(self.space_fold(row, cx))
            .child(space_badge(&space.name, space.icon.as_deref(), TREE_TILE))
            .child(clipped(
                keyed("space-name", &space.path),
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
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
            .children(self.space_pips(&row.lights).filter(|_| !open))
            .when(open, |head| head.child(fine(row.tabs().to_string())))
            .child(self.space_more_on_hover(space, group, cx));
        let head = self
            .space_menu_at(head, space, TREE_HEAD - 2., true, cx)
            .on_click(self.click(SidebarAction::ToggleFold(space.path.clone()), cx));
        self.drag_source(head, space, cx)
    }

    fn tree_children(
        &self,
        space: &Space,
        rows: &[Row<TabRow>],
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let mut nested = Vec::new();
        for branch in branches(rows) {
            let items: Vec<AnyElement> = branch
                .rows
                .into_iter()
                .map(|row| self.row(space, row, true, cx))
                .collect();
            nested.push(match branch.head {
                Some(head) => div()
                    .flex()
                    .flex_col()
                    .gap(zpx(ROW_GAP))
                    .child(self.row(space, head, true, cx))
                    .when(!items.is_empty(), |branch| {
                        branch.child(guide().children(items))
                    })
                    .into_any_element(),
                None => div()
                    .flex()
                    .flex_col()
                    .gap(zpx(ROW_GAP))
                    .children(items)
                    .into_any_element(),
            });
        }
        guide().children(nested)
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
