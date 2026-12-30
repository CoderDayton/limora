use super::SidebarAction;
use crate::desktop::{
    shell::Shell,
    spaces as store,
    ui::{
        components::{
            clipped, glyph, hover_button, keyed, menu, menu_at, menu_item, menu_separator,
            meta_style, new_mark, zpx,
        },
        theme::{
            self, icon, size, space,
            token::{self, Tone},
        },
    },
    workspace::{Space, Worktree},
};
use gpui::{
    AnyElement, Context, Div, FontWeight, InteractiveElement, IntoElement, MouseButton,
    ParentElement, SharedString, Stateful, StatefulInteractiveElement, Styled, deferred, div,
    prelude::FluentBuilder,
};
use std::path::{Path, PathBuf};

pub(super) const WORKTREE_HEAD: f32 = 28.;
pub(super) const BRANCH_GLYPH: f32 = 12.;
const MENU_WIDTH: f32 = 200.;

impl Shell {
    pub(super) fn worktree_head(
        &self,
        space: &Space,
        at: usize,
        empty: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(worktree) = space.worktrees.get(at) else {
            return div().into_any_element();
        };
        let group: SharedString = format!("worktree-head-{}", worktree.path.display()).into();
        let folder = if at == 0 { &space.path } else { &worktree.path };
        let new_tab = SidebarAction::NewTab {
            space: space.path.clone(),
            folder: folder.clone(),
        };
        let open = SidebarAction::OpenWorktree {
            space: space.path.clone(),
            worktree: worktree.path.clone(),
        };
        let label = if worktree.temporary && worktree.branch.is_none() {
            self.commit_label(worktree)
        } else {
            worktree.label()
        };
        let changed = (at > 0)
            .then(|| self.changed_count(&worktree.path))
            .flatten();
        let head = div()
            .id(group.clone())
            .group(group.clone())
            .relative()
            .h(zpx(WORKTREE_HEAD))
            .pl(zpx(space::S10))
            .pr(zpx(space::S4))
            .flex()
            .flex_none()
            .items_center()
            .gap(zpx(space::S6))
            .cursor_pointer()
            .child(glyph(icon::BRANCH, BRANCH_GLYPH, theme::badge(&space.name)))
            .child(clipped(
                keyed("worktree-label", &worktree.path),
                meta_style()
                    .min_w_0()
                    .truncate()
                    .text_size(zpx(size::LABEL))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(token::text_secondary())
                    .line_height(zpx(WORKTREE_HEAD)),
                label,
            ))
            .children((at == 0).then(|| self.line_counts(space)).flatten())
            .map(|head| match (changed, worktree.new) {
                // Both would leave no room for the name.
                (Some(count), true) => head.child(count.text_color(Tone::Accent.solid())),
                (Some(count), false) => head.child(count),
                (None, true) => head.child(new_mark()),
                (None, false) => head,
            })
            .child(div().flex_1())
            .child(
                hover_button(
                    keyed("worktree-new-tab", &worktree.path),
                    group.clone(),
                    icon::PLUS,
                    empty,
                )
                .on_click(self.click(new_tab, cx)),
            )
            .on_click(self.click(open, cx));
        if worktree.main {
            return head.into_any_element();
        }
        self.worktree_menu_on(head, space, worktree, cx)
            .into_any_element()
    }

    pub(super) fn worktree_menu_on(
        &self,
        row: Stateful<Div>,
        space: &Space,
        worktree: &Worktree,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let point = self
            .menu_point
            .filter(|_| self.worktree_menu.as_ref() == Some(&worktree.path));
        let path = worktree.path.clone();
        row.when_some(point, |row, at| {
            row.child(
                deferred(menu_at(at).child(self.worktree_menu_popup(
                    &space.path,
                    &worktree.path,
                    cx,
                )))
                .with_priority(2),
            )
        })
        .on_mouse_down(
            MouseButton::Right,
            self.right_click(move |at| SidebarAction::WorktreeMenu(path.clone(), at), cx),
        )
    }

    fn worktree_menu_popup(
        &self,
        space: &Path,
        worktree: &Path,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (space, worktree) = (space.to_path_buf(), worktree.to_path_buf());
        let (owner, target) = (space.clone(), worktree.clone());
        menu("worktree-menu", MENU_WIDTH)
            .child(
                menu_item("worktree-hide", icon::HIDE, "Hide worktree", false).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.change_worktrees(&space, |saved| {
                            saved.hide(&worktree);
                        });
                        this.worktree_menu = None;
                        cx.notify();
                        this.refresh_sessions(cx);
                    }),
                ),
            )
            .child(menu_separator())
            .child(
                menu_item("worktree-remove", icon::TRASH, "Remove worktree…", true).on_click(
                    cx.listener(move |this, _, window, cx| {
                        this.show_remove_worktree(owner.clone(), target.clone(), window, cx)
                    }),
                ),
            )
    }

    pub(crate) fn show_hidden_worktrees(&mut self, space: PathBuf, cx: &mut Context<Self>) {
        self.change_worktrees(&space, |saved| {
            saved.show_hidden();
        });
        self.space_menu = None;
        cx.notify();
        self.refresh_sessions(cx);
    }

    pub(super) fn open_worktree(&mut self, space: &Path, worktree: &Path, cx: &mut Context<Self>) {
        let new = self
            .snapshot
            .spaces
            .iter()
            .filter(|shown| shown.path == space)
            .flat_map(|shown| &shown.worktrees)
            .any(|shown| shown.path == worktree && shown.new);
        if new {
            self.change_worktrees(space, |saved| {
                saved.opened(worktree);
            });
            self.refresh_sessions(cx);
        }
    }

    fn change_worktrees(&mut self, space: &Path, change: impl FnOnce(&mut store::Saved)) {
        if let Err(error) = store::change_space(&self.root, space, change) {
            self.error = Some(format!("Could not save the space: {error:#}"));
        }
    }
}
