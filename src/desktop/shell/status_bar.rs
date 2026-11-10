//! The window-wide status bar, fixed along the bottom edge under every card.
use super::Shell;
use crate::desktop::{
    components::{copy_chip, dot, glyph, line, status_item, zpx},
    paths::{shorten, tilde},
    theme::{self, color, icon, size},
};
use gpui::{Context, Div, IntoElement, ParentElement, Styled, div, prelude::FluentBuilder};

/// The directory shows at most this many characters.
const PATH_CHARS: usize = 32;

impl Shell {
    /// The open space's git state as one group, all from the same diff the
    /// sidebar shows: the branch, then the tracked files edited and the
    /// lines added and removed in them.
    fn git_status(&self) -> Option<Div> {
        let show = |key| self.settings.flag(key);
        let space = self.current_space()?;
        let git = self.space_git.get(&space.path)?.as_ref()?;
        let count = |text: String, tint| div().text_color(color(tint)).child(text);
        let group = status_item(theme::MUTED)
            .gap(zpx(12.))
            .when(show("status.branch"), |group| {
                group.child(
                    status_item(theme::MUTED)
                        .gap(zpx(6.))
                        .child(glyph(icon::BRANCH, size::ICON_SMALL, color(theme::MUTED)))
                        .child(git.branch.clone().unwrap_or_else(|| "HEAD".into())),
                )
            })
            .when(git.files > 0 && show("status.changed"), |group| {
                group
                    .child(
                        status_item(theme::WARM)
                            .gap(zpx(4.))
                            .child(glyph(icon::CHANGES, size::ICON_SMALL, color(theme::WARM)))
                            .child(git.files.to_string()),
                    )
                    .child(
                        status_item(theme::MUTED)
                            .gap(zpx(6.))
                            .child(count(format!("+{}", git.added), theme::OK))
                            .child(count(format!("−{}", git.removed), theme::DANGER)),
                    )
            });
        Some(group)
    }

    pub(super) fn status_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let notice = self.error.clone().or_else(|| self.status.notice.clone());
        let show = |key| self.settings.flag(key);
        let compact = self.settings.text("status.size") == "compact";
        let directory = self.cwd().filter(|_| show("status.folder")).map(|cwd| {
            let full = tilde(&cwd);
            copy_chip(
                "status-directory",
                icon::FOLDER,
                shorten(&full, PATH_CHARS),
                full,
            )
        });
        div()
            .h(zpx(if compact {
                size::FOOTER - 8.
            } else {
                size::FOOTER
            }))
            .flex_none()
            // The directory chip's own padding lines its icon up with the edge.
            .pl(zpx(8.))
            .pr(zpx(6.))
            .flex()
            .items_center()
            .gap(zpx(16.))
            .border_t(line())
            .border_color(color(theme::BORDER))
            .bg(color(theme::PANE))
            .font_family(theme::MONO)
            .text_size(zpx(if compact { size::LABEL } else { size::META }))
            .text_color(color(theme::MUTED))
            .children(directory)
            .when(self.snapshot.core_error.is_some(), |bar| {
                bar.child(
                    status_item(theme::DANGER)
                        .child(dot(color(theme::DANGER)))
                        .child("core unreachable"),
                )
            })
            .children(self.git_status())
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
                    status_item(theme::MUTED)
                        .child(format!("zoom {:.0}%", self.settings.ui_zoom() * 100.)),
                )
            })
            .when(show("status.usage"), |bar| {
                bar.children(self.usage_meter(cx))
            })
    }
}
