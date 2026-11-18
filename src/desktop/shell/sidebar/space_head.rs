use super::{
    super::Shell,
    SidebarAction, fine, pip,
    rows::{Light, SpaceRow},
};
use crate::desktop::{
    components::{chevron, glyph, hover_button, icon_button, keyed, zpx},
    paths,
    theme::{
        icon, size, space,
        token::{self, Tone},
    },
    workspace::Space,
};
use gpui::{
    Context, Div, InteractiveElement, IntoElement, MouseButton, ParentElement, SharedString,
    Stateful, StatefulInteractiveElement, Styled, anchored, deferred, div, prelude::FluentBuilder,
    px,
};

const MAX_PIPS: usize = 2;

impl Shell {
    pub(super) fn space_where(&self, row: &SpaceRow) -> Div {
        let line = div()
            .min_w_0()
            .min_h(zpx(17.))
            .flex()
            .items_center()
            .gap(zpx(space::S6));
        if row.grouped() {
            let worktrees = row
                .space
                .worktrees
                .iter()
                .filter(|worktree| !worktree.hidden)
                .count();
            let tabs = row.tabs();
            let plural = |count: usize| if count == 1 { "" } else { "s" };
            return line.child(
                fine(format!(
                    "{worktrees} worktree{} · {tabs} tab{}",
                    plural(worktrees),
                    plural(tabs)
                ))
                .min_w_0()
                .truncate(),
            );
        }
        let space = row.space;
        let git = match self.space_git.get(&space.path) {
            None => return line,
            Some(Some(git)) if self.settings.flag("sidebar.git_stats") => git,
            Some(_) => {
                return line
                    .child(glyph(icon::FOLDER, 13., token::text_muted()))
                    .child(fine(paths::tilde(&space.path)).min_w_0());
            }
        };
        line.child(glyph(icon::BRANCH, 13., token::text_muted()))
            .child(
                fine(git.branch.clone().unwrap_or_else(|| "HEAD".into()))
                    .min_w_0()
                    .flex_shrink_1(),
            )
            .children(self.line_counts(space))
    }

    pub(super) fn line_counts(&self, space: &Space) -> Option<Div> {
        if !self.settings.flag("sidebar.git_stats") {
            return None;
        }
        let git = self.space_git.get(&space.path)?.as_ref()?;
        if git.added == 0 && git.removed == 0 {
            return None;
        }
        let count = |text: String, tone: Tone| fine(text).flex_none().text_color(tone.solid());
        Some(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(zpx(space::S6))
                .when(git.added > 0, |counts| {
                    counts.child(count(format!("+{}", git.added), Tone::Ok))
                })
                .when(git.removed > 0, |counts| {
                    counts.child(count(format!("−{}", git.removed), Tone::Danger))
                }),
        )
    }

    pub(super) fn space_fold(
        &self,
        space: &Space,
        open: bool,
        group: SharedString,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .id(keyed("space-fold", &space.path))
            .size(zpx(size::ICON_SMALL + 4.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .opacity(0.55)
            .group_hover(group, |button| button.opacity(1.))
            .child(chevron(
                keyed("space-turn", &space.path),
                open,
                token::text_muted(),
            ))
            .on_click(self.click(SidebarAction::ToggleFold(space.path.clone()), cx))
    }

    pub(super) fn space_more(
        &self,
        space: &Space,
        group: SharedString,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let menu_open = self.space_menu.as_ref() == Some(&space.path);
        hover_button(
            keyed("space-more", &space.path),
            group,
            icon::MORE,
            menu_open,
        )
        .on_click(self.click(SidebarAction::ToggleSpaceMenu(space.path.clone()), cx))
    }

    pub(super) fn space_new_worktree(
        &self,
        space: &Space,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        space.common.as_ref()?;
        let path = space.path.clone();
        Some(
            icon_button(keyed("space-new-worktree", &space.path), icon::PLUS)
                .tooltip("Create new worktree")
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.show_new_worktree(path.clone(), window, cx)
                })),
        )
    }

    pub(super) fn space_menu_at(
        &self,
        row: Stateful<Div>,
        space: &Space,
        top: f32,
        right: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let menu_open = self.space_menu.as_ref() == Some(&space.path);
        let row = row.when(menu_open, |row| {
            let popup = self.space_menu_popup(&space.path, cx);
            let placed = match self.menu_point {
                Some(point) => anchored()
                    .position(point)
                    .snap_to_window_with_margin(px(8.))
                    .child(popup)
                    .into_any_element(),
                None => {
                    let at = div().absolute().top(zpx(top));
                    let at = if right { at.right_0() } else { at.left_0() };
                    at.child(popup).into_any_element()
                }
            };
            row.child(deferred(placed).with_priority(2))
        });
        self.space_menu_trigger(row, space, cx)
    }

    pub(super) fn space_menu_trigger(
        &self,
        row: Stateful<Div>,
        space: &Space,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let path = space.path.clone();
        row.on_mouse_down(
            MouseButton::Right,
            self.right_click(move |at| SidebarAction::SpaceMenu(path.clone(), at), cx),
        )
    }

    pub(super) fn space_pips(&self, lights: &[Light]) -> Option<Div> {
        if lights.is_empty() {
            return None;
        }
        let more = lights.len().saturating_sub(MAX_PIPS);
        Some(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(zpx(space::S4))
                .children(
                    lights
                        .iter()
                        .take(MAX_PIPS)
                        .map(|light| pip(light.tint, true)),
                )
                .when(more > 0, |pips| pips.child(fine(format!("+{more}")))),
        )
    }
}
