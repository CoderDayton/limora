//! The status bar's git branch, and its menu: the current branch in detail,
//! then the other local branches to switch to.
use super::{chip_above, measure};
use crate::desktop::{
    shell::{Shell, format::short_age},
    ui::{
        components::{
            Changed, InputState, SearchBox, Tip, Tooltip, clipped, glyph, line, menu, status_chip,
            zpx,
        },
        theme::{
            self, icon, radius, size, space,
            token::{self, Tone},
        },
    },
};
use gpui::{
    AnyElement, AppContext, Context, Div, Entity, EntityId, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, ScrollHandle, Stateful, StatefulInteractiveElement, Styled,
    Subscription, Window, div, prelude::FluentBuilder,
};
use limora_git::branch::{self, Branch};
use std::{
    path::PathBuf,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const MENU_WIDTH: f32 = 360.;
/// The menu's tallest; a short window lowers it.
const MENU_HEIGHT: f32 = 480.;

pub(crate) struct BranchMenu {
    dir: PathBuf,
    input: Entity<InputState>,
    branches: Option<Vec<Branch>>,
    selected: usize,
    scroll: ScrollHandle,
    error: Option<String>,
    _typed: Subscription,
}

fn others<'a>(branches: &'a [Branch], filter: &str) -> Vec<&'a Branch> {
    let filter = filter.to_lowercase();
    branches
        .iter()
        .filter(|branch| !branch.current && branch.name.to_lowercase().contains(&filter))
        .collect()
}

fn age(time: i64) -> String {
    let then = UNIX_EPOCH + Duration::from_secs(time.max(0) as u64);
    short_age(SystemTime::now().duration_since(then).unwrap_or_default())
}

impl Shell {
    pub(super) fn branch_item(&self, name: String, cx: &mut Context<Self>) -> impl IntoElement {
        status_chip("git-branch", self.branch_menu.is_some())
            .relative()
            .flex_none()
            .gap(zpx(space::S6))
            .child(measure(&self.branch_at))
            .child(glyph(icon::BRANCH, size::ICON_SMALL, token::text_muted()))
            .child(
                div()
                    .id("git-branch-name")
                    .max_w(zpx(220.))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis_middle()
                    .child(name.clone())
                    .tip(Tooltip::new(name).if_cut_off()),
            )
            .on_click(cx.listener(|this, _, window, cx| {
                let open = this.branch_menu.is_none();
                this.close_status_menus();
                if open {
                    this.open_branch_menu(window, cx);
                }
                cx.notify();
            }))
    }

