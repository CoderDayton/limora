use super::Shell;
use crate::desktop::{
    components::{glyph, menu, menu_item, meta, new_mark, zpx},
    paths, spaces as store,
    theme::{icon, size, space, token},
    workspace::{self, Space, Worktree},
};
use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, MouseButton, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, deferred, div, prelude::FluentBuilder,
};
use std::path::{Path, PathBuf};

pub(super) const WORKTREE_HEAD: f32 = 20.;
const MENU_WIDTH: f32 = 200.;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Row<T> {
    Head(usize),
    Item(T),
    NewTab(usize),
}

pub(super) fn group_of(found: Option<(usize, &Worktree)>) -> usize {
    match found {
        Some((at, worktree)) if !worktree.hidden => at,
        _ => 0,
    }
}

pub(super) fn rows<T>(
    worktrees: &[Worktree],
    items: Vec<T>,
    at: impl Fn(&T) -> usize,
) -> Vec<Row<T>> {
    let mut groups: Vec<Vec<T>> = (0..worktrees.len().max(1)).map(|_| Vec::new()).collect();
    for item in items {
        let index = at(&item).min(groups.len() - 1);
        groups[index].push(item);
    }
    let mut rows = Vec::new();
    for (index, items) in groups.into_iter().enumerate() {
        if index > 0 {
            if worktrees[index].hidden {
                continue;
            }
            rows.push(Row::Head(index));
            if items.is_empty() {
                rows.push(Row::NewTab(index));
            }
        }
        rows.extend(items.into_iter().map(Row::Item));
    }
    rows
}

pub(super) fn place(space: &Space, cwd: &Path) -> String {
    let base = space
        .worktrees
        .iter()
        .skip(1)
        .filter(|worktree| {
            cwd.starts_with(&worktree.path) && !space.path.starts_with(&worktree.path)
        })
        .max_by_key(|worktree| worktree.path.components().count())
        .map_or(space.path.as_path(), |worktree| worktree.path.as_path());
    match cwd.strip_prefix(base) {
        Ok(rest) if rest.as_os_str().is_empty() => workspace::folder_name(base),
        Ok(rest) => format!("{}/{}", workspace::folder_name(base), rest.display()),
        Err(_) => paths::tilde(cwd),
    }
}

pub(super) fn has_new(space: &Space) -> bool {
    space
        .worktrees
        .iter()
        .any(|worktree| worktree.new && !worktree.hidden)
}

