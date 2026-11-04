//! Drawing for the workspace: sidebar, tab bar, pane card, Files card, status bar.
use super::Shell;
use crate::{
    core::client::Phase,
    desktop::{
        names,
        theme::{self, color, icon, size},
        workspace::{Badge, Entry, Session, Space, State},
    },
};
use gpui::{
    AnyElement, ClickEvent, Context, FontWeight, Hsla, IntoElement, ParentElement, Rems, Render,
    SharedString, Styled, Window, div, prelude::*, rems,
};
use std::path::{Path, PathBuf};

/// A size in design pixels at 100% zoom. Chrome sizes are rems, so the window's
/// rem size (`theme::zoom::rem`) scales them all; the terminal uses real pixels.
fn zpx(design: f32) -> Rems {
    rems(design / theme::zoom::BASE)
}

fn line() -> Rems {
    zpx(size::BORDER)
}

fn glyph(icon: &'static str, size: f32, tint: Hsla) -> impl IntoElement {
    div()
        .flex_none()
        .font_family(theme::TERMINAL)
        .text_size(zpx(size))
        .text_color(tint)
        .child(icon)
}

fn label(text: &'static str) -> impl IntoElement {
    div()
        .font_family(theme::MONO)
        .text_size(zpx(size::LABEL))
        .text_color(color(theme::MUTED))
        .child(text)
}

fn meta(text: impl Into<SharedString>) -> gpui::Div {
    div()
        .font_family(theme::MONO)
        .text_size(zpx(size::META))
        .text_color(color(theme::MUTED))
        .truncate()
        .child(text.into())
}

/// Outlined pill, as in the teaching session's header chips.
fn chip(dot: Option<u32>, text: impl Into<SharedString>) -> impl IntoElement {
    div()
        .flex_none()
        .h(zpx(26.))
        .px(zpx(11.))
        .flex()
        .items_center()
        .gap(zpx(7.))
        .rounded_full()
        .border(line())
        .border_color(color(theme::BORDER))
        .font_family(theme::MONO)
        .text_size(zpx(size::LABEL))
        .text_color(color(theme::SUBTLE))
        .when_some(dot, |chip, tint| {
            chip.child(div().size(zpx(7.)).rounded_full().bg(color(tint)))
        })
        .child(text.into())
}

fn tilde(path: &Path) -> String {
    match std::env::var_os("HOME").map(PathBuf::from) {
        Some(home) => match path.strip_prefix(&home) {
            Ok(rest) if rest.as_os_str().is_empty() => "~".into(),
            Ok(rest) => format!("~/{}", rest.display()),
            Err(_) => path.display().to_string(),
        },
        None => path.display().to_string(),
    }
}

fn folder_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into(),
    )
}

/// `2 live · 1 ended`, for a space row.
fn summary(space: &Space) -> String {
    let parts: Vec<String> = [
        (State::Live, "live"),
        (State::Recovered, "recovered"),
        (State::Ended, "ended"),
    ]
    .into_iter()
    .filter_map(|(state, word)| {
        let count = space.count(state);
        (count > 0).then(|| format!("{count} {word}"))
    })
    .collect();
    parts.join(" · ")
}

fn state_tint(state: State) -> Hsla {
    match state {
        State::Live => color(theme::OK),
        State::Ended => color(theme::FAINT),
        State::Recovered => color(theme::WARN),
    }
}

/// A card: the shared surface for the pane and the Files panel.
fn card(focused: bool) -> gpui::Div {
    div()
        .h_full()
        .flex()
        .flex_col()
        .rounded(zpx(size::RADIUS))
        .border(line())
        .border_color(color(if focused {
            theme::ACCENT
        } else {
            theme::BORDER
        }))
        .bg(color(theme::PANE))
        .overflow_hidden()
}

