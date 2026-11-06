//! Drawing for the workspace: three cards on the window background — the
//! sidebar, the terminal (tabs, pane, footer), and Files.
use super::Shell;
use crate::{
    core::client::Phase,
    desktop::{
        theme::{self, color, icon, size},
        workspace::{Badge, Entry, Session, Space, State},
    },
};
use gpui::{
    AnyElement, ClickEvent, Context, FontWeight, Hsla, IntoElement, ParentElement, Pixels, Rems,
    Render, SharedString, Styled, Window, div, prelude::*, px, rems,
};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

/// A size in design pixels at 100% zoom. Chrome sizes are rems, so the window's
/// rem size (`theme::zoom::rem`) scales them all; the terminal uses real pixels.
fn zpx(design: f32) -> Rems {
    rems(design / theme::zoom::BASE)
}

/// Hairline borders stay one logical pixel at any zoom; scaled ones blur.
fn line() -> Pixels {
    px(size::BORDER)
}

/// An icon centered in a square box; Nerd Font icon glyphs fill about 0.9 of
/// the font size, so font size = box size.
fn glyph(icon: &'static str, box_size: f32, tint: Hsla) -> impl IntoElement {
    div()
        .size(zpx(box_size))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .font_family(theme::ICONS)
        .font_weight(FontWeight::NORMAL)
        .text_size(zpx(box_size))
        .line_height(zpx(box_size))
        .text_color(tint)
        .child(icon)
}

fn label(text: &'static str) -> impl IntoElement {
    div()
        .font_family(theme::MONO)
        .text_size(zpx(size::LABEL))
        .line_height(zpx(size::LABEL_LINE))
        .text_color(color(theme::MUTED))
        .child(text)
}

fn meta(text: impl Into<SharedString>) -> gpui::Div {
    div()
        .font_family(theme::MONO)
        .text_size(zpx(size::META))
        .line_height(zpx(size::META_LINE))
        .text_color(color(theme::MUTED))
        .truncate()
        .child(text.into())
}