    fn open_branch_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dir) = self.cwd() else {
            return;
        };
        let input = cx.new(|cx| InputState::new("Switch to…", window, cx));
        let typed = cx.subscribe(&input, |this, _, _: &Changed, cx| {
            if let Some(open) = this.branch_menu.as_mut() {
                open.selected = 0;
                open.scroll.scroll_to_item(0);
            }
            cx.notify();
        });
        InputState::focus(&input, window, cx);
        let menu = input.entity_id();
        self.branch_menu = Some(BranchMenu {
            dir: dir.clone(),
            input,
            branches: None,
            selected: 0,
            scroll: ScrollHandle::new(),
            error: None,
            _typed: typed,
        });
        cx.spawn(async move |this, cx| {
            let read = cx
                .background_executor()
                .spawn(async move { branch::local(&dir) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Some(open) = this.open_menu(menu) {
                    match read {
                        Ok(branches) => open.branches = Some(branches),
                        Err(error) => open.error = Some(error.to_string()),
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn switch_branch(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.branch_switching.is_some() {
            return;
        }
        let Some(open) = self.branch_menu.as_mut() else {
            return;
        };
        let (dir, menu) = (open.dir.clone(), open.input.entity_id());
        open.error = None;
        self.branch_switching = Some(name.clone());
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let done = cx
                .background_executor()
                .spawn(async move { branch::switch(&dir, &name) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.branch_switched(menu, done, window, cx)
            });
        })
        .detach();
    }

    fn open_menu(&mut self, menu: EntityId) -> Option<&mut BranchMenu> {
        self.branch_menu
            .as_mut()
            .filter(|open| open.input.entity_id() == menu)
    }

    fn branch_switched(
        &mut self,
        menu: EntityId,
        done: Result<(), limora_git::Error>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.branch_switching = None;
        match (done, self.open_menu(menu)) {
            (Ok(()), Some(_)) => self.close_branch_menu(window, cx),
            (Err(error), Some(open)) => open.error = Some(error.to_string()),
            (_, None) => {}
        }
        self.read_soon(cx);
        cx.notify();
    }

    fn close_branch_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.branch_menu = None;
        self.focus_pane(window, cx);
    }

    fn branch_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = self.branch_menu.as_mut() else {
            return;
        };
        let filter = open.input.read(cx).text();
        let shown = open
            .branches
            .as_deref()
            .map_or(0, |branches| others(branches, &filter).len());
        match event.keystroke.key.as_str() {
            "escape" => self.close_branch_menu(window, cx),
            key @ ("down" | "up") if shown > 0 => {
                let by = if key == "down" { 1 } else { shown - 1 };
                open.selected = (open.selected + by) % shown;
                open.scroll.scroll_to_item(open.selected);
            }
            "enter" => {
                let pick = open.branches.as_deref().and_then(|branches| {
                    others(branches, &filter)
                        .get(open.selected)
                        .map(|branch| branch.name.clone())
                });
                if let Some(name) = pick {
                    self.switch_branch(name, window, cx);
                }
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    pub(crate) fn branch_menu_popup(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let open = self.branch_menu.as_ref()?;
        let keys = cx.entity().downgrade();
        let search = SearchBox::new(&open.input).on_key_down(move |event, window, cx| {
            let _ = keys.update(cx, |this, cx| this.branch_key(event, window, cx));
        });
        let filter = open.input.read(cx).text();
        let branches = open.branches.as_deref().unwrap_or_default();
        let current = branches.iter().find(|branch| branch.current);
        let rows = others(branches, &filter)
            .into_iter()
            .enumerate()
            .map(|(index, branch)| self.branch_row(open, index, branch, cx).into_any_element())
            .collect::<Vec<_>>();
        let note = match (&open.branches, rows.is_empty()) {
            (None, _) if open.error.is_some() => None,
            (None, _) => Some("Reading branches…"),
            (Some(_), true) if filter.is_empty() => Some("No other branches"),
            (Some(_), true) => Some("No branches match"),
            _ => None,
        };
        let room = window.viewport_size().height
            - zpx(size::FOOTER + space::S12).to_pixels(window.rem_size());
        let tallest = zpx(MENU_HEIGHT).to_pixels(window.rem_size());
        let popup = menu("branch-menu", MENU_WIDTH)
            .font_family(theme::SANS)
            .max_h(room.min(tallest))
            .label(div().flex_none().child(search))
            .label(self.current_branch(current))
            .when_some(open.error.clone(), |menu, error| {
                menu.label(error_note(error).flex_none())
            })
            .when(!rows.is_empty(), |menu| {
                menu.scrolling("branch-rows", rows, &open.scroll)
            })
            .when_some(note, |menu, note| {
                menu.child(
                    div()
                        .h(zpx(theme::look::row()))
                        .px(zpx(space::S10))
                        .flex()
                        .items_center()
                        .text_size(zpx(size::SMALL))
                        .text_color(token::text_faint())
                        .child(note),
                )
            });
        Some(chip_above(&self.branch_at, popup, MENU_WIDTH, window))
    }

    fn current_branch(&self, current: Option<&Branch>) -> Div {
        let git = self.snapshot.cwd_git.as_ref();
        let name = current
            .map(|branch| branch.name.clone())
            .or_else(|| git.and_then(|git| git.branch.clone()))
            .unwrap_or_else(|| "HEAD".into());
        let upstream = [
            ("⇡", git.map_or(0, |git| git.ahead)),
            ("⇣", git.map_or(0, |git| git.behind)),
        ]
        .into_iter()
        .filter(|(_, n)| *n > 0)
        .map(|(mark, n)| format!("{mark}{n}"))
        .collect::<Vec<_>>()
        .join(" ");
        div()
            .flex_none()
            .px(zpx(space::S12))
            .py(zpx(space::S10))
            .flex()
            .flex_col()
            .gap(zpx(space::S6))
            .rounded(zpx(radius::LG))
            .bg(token::menu_card())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(zpx(space::S8))
                    .font_family(theme::MONO)
                    .text_size(zpx(size::SMALL))
                    .text_color(token::text())
                    .child(glyph(icon::BRANCH, size::ICON_SMALL, Tone::Ok.solid()))
                    .child(clipped(
                        "current-branch-name",
                        div().flex_1().min_w_0().truncate(),
                        name,
                    ))
                    .child(
                        div()
                            .text_size(zpx(size::LABEL))
                            .text_color(token::text_muted())
                            .child(upstream),
                    ),
            )
            .children(
                current
                    .and_then(|branch| branch.upstream.clone())
                    .map(|upstream| {
                        div()
                            .font_family(theme::MONO)
                            .text_size(zpx(size::LABEL))
                            .text_color(token::text_muted())
                            .child(format!("tracks {upstream}"))
                    }),
            )
            .children(current.map(|branch| {
                div()
                    .flex()
                    .gap(zpx(space::S6))
                    .text_size(zpx(size::META))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(token::text_secondary())
                            .child(branch.subject.clone()),
                    )
                    .child(
                        div()
                            .text_color(token::text_faint())
                            .child(age(branch.time)),
                    )
            }))
    }

    fn branch_row(
        &self,
        open: &BranchMenu,
        index: usize,
        branch: &Branch,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let name = branch.name.clone();
        let switching = self.branch_switching.as_deref() == Some(name.as_str());
        let selected = index == open.selected;
        div()
            .id(("branch-row", index))
            .flex_none()
            .h(zpx(theme::look::row()))
            .px(zpx(space::S10))
            .flex()
            .items_center()
            .gap(zpx(space::S10))
            .rounded(zpx(radius::SM))
            .cursor_pointer()
            .font_family(theme::MONO)
            .text_size(zpx(size::SMALL))
            .text_color(if selected {
                token::text()
            } else {
                token::text_secondary()
            })
            .when(selected, |row| row.bg(token::menu_hover()))
            .hover(|row| row.bg(token::menu_hover()).text_color(token::text()))
            .active(|row| row.bg(token::menu_press()))
            .child(clipped(
                ("branch-name", index),
                div().flex_1().min_w_0().truncate(),
                branch.name.clone(),
            ))
            .child(
                div()
                    .text_size(zpx(size::LABEL))
                    .text_color(if selected {
                        token::text_muted()
                    } else {
                        token::text_faint()
                    })
                    .child(if switching {
                        "switching…".into()
                    } else {
                        age(branch.time)
                    }),
            )
            .on_click(
                cx.listener(move |this, _, window, cx| {
                    this.switch_branch(name.clone(), window, cx)
                }),
            )
    }
}

pub(super) fn error_note(error: String) -> Div {
    div()
        .px(zpx(space::S12))
        .py(zpx(space::S10))
        .rounded(zpx(radius::LG))
        .bg(Tone::Danger.tint())
        .border(line())
        .border_color(token::edge(Tone::Danger.solid()))
        .text_size(zpx(size::META))
        .text_color(token::text())
        .whitespace_normal()
        .child(error)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(name: &str, current: bool) -> Branch {
        Branch {
            name: name.into(),
            current,
            ..Branch::default()
        }
    }

    #[test]
    fn the_list_leaves_out_the_current_branch_and_filters_by_name() {
        let branches = [
            named("main", true),
            named("feat/Upscale", false),
            named("fix", false),
        ];
        let names = |filter| {
            others(&branches, filter)
                .iter()
                .map(|branch| branch.name.as_str())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(""), ["feat/Upscale", "fix"]);
        assert_eq!(names("UPS"), ["feat/Upscale"]);
        assert!(names("main").is_empty());
    }
}
