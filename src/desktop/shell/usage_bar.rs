//! Plan usage at the right end of the status bar, and the popover it opens
//! with each signed-in provider's limits.
use super::Shell;
use crate::desktop::{
    components::{glyph, line, menu_separator, meta, meter, zpx},
    programs,
    theme::{self, color, icon, size},
    usage::{self, Limit, Provider, Usage},
};
use gpui::{
    AnyElement, Context, Hsla, InteractiveElement, IntoElement, KeyDownEvent, ParentElement,
    StatefulInteractiveElement, Styled, Window, div, img, prelude::FluentBuilder,
};
use std::time::Duration;

/// How often usage is read while the window is open.
const REFRESH: Duration = Duration::from_secs(300);
/// Opening the popover rereads usage older than this, in milliseconds.
const STALE: u64 = 60_000;
const POPOVER_WIDTH: f32 = 420.;
/// A popover row's logo, its tile, and the indent that lines text up past it.
const ROW_ICON: f32 = 24.;
const ROW_ICON_BOX: f32 = 34.;
const ROW_INDENT: f32 = ROW_ICON_BOX + 10.;

/// Text tint for a share used: warm near a limit, red at it.
fn tint(used: f32) -> Hsla {
    color(if used >= 90. {
        theme::DANGER
    } else if used >= 70. {
        theme::WARN
    } else {
        theme::TEXT
    })
}

fn fill(used: f32) -> Hsla {
    if used >= 70. {
        tint(used)
    } else {
        color(theme::MUTED)
    }
}

fn percent(used: f32) -> String {
    format!("{used:.0}%")
}

fn provider_icon(provider: Provider, size: f32) -> impl IntoElement {
    img(programs::icon(provider.program()))
        .size(zpx(size))
        .flex_none()
}

/// `33%` for a plan window, `0% Fable` for a model's own limit.
fn share_text(limit: &Limit) -> String {
    if limit.scoped {
        format!("{} {}", percent(limit.used), limit.short)
    } else {
        percent(limit.used)
    }
}