impl Shell {
    fn icon_button(
        &self,
        id: &'static str,
        icon: &'static str,
        cx: &mut Context<Self>,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> impl IntoElement {
        div()
            .id(id)
            .size(zpx(32.))
            .flex_none()
            .rounded(zpx(8.))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(|button| button.bg(color(theme::RAISED)))
            .child(glyph(icon, size::ICON, color(theme::MUTED)))
            .on_click(cx.listener(move |this, _, window, cx| action(this, window, cx)))
    }

    fn space_row(
        &self,
        index: usize,
        space: &Space,
        selected: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let initial = space
            .name
            .chars()
            .next()
            .unwrap_or('?')
            .to_uppercase()
            .to_string();
        div()
            .id(SharedString::from(format!("space-{index}")))
            .mx(zpx(10.))
            .px(zpx(10.))
            .py(zpx(8.))
            .flex()
            .items_center()
            .gap(zpx(12.))
            .rounded(zpx(10.))
            .border(line())
            .border_color(color(if selected { theme::BORDER } else { theme::APP }))
            .cursor_pointer()
            .when(selected, |row| row.bg(color(theme::RAISED)))
            .hover(|row| row.bg(color(theme::RAISED)))
            .child(
                div()
                    .size(zpx(28.))
                    .flex_none()
                    .rounded(zpx(8.))
                    .bg(theme::badge(&space.name))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(zpx(size::SMALL))
                    .font_weight(FontWeight::BOLD)
                    .text_color(color(0xffffff))
                    .child(initial),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(zpx(2.))
                    .child(
                        div()
                            .truncate()
                            .text_color(color(if selected { theme::TEXT } else { theme::SUBTLE }))
                            .child(space.name.clone()),
                    )
                    .child(meta(summary(space))),
            )
            .on_click(cx.listener(move |this, _, window, cx| this.open_space(index, window, cx)))
            .into_any_element()
    }

    fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.current_space().map(|space| space.path.clone());
        let rows: Vec<_> = self
            .snapshot
            .spaces
            .iter()
            .enumerate()
            .map(|(index, space)| {
                self.space_row(index, space, Some(&space.path) == focused.as_ref(), cx)
            })
            .collect();
        let (core_tint, core) = match &self.snapshot.core_error {
            None => (theme::OK, "core"),
            Some(_) => (theme::DANGER, "core unreachable"),
        };
        div()
            .w(zpx(size::SIDEBAR))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .border_r(line())
            .border_color(color(theme::BORDER))
            .child(
                div()
                    .h(zpx(58.))
                    .flex_none()
                    .px(zpx(20.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(zpx(11.))
                            .child(
                                div()
                                    .size(zpx(26.))
                                    .rounded(zpx(8.))
                                    .bg(color(theme::ACCENT))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(zpx(size::SMALL))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(color(theme::APP))
                                    .child("L"),
                            )
                            .child(
                                div()
                                    .text_size(zpx(16.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Limora"),
                            ),
                    )
                    .child(
                        self.icon_button("hide-sidebar", icon::SIDEBAR, cx, |this, _, cx| {
                            this.sidebar = false;
                            cx.notify();
                        }),
                    ),
            )
            .child(
                div()
                    .px(zpx(20.))
                    .pt(zpx(8.))
                    .pb(zpx(10.))
                    .child(label("SPACES")),
            )
            .child(
                div()
                    .id("spaces")
                    .flex()
                    .flex_col()
                    .gap(zpx(4.))
                    .overflow_y_scroll()
                    .max_h(zpx(520.))
                    .children(rows)
                    .when(self.snapshot.spaces.is_empty(), |list| {
                        list.child(div().px(zpx(20.)).child(meta("no sessions yet")))
                    }),
            )
            .child(div().flex_1())
            .child(
                div()
                    .mx(zpx(12.))
                    .mb(zpx(12.))
                    .p(zpx(14.))
                    .rounded(zpx(size::RADIUS))
                    .border(line())
                    .border_color(color(theme::BORDER))
                    .bg(color(theme::PANE))
                    .flex()
                    .flex_col()
                    .gap(zpx(10.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(label("AGENTS"))
                            .child(meta("0")),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(zpx(12.))
                            .child(glyph(icon::AGENT, 18., color(theme::FAINT)))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(zpx(2.))
                                    .min_w_0()
                                    .child(
                                        div()
                                            .text_size(zpx(size::SMALL))
                                            .text_color(color(theme::SUBTLE))
                                            .child("No agents reporting"),
                                    )
                                    .child(meta("waiting for status")),
                            ),
                    ),
            )
            .child(
                div()
                    .h(zpx(40.))
                    .flex_none()
                    .px(zpx(20.))
                    .border_t(line())
                    .border_color(color(theme::BORDER))
                    .flex()
                    .items_center()
                    .gap(zpx(9.))
                    .child(
                        div()
                            .size(zpx(7.))
                            .flex_none()
                            .rounded_full()
                            .bg(color(core_tint)),
                    )
                    .child(meta(core).flex_none())
                    .child(
                        meta(tilde(&self.root))
                            .flex_1()
                            .min_w_0()
                            .text_color(color(theme::FAINT)),
                    ),
            )
    }

    /// Tab label, or the rename field while this tab is being renamed.
    fn tab_name(&self, session: &Session, active: bool, cx: &mut Context<Self>) -> AnyElement {
        let name = div().min_w_0().truncate();
        match &self.renaming {
            Some((selector, draft)) if *selector == session.selector => name
                .track_focus(&self.rename_focus)
                .min_w(zpx(80.))
                .px(zpx(6.))
                .rounded(zpx(5.))
                .bg(color(theme::APP))
                .border(line())
                .border_color(color(theme::ACCENT))
                .on_key_down(
                    cx.listener(|this, event, window, cx| this.rename_key(event, window, cx)),
                )
                .child(format!("{draft}▏"))
                .into_any_element(),
            _ => name
                .text_color(color(if active { theme::TEXT } else { theme::SUBTLE }))
                .child(self.tab_label(session))
                .into_any_element(),
        }
    }

    fn tab(&self, index: usize, session: Session, cx: &mut Context<Self>) -> AnyElement {
        let active = session.selector == self.focus;
        div()
            .id(SharedString::from(format!("tab-{}", session.selector)))
            .h(zpx(36.))
            .max_w(zpx(240.))
            .px(zpx(12.))
            .flex()
            .items_center()
            .gap(zpx(9.))
            .rounded(zpx(9.))
            .border(line())
            .border_color(color(if active { theme::BORDER } else { theme::APP }))
            .cursor_pointer()
            .text_size(zpx(size::SMALL))
            .when(active, |tab| tab.bg(color(theme::RAISED)))
            .hover(|tab| tab.bg(color(theme::RAISED)))
            .child(glyph(icon::TERMINAL, size::ICON, state_tint(session.state)))
            .child(
                div()
                    .flex_none()
                    .text_color(color(theme::MUTED))
                    .child((index + 1).to_string()),
            )
            .child(self.tab_name(&session, active, cx))
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                if event.click_count() >= 2 {
                    this.start_rename(&session, window, cx);
                } else {
                    this.open(session.selector.clone(), window, cx);
                }
            }))
            .into_any_element()
    }

