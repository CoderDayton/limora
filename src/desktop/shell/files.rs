//! The Files card: the session's directory as an expandable tree.
use super::{Shell, format::folder_name};
use crate::desktop::{
    components::{card, card_header, frame, glyph, label, meta, zpx},
    theme::{self, color, icon, size},
    workspace::{Badge, Entry},
};
use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder,
};

impl Shell {
    pub(super) fn files_card(&self, cx: &mut Context<Self>) -> impl IntoElement {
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
                        self.action_button("refresh-files", icon::REFRESH, cx, |this, _, cx| {
                            this.refresh(cx)
                        }),
                    )
                    .child(
                        self.action_button("hide-files", icon::SIDEBAR, cx, |this, _, cx| {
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
}
