use super::{
    SidebarAction, fine, fine_line,
    rows::{Light, SpaceRow},
};
use crate::desktop::{
    shell::Shell,
    ui::{
        components::{IconButton, clipped, dot, glyph, icon_button, keyed, menu_at, zpx},
        paths,
        theme::{
            icon, size, space,
            token::{self, Tone},
        },
    },
    workspace::Space,
};
use gpui::{
    Context, Div, InteractiveElement, IntoElement, MouseButton, ParentElement, SharedString,
    Stateful, Styled, deferred, div, prelude::FluentBuilder,
};

pub(super) fn tally(lights: &[Light]) -> Option<Div> {
    if lights.is_empty() {
        return None;
    }
    let mark = lights
        .iter()
        .find(|light| light.urgent)
        .or_else(|| lights.iter().find(|light| light.busy));
    Some(
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(zpx(space::S6))
            .children(mark.map(|light| dot(light.tint).size(zpx(8.))))
            .child(fine(lights.len().to_string())),
    )
}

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
            return line.child(clipped(
                keyed("space-where", &row.space.path),
                fine_line().min_w_0(),
                format!(
                    "{worktrees} worktree{} · {tabs} tab{}",
                    plural(worktrees),
                    plural(tabs)
                ),
            ));
        }
        let space = row.space;
        let git = match self.space_git.get(&space.path) {
            None => return line,
            Some(Some(git)) if self.settings.flag("sidebar.git_stats") => git,
            Some(_) => {
                return line
                    .child(glyph(icon::FOLDER, 13., token::text_muted()))
                    .child(clipped(
                        keyed("space-folder", &space.path),
                        fine_line().min_w_0(),
                        paths::tilde(&space.path),
                    ));
            }
        };
        line.child(glyph(icon::BRANCH, 13., token::text_muted()))
            .child(clipped(
                keyed("space-branch", &space.path),
                fine_line().min_w_0().flex_shrink_1(),
                git.branch.clone().unwrap_or_else(|| "HEAD".into()),
            ))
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

    pub(super) fn space_fold(&self, row: &SpaceRow, cx: &mut Context<Self>) -> IconButton {
        let space = row.space;
        if row.blank {
            let new_tab = SidebarAction::NewTab {
                space: space.path.clone(),
                folder: space.path.clone(),
            };
            return icon_button(keyed("space-new-tab", &space.path), icon::PLUS)
                .compact()
                .tooltip("New tab")
                .on_click(self.click(new_tab, cx));
        }
        icon_button(keyed("space-fold", &space.path), icon::CHEVRON_RIGHT)
            .compact()
            .folds(row.open)
            .on_click(self.click(SidebarAction::ToggleFold(space.path.clone()), cx))
    }

    pub(super) fn space_more(&self, space: &Space, cx: &mut Context<Self>) -> IconButton {
        let menu_open = self.space_menu.as_ref() == Some(&space.path);
        icon_button(keyed("space-more", &space.path), icon::MORE)
            .compact()
            .toggled(menu_open)
            .on_click(self.click(SidebarAction::ToggleSpaceMenu(space.path.clone()), cx))
    }

    pub(super) fn space_more_on_hover(
        &self,
        space: &Space,
        group: SharedString,
        cx: &mut Context<Self>,
    ) -> Div {
        div()
            .flex_none()
            .when(self.space_menu.as_ref() != Some(&space.path), |slot| {
                slot.opacity(0.).group_hover(group, |slot| slot.opacity(1.))
            })
            .child(self.space_more(space, cx))
    }

    pub(super) fn space_trail(
        &self,
        row: &SpaceRow,
        group: SharedString,
        cx: &mut Context<Self>,
    ) -> Div {
        let space = row.space;
        let menu_open = self.space_menu.as_ref() == Some(&space.path);
        let side = size::ROW - 8.;
        let count = tally(&row.lights).filter(|_| !row.open).map(|count| {
            if menu_open {
                count.opacity(0.)
            } else {
                count.group_hover(group.clone(), |count| count.opacity(0.))
            }
        });
        div()
            .relative()
            .flex_none()
            .min_w(zpx(side))
            .h(zpx(side))
            .flex()
            .items_center()
            .justify_end()
            .children(count)
            .child(
                div()
                    .absolute()
                    .top_0()
                    .right_0()
                    .when(!menu_open, |slot| {
                        slot.opacity(0.).group_hover(group, |slot| slot.opacity(1.))
                    })
                    .child(self.space_more(space, cx)),
            )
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
                Some(point) => menu_at(point).child(popup).into_any_element(),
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
}
