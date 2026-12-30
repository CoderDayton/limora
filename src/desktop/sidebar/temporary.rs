//! Rows for temporary worktrees with no tab in them: one line each, named by
//! their last commit, and the line the ones with no known agent fold into.
use super::{
    SidebarAction, fine,
    worktree_head::{BRANCH_GLYPH, WORKTREE_HEAD},
};
use crate::desktop::{
    shell::{Shell, format::age_text},
    ui::{
        components::{clipped, glyph, hover_button, keyed, line, meta_style, zpx},
        theme::{icon, radius, size, space, token},
    },
    workspace::{Space, Worktree},
};
use gpui::{
    AnyElement, Context, Div, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder,
};
use std::time::SystemTime;

pub(super) const TEMPORARY_ROW: f32 = 24.;
/// The middle of a session's icon, in the wide and the compact row.
const STEM: (f32, f32) = (space::S10 + 10.5, space::S10 + 9.);
/// Where a session's name starts, in the wide and the compact row.
const NAME: (f32, f32) = (space::S10 + 21. + space::S10, space::S10 + 18. + space::S8);

/// A commit's subject without a `fix(scope):` before it.
fn plain(subject: &str) -> &str {
    let Some((kind, rest)) = subject.split_once(": ") else {
        return subject;
    };
    let kind = kind.strip_suffix('!').unwrap_or(kind);
    let name = match kind.split_once('(') {
        Some((name, scope)) if scope.ends_with(')') => name,
        Some(_) => return subject,
        None => kind,
    };
    let known = !name.is_empty() && name.bytes().all(|byte| byte.is_ascii_lowercase());
    if known { rest.trim_start() } else { subject }
}

/// Where a temporary worktree's row sits.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Under {
    Session { compact: bool },
    Fold { compact: bool },
}

impl Under {
    fn inset(self) -> f32 {
        match self {
            Self::Session { compact: false } => NAME.0,
            Self::Session { compact: true } => NAME.1,
            // The tree indents its own rows.
            Self::Fold { compact: true } => space::S10,
            Self::Fold { compact: false } => space::S10 + BRANCH_GLYPH + space::S6,
        }
    }

    /// The line down from the icon of the agent that made it.
    fn elbow(self) -> Option<Div> {
        let Self::Session { compact } = self else {
            return None;
        };
        let (stem, name) = if compact {
            (STEM.1, NAME.1)
        } else {
            (STEM.0, NAME.0)
        };
        Some(
            div()
                .absolute()
                .left(zpx(stem))
                .top(zpx(-space::S2))
                .w(zpx(name - stem - space::S4))
                .h(zpx(TEMPORARY_ROW / 2. + space::S2))
                .border_l(line())
                .border_b(line())
                .border_color(token::border())
                .rounded_bl(zpx(radius::SM)),
        )
    }
}

impl Shell {
    fn made_text(&self, made: SystemTime) -> String {
        let age = made.elapsed().unwrap_or_default();
        age_text(age, &self.settings.text("general.time"))
    }

    /// A temporary worktree's name: what its last commit did.
    pub(super) fn commit_label(&self, worktree: &Worktree) -> String {
        self.worktree_details
            .get(&worktree.path)
            .and_then(|detail| detail.subject.as_deref())
            .filter(|_| worktree.name.is_none())
            .map_or_else(|| worktree.label(), |subject| plain(subject).to_owned())
    }

    /// `6 changed`, as the setting for changed lines allows.
    pub(super) fn changed_count(&self, worktree: &std::path::Path) -> Option<Div> {
        let changed = self.worktree_details.get(worktree)?.changed;
        (changed > 0 && self.settings.flag("sidebar.git_stats"))
            .then(|| fine(format!("{changed} changed")).flex_none())
    }

    pub(super) fn temporary_row(
        &self,
        space: &Space,
        at: usize,
        under: Under,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(worktree) = space.worktrees.get(at) else {
            return div().into_any_element();
        };
        let label = self.commit_label(worktree);
        let age = self
            .worktree_details
            .get(&worktree.path)
            .and_then(|detail| detail.made)
            .map(|made| self.made_text(made));
        let group: SharedString = format!("temporary-{}", worktree.path.display()).into();
        let new_tab = SidebarAction::NewTab {
            space: space.path.clone(),
            folder: worktree.path.clone(),
        };
        let row = div()
            .id(group.clone())
            .group(group.clone())
            .relative()
            .h(zpx(TEMPORARY_ROW))
            .flex_none()
            .pl(zpx(under.inset()))
            .pr(zpx(space::S8))
            .flex()
            .items_center()
            .gap(zpx(space::S6))
            .children(under.elbow())
            .child(glyph(icon::BRANCH, BRANCH_GLYPH, token::text_muted()))
            .child(clipped(
                keyed("temporary-label", &worktree.path),
                meta_style()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(zpx(size::LABEL))
                    .line_height(zpx(TEMPORARY_ROW)),
                label,
            ))
            .children(self.changed_count(&worktree.path))
            .child(
                div()
                    .relative()
                    .flex_none()
                    .min_w(zpx(size::ICON_SMALL + 4.))
                    .h(zpx(size::ICON_SMALL + 4.))
                    .flex()
                    .items_center()
                    .justify_end()
                    .children(age.map(|age| {
                        fine(age)
                            .flex_none()
                            .group_hover(group.clone(), |age| age.opacity(0.))
                    }))
                    .child(
                        hover_button(
                            keyed("temporary-new-tab", &worktree.path),
                            group,
                            icon::PLUS,
                            false,
                        )
                        .absolute()
                        .top_0()
                        .right_0()
                        .on_click(self.click(new_tab, cx)),
                    ),
            );
        self.worktree_menu_on(row, space, worktree, cx)
            .into_any_element()
    }

    pub(super) fn temporary_fold(
        &self,
        space: &Space,
        folded: &[usize],
        open: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let newest = folded
            .iter()
            .filter_map(|&at| {
                let worktree = space.worktrees.get(at)?;
                self.worktree_details.get(&worktree.path)?.made
            })
            .max();
        let chevron = if open {
            icon::CHEVRON_DOWN
        } else {
            icon::CHEVRON_RIGHT
        };
        div()
            .id(keyed("temporary-fold", &space.path))
            .h(zpx(WORKTREE_HEAD))
            .flex_none()
            .pl(zpx(space::S10))
            .pr(zpx(space::S8))
            .flex()
            .items_center()
            .gap(zpx(space::S6))
            .cursor_pointer()
            .child(glyph(chevron, BRANCH_GLYPH, token::text_muted()))
            .child(fine(format!("{} temporary", folded.len())).flex_1())
            .when(!open, |row| {
                row.children(newest.map(|made| fine(self.made_text(made)).flex_none()))
            })
            .on_click(self.click(SidebarAction::ToggleTemporary(space.path.clone()), cx))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::plain;

    #[test]
    fn a_commits_kind_is_left_out_of_its_name() {
        assert_eq!(plain("fix(studio): remove the edges"), "remove the edges");
        assert_eq!(plain("feat!: drop it"), "drop it");
        assert_eq!(plain("Merge branch 'a: b'"), "Merge branch 'a: b'");
        assert_eq!(plain("Note: keep this"), "Note: keep this");
        assert_eq!(plain("fix (it: now"), "fix (it: now");
    }
}
