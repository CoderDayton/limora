use super::{super::Shell, EMPTY_ROW, SidebarAction};
use crate::desktop::{
    components::{
        Glow, glyph, hover_button, keyed, menu, menu_item, menu_separator, meta, new_mark, zpx,
    },
    spaces as store,
    theme::{
        icon, radius, size, space,
        token::{self, Tone},
    },
    workspace::Space,
};
use gpui::{
    AnyElement, Context, Div, InteractiveElement, IntoElement, MouseButton, ParentElement,
    SharedString, Stateful, StatefulInteractiveElement, Styled, anchored, deferred, div,
    prelude::FluentBuilder, px,
};
use std::path::{Path, PathBuf};

pub(super) const WORKTREE_HEAD: f32 = 24.;
const MENU_WIDTH: f32 = 200.;

impl Shell {
    pub(super) fn worktree_head(
        &self,
        space: &Space,
        at: usize,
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
            .child(glyph(icon::BRANCH, 11., token::text_muted()))
            .child(
                meta(worktree.label())
                    .min_w_0()
                    .truncate()
                    .text_size(zpx(size::LABEL))
                    .line_height(zpx(WORKTREE_HEAD)),
            )
            .children((at == 0).then(|| self.line_counts(space)).flatten())
            .when(worktree.new, |head| head.child(new_mark()))
            .child(div().flex_1())
            .child(
                hover_button(
                    keyed("worktree-new-tab", &worktree.path),
                    group.clone(),
                    icon::PLUS,
                    false,
                )
                .on_click(self.click(new_tab, cx)),
            )
            .on_click(self.click(open, cx));
        if worktree.main {
            return head.into_any_element();
        }
        let point = self
            .menu_point
            .filter(|_| self.worktree_menu.as_ref() == Some(&worktree.path));
        let path = worktree.path.clone();
        head.when_some(point, |head, at| {
            head.child(
                deferred(
                    anchored()
                        .position(at)
                        .snap_to_window_with_margin(px(8.))
                        .child(self.worktree_menu_popup(&space.path, &worktree.path, cx)),
                )
                .with_priority(2),
            )
        })
        .on_mouse_down(
            MouseButton::Right,
            self.right_click(move |at| SidebarAction::WorktreeMenu(path.clone(), at), cx),
        )
        .into_any_element()
    }

    pub(super) fn new_tab_for(
        &self,
        space: &Space,
        at: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (folder, active) = match space.worktrees.get(at).filter(|_| at > 0) {
            Some(worktree) => (&worktree.path, false),
            None => (
                &space.path,
                self.focus.is_empty() && self.space_path.as_ref() == Some(&space.path),
            ),
        };
        let action = SidebarAction::NewTab {
            space: space.path.clone(),
            folder: folder.clone(),
        };
        let group: SharedString = format!("new-tab-{}", folder.display()).into();
        self.new_tab_row(group, active, cx)
            .on_click(self.click(action, cx))
            .into_any_element()
    }

    pub(super) fn new_tab_row(
        &self,
        group: SharedString,
        active: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        div()
            .id(group.clone())
            .group(group.clone())
            .h(zpx(EMPTY_ROW))
            .pl(zpx(space::S10))
            .flex()
            .items_center()
            .gap(zpx(space::S8))
            .flex_none()
            .rounded(zpx(radius::MD))
            .cursor_pointer()
            .text_size(zpx(size::SMALL))
            .text_color(token::text_muted())
            .when(active, |row| row.bg(Tone::Accent.tint_strong()))
            .map(|row| {
                let glow = self.hover_glow(&group, token::row_glow(), cx);
                row.on_hover(Glow::hover(&glow)).child(glow)
            })
            .child(glyph(icon::PLUS, 13., token::text_muted()))
            .child("New tab")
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

    pub(in crate::desktop::shell) fn show_hidden_worktrees(
        &mut self,
        space: PathBuf,
        cx: &mut Context<Self>,
    ) {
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