fn dot(tint: Hsla) -> impl IntoElement {
    div().size(zpx(7.)).flex_none().rounded_full().bg(tint)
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

/// `now`, `12m`, `3h`, `2d`.
fn short_age(age: Duration) -> String {
    match age.as_secs() / 60 {
        0 => "now".into(),
        minutes if minutes < 60 => format!("{minutes}m"),
        minutes if minutes < 60 * 24 => format!("{}h", minutes / 60),
        minutes => format!("{}d", minutes / (60 * 24)),
    }
}

fn state_tint(state: State) -> Hsla {
    match state {
        State::Live => color(theme::OK),
        State::Ended => color(theme::FAINT),
        State::Recovered => color(theme::WARN),
    }
}

/// The shared surface for the sidebar, the terminal, and Files. Goes inside
/// [`frame`]; its hairline turns accent when focused.
fn card(focused: bool) -> gpui::Div {
    div()
        .flex_1()
        .min_h_0()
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

/// An always-present ring around a card, invisible until focused, so focus
/// changes color only and never moves the layout. Takes the card's sizing.
fn frame(focused: bool, card: gpui::Div) -> gpui::Div {
    div()
        .h_full()
        .flex()
        .flex_col()
        .rounded(zpx(size::RADIUS + size::FOCUS - size::BORDER))
        .border(px(size::FOCUS - size::BORDER))
        .border_color(if focused {
            color(theme::ACCENT)
        } else {
            gpui::transparent_black()
        })
        .child(card)
}

/// Stays at 0 until agents report status.
fn agents_row() -> impl IntoElement {
    div()
        .mx(zpx(8.))
        .mt(zpx(8.))
        .h(zpx(size::ROW))
        .px(zpx(10.))
        .flex()
        .items_center()
        .gap(zpx(8.))
        .text_color(color(theme::SUBTLE))
        .child(glyph(icon::AGENT, size::ICON, color(theme::MUTED)))
        .child(div().flex_1().child("Agents"))
        .child(dot(color(theme::FAINT)))
        .child(meta("0").flex_none())
}

/// A card's top row; all three share its height so they line up.
fn card_header() -> gpui::Div {
    div()
        .h(zpx(size::HEADER))
        .flex_none()
        .flex()
        .items_center()
        .border_b(line())
        .border_color(color(theme::BORDER))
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
            .size(zpx(size::ROW))
            .flex_none()
            .rounded(zpx(size::CONTROL_RADIUS))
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
            .h(zpx(size::SPACE_ROW))
            .px(zpx(10.))
            .flex()
            .items_center()
            .gap(zpx(12.))
            .rounded(zpx(size::CONTROL_RADIUS))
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

    /// A session under the focused space; ended ones stay reachable here.
    fn session_row(&self, session: &Session, cx: &mut Context<Self>) -> AnyElement {
        let active = session.selector == self.focus;
        let selector = session.selector.clone();
        div()
            .id(SharedString::from(format!("session-{selector}")))
            .h(zpx(size::ROW))
            // Lines the dot up under the space name (badge + gap).
            .pl(zpx(50.))
            .pr(zpx(10.))
            .flex()
            .items_center()
            .gap(zpx(10.))
            .rounded(zpx(size::CONTROL_RADIUS))
            .cursor_pointer()
            .text_size(zpx(size::SMALL))
            .text_color(color(if active {
                theme::TEXT
            } else if session.state == State::Ended {
                theme::MUTED
            } else {
                theme::SUBTLE
            }))
            .when(active, |row| row.bg(color(theme::RAISED)))
            .hover(|row| row.bg(color(theme::RAISED)))
            .child(dot(state_tint(session.state)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(self.tab_label(session)),
            )
            .child(
                meta(short_age(session.age()))
                    .flex_none()
                    .text_color(color(theme::FAINT)),
            )
            .on_click(
                cx.listener(move |this, _, window, cx| this.open(selector.clone(), window, cx)),
            )
            .into_any_element()
    }

    fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.current_space().map(|space| space.path.clone());
        let mut rows = Vec::new();
        for (index, space) in self.snapshot.spaces.iter().enumerate() {
            let selected = Some(&space.path) == focused.as_ref();
            rows.push(self.space_row(index, space, selected, cx));
            if selected {
                rows.extend(space.sessions.iter().map(|s| self.session_row(s, cx)));
            }
        }
        let body = card(false)
            .child(self.brand(cx))
            .child(agents_row())
            .child(
                div()
                    .mt(zpx(10.))
                    .pl(zpx(18.))
                    .pr(zpx(8.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(label("SPACES"))
                    .child(
                        self.icon_button("new-session", icon::PLUS, cx, |this, window, cx| {
                            this.new_tab(window, cx)
                        }),
                    ),
            )
            .child(
                div()
                    .id("spaces")
                    .flex_1()
                    .min_h_0()
                    .px(zpx(8.))
                    .pt(zpx(2.))
                    .pb(zpx(8.))
                    .flex()
                    .flex_col()
                    .gap(zpx(2.))
                    .overflow_y_scroll()
                    .children(rows)
                    .when(self.snapshot.spaces.is_empty(), |list| {
                        list.child(div().px(zpx(10.)).child(meta("no sessions yet")))
                    }),
            );
        frame(false, body).w(zpx(size::SIDEBAR)).flex_none()
    }

    fn brand(&self, cx: &mut Context<Self>) -> impl IntoElement {
        card_header()
            .pl(zpx(18.))
            .pr(zpx(8.))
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
                    .flex_1()
                    .text_size(zpx(19.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Limora"),
            )
            .child(
                self.icon_button("hide-sidebar", icon::SIDEBAR, cx, |this, _, cx| {
                    this.sidebar = false;
                    cx.notify();
                }),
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

    fn tab(&self, session: Session, cx: &mut Context<Self>) -> AnyElement {
        let active = session.selector == self.focus;
        div()
            .id(SharedString::from(format!("tab-{}", session.selector)))
            .h(zpx(size::ROW))
            .max_w(zpx(240.))
            .px(zpx(12.))
            .flex()
            .items_center()
            .gap(zpx(8.))
            .rounded_full()
            .border(line())
            .border_color(color(if active { theme::BORDER } else { theme::PANE }))
            .cursor_pointer()
            .text_size(zpx(size::SMALL))
            .when(active, |tab| tab.bg(color(theme::RAISED)))
            .hover(|tab| tab.bg(color(theme::RAISED)))
            .child(glyph(icon::TERMINAL, size::ICON, state_tint(session.state)))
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

    /// The terminal card: tabs on top, the pane, and a status footer.
    fn terminal_card(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.terminal.read(cx).focused(window);
        let tabs: Vec<_> = self
            .tab_sessions()
            .into_iter()
            .map(|session| self.tab(session, cx))
            .collect();
        let body = card(focused)
            .child(
                card_header()
                    .px(zpx(10.))
                    .gap(zpx(6.))
                    .when(!self.sidebar, |bar| {
                        bar.child(self.icon_button(
                            "show-sidebar",
                            icon::SIDEBAR,
                            cx,
                            |this, _, cx| {
                                this.sidebar = true;
                                cx.notify();
                            },
                        ))
                    })
                    .children(tabs)
                    .child(
                        self.icon_button("new-tab", icon::PLUS, cx, |this, window, cx| {
                            this.new_tab(window, cx)
                        }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .pl(zpx(8.))
                            .pr(zpx(6.))
                            .flex()
                            .justify_end()
                            .child(meta(self.cwd().map(|cwd| tilde(&cwd)).unwrap_or_default())),
                    )
                    .when(!self.files, |bar| {
                        bar.child(
                            self.icon_button("show-files", icon::FILE, cx, |this, _, cx| {
                                this.files = true;
                                cx.notify();
                            }),
                        )
                    }),
            )
            .child(div().flex_1().min_h_0().child(self.terminal.clone()))
            .child(self.footer());
        frame(focused, body).flex_1().min_w_0()
    }

    fn footer(&self) -> impl IntoElement {
        let (state, tint) = match self.status.phase {
            Phase::Connecting => ("connecting", theme::MUTED),
            Phase::Live => ("live", theme::OK),
            Phase::Reconnecting => ("reconnecting", theme::WARN),
            Phase::Ended => ("ended", theme::FAINT),
            Phase::Offline => ("recovered", theme::WARN),
            Phase::Failed => ("failed", theme::DANGER),
        };
        let git = &self.snapshot.git;
        let notice = self.error.clone().or_else(|| self.status.notice.clone());
        let item = |tint: u32| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(zpx(8.))
                .text_color(color(tint))
        };
        div()
            .h(zpx(size::FOOTER))
            .flex_none()
            .px(zpx(16.))
            .flex()
            .items_center()
            .gap(zpx(16.))
            .border_t(line())
            .border_color(color(theme::BORDER))
            .font_family(theme::MONO)
            .text_size(zpx(size::META))
            .text_color(color(theme::MUTED))
            .child(item(theme::MUTED).child(dot(color(tint))).child(state))
            .when(self.snapshot.core_error.is_some(), |bar| {
                bar.child(
                    item(theme::DANGER)
                        .child(dot(color(theme::DANGER)))
                        .child("core unreachable"),
                )
            })
            .when_some(git.branch.clone(), |bar, branch| {
                bar.child(
                    item(theme::MUTED)
                        .child(glyph(icon::BRANCH, size::ICON_SMALL, color(theme::MUTED)))
                        .child(branch),
                )
            })
            .when(git.changed > 0, |bar| {
                bar.child(item(theme::WARM).child(format!("{} changed", git.changed)))
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(color(theme::SUBTLE))
                    .children(notice),
            )
            .when(self.settings.zoom_chosen(), |bar| {
                bar.child(
                    item(theme::MUTED)
                        .child(format!("zoom {:.0}%", self.settings.ui_zoom() * 100.)),
                )
            })
            .when_some(self.status.grid, |bar, grid| {
                bar.child(item(theme::MUTED).child(format!("{} × {}", grid.cols, grid.rows)))
            })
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
            .h(zpx(size::ROW))
            .mx(zpx(6.))
            .pl(zpx(10. + entry.depth as f32 * size::INDENT))
            .pr(zpx(10.))
            .flex()
            .items_center()
            .gap(zpx(6.))
            .rounded(zpx(size::CONTROL_RADIUS))
            .text_size(zpx(size::SMALL))
            .text_color(tint)
            .hover(|row| row.bg(color(theme::RAISED)))
            .child(
                div()
                    .w(zpx(size::ICON_SMALL))
                    .flex_none()
                    .when(entry.directory, |slot| {
                        slot.child(glyph(
                            if entry.expanded {
                                icon::CHEVRON_DOWN
                            } else {
                                icon::CHEVRON_RIGHT
                            },
                            size::ICON_SMALL,
                            color(theme::FAINT),
                        ))
                    }),
            )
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

    fn files_card(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let title = self.cwd().map(|cwd| folder_name(&cwd)).unwrap_or_default();
        let rows: Vec<_> = self
            .snapshot
            .files
            .iter()
            .enumerate()
            .map(|(index, entry)| self.file_row(index, entry, cx))
            .collect();
        let body = card(false)
            .child(
                card_header()
                    .pl(zpx(16.))
                    .pr(zpx(8.))
                    .gap(zpx(2.))
                    .child(div().flex_1().child(label("FILES")))
                    .child(
                        self.icon_button("refresh-files", icon::REFRESH, cx, |this, _, cx| {
                            this.refresh(cx)
                        }),
                    )
                    .child(
                        self.icon_button("hide-files", icon::SIDEBAR, cx, |this, _, cx| {
                            this.files = false;
                            cx.notify();
                        }),
                    ),
            )
            .child(
                div()
                    .px(zpx(16.))
                    .pt(zpx(12.))
                    .pb(zpx(4.))
                    .text_size(zpx(20.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .truncate()
                    .child(title),
            )
            .child(
                div()
                    .id("file-tree")
                    .flex_1()
                    .min_h_0()
                    .py(zpx(6.))
                    .overflow_y_scroll()
                    .children(rows)
                    .when(self.snapshot.files.is_empty(), |tree| {
                        tree.child(div().px(zpx(16.)).child(meta("no folder to show")))
                    }),
            );
        frame(false, body).w(zpx(size::FILES)).flex_none()
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .track_focus(&self.chrome_focus)
            .on_key_down(cx.listener(|this, event, window, cx| this.zoom_key(event, window, cx)))
            .size_full()
            .p(zpx(size::GAP))
            .flex()
            .gap(zpx(size::GAP))
            .bg(color(theme::APP))
            .font_family(theme::SANS)
            .font_weight(theme::UI_WEIGHT)
            .text_size(zpx(size::BODY))
            .line_height(zpx(size::BODY_LINE))
            .text_color(color(theme::TEXT))
            .when(self.sidebar, |root| root.child(self.sidebar(cx)))
            .child(self.terminal_card(window, cx))
            .when(self.files, |root| root.child(self.files_card(cx)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_age_picks_the_largest_whole_unit() {
        let minutes = |m: u64| Duration::from_secs(m * 60);
        assert_eq!(short_age(Duration::from_secs(59)), "now");
        assert_eq!(short_age(minutes(12)), "12m");
        assert_eq!(short_age(minutes(60)), "1h");
        assert_eq!(short_age(minutes(60 * 24 - 1)), "23h");
        assert_eq!(short_age(minutes(60 * 24 * 3)), "3d");
    }
}