impl Shell {
    /// Read usage now and every [`REFRESH`] after.
    pub(super) fn poll_usage(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                if this.update(cx, |this, cx| this.refresh_usage(cx)).is_err() {
                    break;
                }
                cx.background_executor().timer(REFRESH).await;
            }
        })
        .detach();
    }

    /// Read usage unless a read is under way.
    pub(super) fn refresh_usage(&mut self, cx: &mut Context<Self>) {
        if self.usage_loading {
            return;
        }
        self.usage_loading = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let read = cx
                .background_executor()
                .spawn(async { usage::fetch_all() })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.usage = read;
                this.usage_loading = false;
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn toggle_usage(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let open = !self.usage_open;
        self.close_status_menus();
        self.usage_open = open;
        if self.usage_open {
            self.space_menu = None;
            window.focus(&self.usage_focus, cx);
            let now = usage::now_ms();
            if self
                .usage
                .iter()
                .any(|read| now.saturating_sub(read.at) > STALE)
            {
                self.refresh_usage(cx);
            }
        }
        cx.notify();
    }

    pub(super) fn close_usage(&mut self, cx: &mut Context<Self>) {
        self.usage_open = false;
        cx.notify();
    }

    fn refresh_button(&self, id: &'static str, cx: &mut Context<Self>) -> impl IntoElement {
        let tint = if self.usage_loading {
            theme::FAINT
        } else {
            theme::MUTED
        };
        div()
            .id(id)
            .size(zpx(26.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(zpx(size::CONTROL_RADIUS - 2.))
            .cursor_pointer()
            .hover(|button| button.bg(color(theme::TEXT).opacity(0.06)))
            .child(glyph(icon::REFRESH, size::ICON_SMALL, color(tint)))
            .on_click(cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                this.refresh_usage(cx);
            }))
    }

    /// The status bar's usage: one entry per provider and a refresh button.
    pub(super) fn usage_meter(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        if self.usage.is_empty() {
            return None;
        }
        let now = usage::now_ms();
        let entries = self.usage.iter().map(move |read| bar_entry(read, now));

        Some(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(zpx(2.))
                .child(
                    div()
                        .id("usage")
                        .h(zpx(26.))
                        .px(zpx(8.))
                        .flex()
                        .items_center()
                        .gap(zpx(14.))
                        .rounded(zpx(size::CONTROL_RADIUS - 2.))
                        .cursor_pointer()
                        .when(self.usage_open, |meter| meter.bg(color(theme::RAISED)))
                        .hover(|meter| meter.bg(color(theme::RAISED)))
                        .children(entries)
                        .on_click(cx.listener(|this, _, window, cx| this.toggle_usage(window, cx))),
                )
                .child(self.refresh_button("usage-refresh", cx)),
        )
    }

    fn usage_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key == "escape" {
            self.close_usage(cx);
            cx.stop_propagation();
        }
    }

    /// The popover over the status bar's usage.
    pub(super) fn usage_popover(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let now = usage::now_ms();
        let updated =
            self.usage
                .iter()
                .map(|read| read.at)
                .min()
                .map(|at| match now.saturating_sub(at) {
                    ago if ago < 60_000 => "updated just now".to_owned(),
                    ago => format!("updated {} ago", usage::span(ago)),
                });
        div()
            .id("usage-popover")
            .occlude()
            .track_focus(&self.usage_focus)
            .on_key_down(cx.listener(Self::usage_key))
            .w(zpx(POPOVER_WIDTH))
            .p(zpx(6.))
            .flex()
            .flex_col()
            .gap(zpx(4.))
            .rounded(zpx(size::CONTROL_RADIUS + 4.))
            .bg(color(theme::RAISED))
            .border(line())
            .border_color(color(theme::BORDER))
            .shadow_lg()
            .font_family(theme::SANS)
            .text_size(zpx(size::SMALL))
            .text_color(color(theme::TEXT))
            .child(
                div()
                    .pl(zpx(10.))
                    .pt(zpx(4.))
                    .flex()
                    .items_center()
                    .gap(zpx(8.))
                    .child(div().flex_1().text_size(zpx(size::BODY)).child("Usage"))
                    .children(updated.map(meta))
                    .child(self.refresh_button("usage-popover-refresh", cx)),
            )
            .child(menu_separator())
            .children({
                let mut rows = Vec::with_capacity(self.usage.len());
                for (index, read) in self.usage.iter().enumerate() {
                    rows.push(self.usage_row(index, read, now, cx));
                }
                rows
            })
    }

    fn usage_row(
        &self,
        index: usize,
        read: &Usage,
        now: u64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let provider = read.provider;
        let open = self.usage_detail == Some(provider);
        let tightest = read.tightest();
        let resets = tightest.and_then(|limit| usage::until(limit.resets_at, now));
        let heading = div()
            .flex()
            .items_center()
            .gap(zpx(10.))
            .child(
                div()
                    .size(zpx(ROW_ICON_BOX))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(zpx(size::CONTROL_RADIUS - 2.))
                    .bg(color(theme::PANE))
                    .child(provider_icon(provider, ROW_ICON)),
            )
            .child(div().flex_none().child(provider.name()))
            .children(read.plan.clone().map(|plan| {
                meta(plan)
                    .flex_none()
                    .px(zpx(6.))
                    .rounded(zpx(5.))
                    .border(line())
                    .border_color(color(theme::BORDER))
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(zpx(size::META))
                    .text_color(color(theme::FAINT))
                    .children(resets.map(|left| format!("Resets in {left}"))),
            )
            .child(glyph(
                if open {
                    icon::CHEVRON_DOWN
                } else {
                    icon::CHEVRON_RIGHT
                },
                size::ICON_SMALL,
                color(theme::MUTED),
            ));
        let strip = (!open && read.error.is_none()).then(|| limit_strip(&read.limits));
        let details = open.then(|| limit_details(&read.limits, now));
        let error = read.error.clone().map(|error| {
            div()
                .pl(zpx(ROW_INDENT))
                .text_size(zpx(size::META))
                .text_color(color(theme::WARN))
                .child(error)
        });
        div()
            .id(("usage-row", index))
            .px(zpx(10.))
            .py(zpx(8.))
            .flex()
            .flex_col()
            .gap(zpx(6.))
            .rounded(zpx(size::CONTROL_RADIUS - 2.))
            .cursor_pointer()
            .when(open, |row| row.bg(color(theme::TEXT).opacity(0.04)))
            .hover(|row| row.bg(color(theme::TEXT).opacity(0.06)))
            .child(heading)
            .children(strip)
            .children(details)
            .children(error)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.usage_detail = (this.usage_detail != Some(provider)).then_some(provider);
                cx.notify();
            }))
            .into_any_element()
    }
}