pub(super) fn hidden_count(space: &Space) -> usize {
    space
        .worktrees
        .iter()
        .filter(|worktree| worktree.hidden)
        .count()
}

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
        let id: SharedString = format!("worktree-head-{}", worktree.path.display()).into();
        let menu_open = self.worktree_menu.as_ref() == Some(&worktree.path);
        let (right, click) = (worktree.path.clone(), worktree.path.clone());
        let (menu_space, click_space) = (space.path.clone(), space.path.clone());
        div()
            .id(id)
            .relative()
            .h(zpx(WORKTREE_HEAD))
            .pl(zpx(space::S10))
            .flex()
            .flex_none()
            .items_center()
            .gap(zpx(space::S6))
            .cursor_pointer()
            .child(glyph(icon::BRANCH, 11., token::text_muted()))
            .child(
                meta(worktree.label())
                    .text_size(zpx(size::LABEL))
                    .line_height(zpx(WORKTREE_HEAD)),
            )
            .when(worktree.new, |head| head.child(new_mark()))
            .when(menu_open && !worktree.main, |head| {
                head.child(
                    deferred(
                        div()
                            .absolute()
                            .top(zpx(WORKTREE_HEAD))
                            .right_0()
                            .child(self.worktree_menu_popup(&menu_space, &worktree.path, cx)),
                    )
                    .with_priority(2),
                )
            })
            .when(!worktree.main, |head| {
                head.on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, _, _, cx| {
                        this.worktree_menu = Some(right.clone());
                        cx.notify();
                    }),
                )
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.open_worktree(&click_space, &click, cx);
            }))
            .into_any_element()
    }

    pub(super) fn worktree_new_tab(
        &self,
        space: &Space,
        at: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(worktree) = space.worktrees.get(at) else {
            return div().into_any_element();
        };
        let group: SharedString = format!("worktree-empty-{}", worktree.path.display()).into();
        let (folder, owner) = (worktree.path.clone(), space.path.clone());
        self.new_tab_row(group, false, cx)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open_worktree(&owner, &folder, cx);
                this.space_path = Some(owner.clone());
                this.start_in(folder.clone(), window, cx);
            }))
            .into_any_element()
    }

    fn worktree_menu_popup(
        &self,
        space: &Path,
        worktree: &Path,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (space, worktree) = (space.to_path_buf(), worktree.to_path_buf());
        menu("worktree-menu", MENU_WIDTH).child(
            menu_item("worktree-hide", icon::HIDE, "Hide worktree", false).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.change_worktrees(&space, |saved| {
                        saved.hide(&worktree);
                    });
                    this.worktree_menu = None;
                    cx.notify();
                    this.refresh_sessions(cx);
                },
            )),
        )
    }

    pub(super) fn show_hidden_worktrees(&mut self, space: PathBuf, cx: &mut Context<Self>) {
        self.change_worktrees(&space, |saved| {
            saved.show_hidden();
        });
        self.space_menu = None;
        cx.notify();
        self.refresh_sessions(cx);
    }

    fn open_worktree(&mut self, space: &Path, worktree: &Path, cx: &mut Context<Self>) {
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

#[cfg(test)]
mod tests {
    use super::{Row, group_of, has_new, hidden_count, place, rows};
    use crate::desktop::workspace::{Space, Worktree};
    use std::path::PathBuf;

    fn worktree(path: &str, hidden: bool) -> Worktree {
        Worktree {
            id: path.into(),
            path: path.into(),
            main: path == "/p",
            branch: Some("fix".into()),
            head: None,
            locked: false,
            prunable: false,
            hidden,
            new: false,
            name: None,
            sessions: Vec::new(),
        }
    }

    fn space(worktrees: Vec<Worktree>) -> Space {
        Space {
            name: "p".into(),
            icon: None,
            path: PathBuf::from("/p"),
            sessions: Vec::new(),
            worktrees,
            common: None,
        }
    }

    #[test]
    fn worktrees_group_their_sessions_and_empty_ones_offer_a_new_tab() {
        let worktrees = vec![
            worktree("/p", false),
            worktree("/p-a", false),
            worktree("/p-b", true),
            worktree("/p-c", false),
        ];
        let items = vec![("a", 0), ("b", 3), ("c", 0), ("d", 3)];
        let laid = rows(&worktrees, items, |item| item.1);
        let names: Vec<String> = laid
            .iter()
            .map(|row| match row {
                Row::Head(at) => format!("head {at}"),
                Row::NewTab(at) => format!("new {at}"),
                Row::Item((name, _)) => (*name).to_owned(),
            })
            .collect();
        assert_eq!(names, ["a", "c", "head 1", "new 1", "head 3", "b", "d"]);
        assert_eq!(
            rows(&worktrees[..1], vec![("a", 0)], |item| item.1),
            [Row::Item(("a", 0))]
        );
        assert!(rows(&[], Vec::<(&str, usize)>::new(), |item| item.1).is_empty());
    }

    #[test]
    fn a_hidden_worktrees_sessions_show_in_the_main_group() {
        let (shown, hidden) = (worktree("/p-a", false), worktree("/p-b", true));
        assert_eq!(group_of(Some((2, &shown))), 2);
        assert_eq!(group_of(Some((2, &hidden))), 0);
        assert_eq!(group_of(None), 0);
        let worktrees = vec![worktree("/p", false), hidden.clone()];
        let at = group_of(Some((1, &hidden)));
        let laid = rows(&worktrees, vec![("a", at)], |item| item.1);
        assert_eq!(
            laid,
            [Row::Item(("a", 0))],
            "no header for a hidden worktree"
        );
        assert_eq!(hidden_count(&space(worktrees)), 1);
    }

    #[test]
    fn a_space_has_news_only_from_a_new_worktree_it_shows() {
        let new = |path: &str, hidden: bool| Worktree {
            new: true,
            ..worktree(path, hidden)
        };
        assert!(!has_new(&space(vec![
            worktree("/p", false),
            worktree("/p-a", false)
        ])));
        assert!(has_new(&space(vec![
            worktree("/p", false),
            new("/p-a", false)
        ])));
        assert!(!has_new(&space(vec![
            worktree("/p", false),
            new("/p-a", true)
        ])));
    }

    #[test]
    fn a_session_in_a_worktree_shows_its_place_from_that_worktree() {
        let shown = space(vec![worktree("/p", false), worktree("/t/p-fix", false)]);
        let at = |path: &str| place(&shown, std::path::Path::new(path));
        assert_eq!(at("/p"), "p");
        assert_eq!(at("/p/src"), "p/src");
        assert_eq!(at("/t/p-fix"), "p-fix");
        assert_eq!(at("/t/p-fix/src/deep"), "p-fix/src/deep");
    }
}