    fn tab_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let space = self.current_space().map(|space| space.name.clone());
        let tabs: Vec<_> = self
            .tab_sessions()
            .into_iter()
            .enumerate()
            .map(|(index, session)| self.tab(index, session, cx))
            .collect();
        let files = self.files;
        div()
            .h(zpx(58.))
            .flex_none()
            .px(zpx(12.))
            .flex()
            .items_center()
            .gap(zpx(6.))
            .when(!self.sidebar, |bar| {
                bar.child(
                    self.icon_button("show-sidebar", icon::SIDEBAR, cx, |this, _, cx| {
                        this.sidebar = true;
                        cx.notify();
                    }),
                )
            })
            .when_some(space, |bar, name| {
                bar.child(
                    div()
                        .h(zpx(36.))
                        .px(zpx(13.))
                        .mr(zpx(4.))
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(zpx(8.))
                        .rounded_full()
                        .border(line())
                        .border_color(color(theme::BORDER))
                        .text_size(zpx(size::SMALL))
                        .child(glyph(icon::FOLDER, size::ICON, color(theme::MUTED)))
                        .child(name),
                )
            })
            .children(tabs)
            .child(
                self.icon_button("new-tab", icon::PLUS, cx, |this, window, cx| {
                    this.new_tab(window, cx)
                }),
            )
            .child(div().flex_1())
            .child(
                div()
                    .id("files-toggle")
                    .h(zpx(36.))
                    .px(zpx(13.))
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(zpx(8.))
                    .rounded(zpx(9.))
                    .border(line())
                    .border_color(color(if files { theme::BORDER } else { theme::APP }))
                    .cursor_pointer()
                    .text_size(zpx(size::SMALL))
                    .text_color(color(if files { theme::TEXT } else { theme::MUTED }))
                    .when(files, |button| button.bg(color(theme::RAISED)))
                    .hover(|button| button.bg(color(theme::RAISED)))
                    .child(glyph(icon::FILE, size::ICON, color(theme::MUTED)))
                    .child("Files")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.files = !this.files;
                        cx.notify();
                    })),
            )
    }

    fn pane(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.terminal.read(cx).focused(window);
        let title = match self.snapshot.session(&self.focus) {
            Some((_, session)) => self.tab_label(session),
            None => names::label(None, self.status.title.as_deref(), "terminal").to_owned(),
        };
        let (state, tint) = match self.status.phase {
            Phase::Connecting => ("connecting", theme::MUTED),
            Phase::Live => ("live", theme::OK),
            Phase::Reconnecting => ("reconnecting", theme::WARN),
            Phase::Ended => ("ended", theme::FAINT),
            Phase::Offline => ("recovered", theme::WARN),
            Phase::Failed => ("failed", theme::DANGER),
        };
        card(focused)
            .flex_1()
            .min_w_0()
            .child(
                div()
                    .h(zpx(46.))
                    .flex_none()
                    .px(zpx(16.))
                    .flex()
                    .items_center()
                    .gap(zpx(10.))
                    .border_b(line())
                    .border_color(color(theme::BORDER))
                    .child(glyph(icon::TERMINAL, size::ICON, color(theme::MUTED)))
                    .child(
                        div()
                            .flex_none()
                            .max_w(zpx(420.))
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(zpx(size::SMALL))
                            .text_color(color(theme::MUTED))
                            .child(self.cwd().map(|cwd| tilde(&cwd)).unwrap_or_default()),
                    )
                    .when_some(self.status.grid, |header, grid| {
                        header.child(chip(None, format!("{} × {}", grid.cols, grid.rows)))
                    })
                    .child(chip(Some(tint), state)),
            )
            .child(div().flex_1().min_h_0().child(self.terminal.clone()))
    }

    fn file_row(&self, index: usize, entry: &Entry, cx: &mut Context<Self>) -> AnyElement {
        let tint = color(if entry.ignored {
            theme::FAINT
        } else {
            theme::SUBTLE
        });
        let badge = entry.badge.map(|badge| {
            let tint = match badge {
                Badge::Modified => theme::WARM,
                Badge::Added | Badge::Untracked => theme::OK,
                Badge::Deleted | Badge::Conflicted => theme::DANGER,
            };
            meta(badge.letter()).flex_none().text_color(color(tint))
        });
        let row = div()
            .id(SharedString::from(format!("file-{index}")))
            .h(zpx(30.))
            .mx(zpx(6.))
            .pl(zpx(10. + entry.depth as f32 * 16.))
            .pr(zpx(10.))
            .flex()
            .items_center()
            .gap(zpx(8.))
            .rounded(zpx(7.))
            .text_size(zpx(size::SMALL))
            .text_color(tint)
            .hover(|row| row.bg(color(theme::RAISED)))
            .child(div().w(zpx(12.)).flex_none().when(entry.directory, |slot| {
                slot.child(glyph(
                    if entry.expanded {
                        icon::CHEVRON_DOWN
                    } else {
                        icon::CHEVRON_RIGHT
                    },
                    12.,
                    color(theme::FAINT),
                ))
            }))
            .child(glyph(
                if entry.directory {
                    icon::FOLDER
                } else {
                    icon::FILE
                },
                size::ICON,
                color(if entry.ignored {
                    theme::FAINT
                } else {
                    theme::MUTED
                }),
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .when(entry.ignored, |name| name.italic())
                    .child(entry.name.clone()),
            )
            .children(badge);
        if entry.directory {
            let path = entry.path.clone();
            row.cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| this.toggle(path.clone(), cx)))
                .into_any_element()
        } else {
            row.into_any_element()
        }
    }

    fn files_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let title = self.cwd().map(|cwd| folder_name(&cwd)).unwrap_or_default();
        let git = &self.snapshot.git;
        let detail = match (&git.branch, git.changed) {
            (Some(branch), 0) => branch.clone(),
            (Some(branch), changed) => format!("{branch} · {changed} changed"),
            (None, _) => "not a git repository".into(),
        };
        let rows: Vec<_> = self
            .snapshot
            .files
            .iter()
            .enumerate()
            .map(|(index, entry)| self.file_row(index, entry, cx))
            .collect();
        card(false)
            .w(zpx(size::FILES))
            .flex_none()
            .child(
                div()
                    .px(zpx(16.))
                    .pt(zpx(10.))
                    .pb(zpx(12.))
                    .border_b(line())
                    .border_color(color(theme::BORDER))
                    .flex()
                    .flex_col()
                    .gap(zpx(3.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(label("FILES"))
                            .child(self.icon_button(
                                "refresh-files",
                                icon::REFRESH,
                                cx,
                                |this, _, cx| this.refresh(cx),
                            )),
                    )
                    .child(
                        div()
                            .text_size(zpx(17.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .truncate()
                            .child(title),
                    )
                    .child(meta(detail)),
            )
            .child(
                div()
                    .id("file-tree")
                    .flex_1()
                    .min_h_0()
                    .py(zpx(8.))
                    .overflow_y_scroll()
                    .children(rows)
                    .when(self.snapshot.files.is_empty(), |tree| {
                        tree.child(div().px(zpx(16.)).child(meta("no folder to show")))
                    }),
            )
    }

    fn status_bar(&self) -> impl IntoElement {
        let cwd = self.cwd();
        let git = &self.snapshot.git;
        let notice = self.error.clone().or_else(|| self.status.notice.clone());
        let item = |icon: &'static str, tint: u32, text: String| {
            div()
                .flex()
                .items_center()
                .gap(zpx(7.))
                .text_color(color(tint))
                .child(glyph(icon, 14., color(tint)))
                .child(text)
        };
        div()
            .h(zpx(36.))
            .flex_none()
            .px(zpx(16.))
            .flex()
            .items_center()
            .gap(zpx(18.))
            .border_t(line())
            .border_color(color(theme::BORDER))
            .text_size(zpx(size::META + 0.5))
            .text_color(color(theme::MUTED))
            .when_some(cwd, |bar, cwd| {
                bar.child(item(icon::FOLDER, theme::MUTED, folder_name(&cwd)))
            })
            .when_some(git.branch.clone(), |bar, branch| {
                bar.child(item(icon::BRANCH, theme::MUTED, branch))
            })
            .when(git.changed > 0, |bar| {
                bar.child(item(icon::PENCIL, theme::WARM, git.changed.to_string()))
            })
            .child(div().flex_1())
            .when(self.settings.ui_zoom != 1., |bar| {
                bar.child(meta(format!("zoom {:.0}%", self.settings.ui_zoom * 100.)))
            })
            .when_some(notice, |bar, notice| {
                bar.child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(color(theme::SUBTLE))
                        .child(notice),
                )
            })
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .track_focus(&self.chrome_focus)
            .on_key_down(cx.listener(|this, event, window, cx| this.zoom_key(event, window, cx)))
            .size_full()
            .flex()
            .bg(color(theme::APP))
            .font_family(theme::SANS)
            .font_weight(theme::UI_WEIGHT)
            .text_size(zpx(size::BODY))
            .text_color(color(theme::TEXT))
            .when(self.sidebar, |root| root.child(self.sidebar(cx)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .child(self.tab_bar(cx))
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .px(zpx(12.))
                            .pb(zpx(12.))
                            .flex()
                            .gap(zpx(12.))
                            .child(self.pane(window, cx))
                            .when(self.files, |body| body.child(self.files_panel(cx))),
                    )
                    .child(self.status_bar()),
            )
    }
}