/// A provider in the status bar: its plan windows as stacked bars (session
/// above week), their shares, and when the tightest resets. A model's own
/// limit shows only once it nears its end.
fn bar_entry(read: &Usage, now: u64) -> impl IntoElement + use<> {
    let entry = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(zpx(7.))
        .child(provider_icon(read.provider, size::ICON));
    if read.error.is_some() {
        return entry.child(div().text_color(color(theme::FAINT)).child("—"));
    }
    let shown: Vec<&Limit> = read
        .limits
        .iter()
        .filter(|limit| !limit.scoped || limit.used >= 70.)
        .collect();
    let bars = div().w(zpx(30.)).flex().flex_col().gap(zpx(2.)).children(
        read.limits
            .iter()
            .filter(|limit| !limit.scoped)
            .map(|limit| meter(limit.used, fill(limit.used)).w_full().h(zpx(3.))),
    );
    let shares =
        div()
            .flex()
            .items_center()
            .gap(zpx(4.))
            .children(shown.iter().enumerate().flat_map(|(index, limit)| {
                let separator =
                    (index > 0).then(|| div().text_color(color(theme::FAINT)).child("/"));
                separator
                    .into_iter()
                    .chain([div().text_color(tint(limit.used)).child(share_text(limit))])
            }));
    let resets = read
        .tightest()
        .and_then(|limit| usage::until(limit.resets_at, now))
        .map(|left| div().text_color(color(theme::FAINT)).child(left));
    entry.child(bars).child(shares).children(resets)
}

/// Every limit in one wrapping row: name, bar, share.
fn limit_strip(limits: &[Limit]) -> impl IntoElement + use<> {
    div()
        .pl(zpx(ROW_INDENT))
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x(zpx(12.))
        .gap_y(zpx(4.))
        .children(limits.iter().map(|limit| {
            div()
                .flex()
                .items_center()
                .gap(zpx(6.))
                .child(meta(limit.short.clone()))
                .child(meter(limit.used, fill(limit.used)).w(zpx(40.)))
                .child(
                    div()
                        .text_size(zpx(size::META))
                        .text_color(tint(limit.used))
                        .child(percent(limit.used)),
                )
        }))
}

/// Every limit at full width, with its share and time left.
fn limit_details(limits: &[Limit], now: u64) -> impl IntoElement + use<> {
    div()
        .pl(zpx(ROW_INDENT))
        .pt(zpx(2.))
        .flex()
        .flex_col()
        .gap(zpx(10.))
        .children(limits.iter().map(|limit| {
            div()
                .flex()
                .flex_col()
                .gap(zpx(5.))
                .child(limit.name.clone())
                .child(meter(limit.used, fill(limit.used)).w_full())
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .text_size(zpx(size::META))
                        .text_color(color(theme::MUTED))
                        .child(format!("{} used", percent(limit.used)))
                        .children(
                            usage::until(limit.resets_at, now)
                                .map(|left| format!("Resets in {left}")),
                        ),
                )
        }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limit(scoped: bool) -> Limit {
        Limit {
            short: if scoped { "Fable".into() } else { "5h".into() },
            name: String::new(),
            scoped,
            used: 33.4,
            resets_at: None,
        }
    }

    #[test]
    fn a_model_limit_names_its_model() {
        assert_eq!(share_text(&limit(false)), "33%");
        assert_eq!(share_text(&limit(true)), "33% Fable");
    }
}
