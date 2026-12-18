//! Links in a terminal pane, as Orca does them: hovering underlines one,
//! Ctrl+click opens it (Ctrl+Shift+click in the system's default app), a
//! middle click opens it, and a plain click shows its actions.
use super::{
    links::{self, Hovered, Target},
    *,
};
use crate::desktop::ui::{
    components::{menu, menu_item, menu_separator, zpx},
    theme::{self, icon, radius, size, token},
};
use gpui::{AnyElement, anchored, deferred};

impl TerminalView {
    pub(crate) fn set_session(&mut self, cwd: PathBuf, pid: Option<u32>) {
        self.cwd = Some(cwd);
        self.pid = pid;
        self.forget_links();
    }

    /// Drop what is known about links on screen, for a new frame or folder.
    pub(crate) fn forget_links(&mut self) {
        self.link_cell = None;
        self.link_line = None;
    }

    /// The images pasted into the Claude Code conversation in front in this
    /// pane, from the record Claude keeps per process; reread only when
    /// that record changes or no folder was found yet.
    fn pasted_images(&mut self) -> Option<PathBuf> {
        use std::os::unix::fs::MetadataExt;
        let leader = crate::desktop::workspace::foreground_leader(self.pid?)?;
        let cmdline = std::fs::read(format!("/proc/{leader}/cmdline")).ok()?;
        if limora_core::agents::program_name(&cmdline).as_deref() != Some("claude") {
            return None;
        }
        let environ = std::fs::read(format!("/proc/{leader}/environ")).unwrap_or_default();
        let var = |name: &str| links::environ_path(&environ, name, std::env::var_os(name));
        let config = var("CLAUDE_CONFIG_DIR").or_else(|| Some(var("HOME")?.join(".claude")))?;
        let record = config.join("sessions").join(format!("{leader}.json"));
        let modified = std::fs::metadata(&record)
            .and_then(|meta| meta.modified())
            .ok();
        if let Some((seen, Some(folder))) = &self.pasted
            && *seen == (leader, modified)
        {
            return Some(folder.clone());
        }
        let uid = std::fs::metadata(format!("/proc/{leader}")).ok()?.uid();
        let tmp = var("TMPDIR").unwrap_or_else(|| PathBuf::from("/tmp"));
        let scratch = tmp.join(format!("claude-{uid}"));
        let folder = std::fs::read(&record)
            .ok()
            .and_then(|bytes| links::claude_images(&bytes, &scratch));
        self.pasted = Some(((leader, modified), folder.clone()));
        folder
    }

    /// The link at a window point, if links are on. The answer for the
    /// last cell, and the links of its line, are kept until the screen
    /// changes, so moving the pointer rarely rescans.
    pub(super) fn link_at(&mut self, position: Point<Pixels>) -> Option<Hovered> {
        if !self.text.links || !self.bounds.contains(&position) {
            return None;
        }
        let at = self.position(position);
        let cell = (at.row, at.col);
        if let Some((seen, link)) = &self.link_cell
            && *seen == cell
        {
            return link.clone();
        }
        let frame = self.frame.clone()?;
        let mut link = links::hyperlink(&frame, at.row, at.col);
        if link.is_none() {
            if !self
                .link_line
                .as_ref()
                .is_some_and(|line| line.covers(at.row))
            {
                let reported = self.client.view().directory.clone();
                let cwd = reported.or_else(|| self.cwd.clone());
                self.link_line = Some(links::line(&frame, at.row, cwd.as_deref(), || {
                    self.pasted_images()
                }));
            }
            link = self
                .link_line
                .as_ref()
                .and_then(|line| line.at(at.row, at.col));
        }
        self.link_cell = Some((cell, link.clone()));
        link
    }

    /// Follow the pointer: underline the link under it. Over a program that
    /// takes the mouse, only while Ctrl is held.
    pub(crate) fn hover_link(
        &mut self,
        position: Point<Pixels>,
        modifiers: Modifiers,
        cx: &mut Context<Self>,
    ) {
        let next = if self.tracking() && !modifiers.control {
            None
        } else {
            self.link_at(position)
        };
        if next.as_ref() != self.hover.as_ref().map(|(link, _)| link) {
            self.hover = next.map(|link| (link, position));
            cx.notify();
        }
    }

    /// A mouse press on a link: Ctrl opens it, the middle button opens it,
    /// and a plain left press is remembered so its release can show the
    /// actions. True when the press was taken.
    pub(crate) fn press_link(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) -> bool {
        self.link_menu = None;
        let Some(link) = self.link_at(event.position) else {
            return false;
        };
        match event.button {
            MouseButton::Left if event.modifiers.control => {
                self.open_link(&link.target, event.modifiers.shift, cx);
                true
            }
            MouseButton::Middle => {
                self.open_link(&link.target, false, cx);
                true
            }
            MouseButton::Left if !self.tracking() => {
                self.link_press = Some(link);
                false
            }
            _ => false,
        }
    }

    /// A release with no drag on the link it pressed shows that link's
    /// actions.
    pub(crate) fn release_link(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let pressed = self.link_press.take();
        if self.anchors.is_some() {
            return;
        }
        let under = self.link_at(position);
        if let Some(link) = pressed.filter(|link| under.as_ref() == Some(link)) {
            self.link_menu = Some((link, position));
            self.menu_opens += 1;
            cx.notify();
        }
    }

    /// Open a link: web addresses in the browser, files in the editor at
    /// their line (the shell picks which), or with the system's default app
    /// when `system` is set.
    pub(crate) fn open_link(&mut self, target: &Target, system: bool, cx: &mut Context<Self>) {
        self.link_menu = None;
        match target {
            Target::Url(url) => cx.open_url(url),
            Target::File { path, .. } if system || path.is_dir() => cx.open_with_system(path),
            Target::File { path, line, column } => cx.emit(OpenFile {
                path: path.clone(),
                line: *line,
                column: *column,
                end_column: None,
            }),
        }
        cx.notify();
    }

    /// The hint beside a hovered link, and a clicked link's actions.
    pub(crate) fn link_overlays(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut overlays = Vec::new();
        if let Some((link, position)) = &self.link_menu {
            overlays.push(
                deferred(
                    anchored()
                        .position(*position)
                        .child(self.link_actions(link, cx)),
                )
                .with_priority(3)
                .into_any_element(),
            );
        } else if let Some((link, position)) = &self.hover {
            overlays.push(
                deferred(
                    anchored()
                        .position(*position + point(px(12.), px(18.)))
                        .child(link_tip(&link.target)),
                )
                .with_priority(3)
                .into_any_element(),
            );
        }
        overlays
    }

    fn link_actions(&self, link: &Hovered, cx: &mut Context<Self>) -> impl IntoElement {
        let item = |id: &'static str, glyph, text: &'static str, system: bool| {
            let target = link.target.clone();
            menu_item(id, glyph, text, false).on_click(cx.listener(move |this, _, _, cx| {
                this.open_link(&target, system, cx);
            }))
        };
        let copy_text = link.target.label();
        let copy = menu_item("link-copy", icon::COPY, "Copy", false).on_click(cx.listener(
            move |this, _, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(copy_text.clone()));
                this.link_menu = None;
                cx.notify();
            },
        ));
        let panel = menu(("link-actions", self.menu_opens), 220.).on_mouse_down_out(cx.listener(
            |this, _, _, cx| {
                this.link_menu = None;
                cx.notify();
            },
        ));
        match &link.target {
            Target::Url(_) => panel
                .child(item("link-open", icon::GLOBE, "Open in browser", false))
                .child(menu_separator())
                .child(copy),
            Target::File { path, .. } => {
                let folder = path.parent().map(Path::to_path_buf);
                panel
                    .child(item("link-edit", icon::OPEN, "Open in editor", false))
                    .child(item(
                        "link-system",
                        icon::FILE,
                        "Open with default app",
                        true,
                    ))
                    .when_some(folder, |panel, folder| {
                        panel.child(
                            menu_item("link-reveal", icon::REVEAL, "Show in folder", false)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.open_with_system(&folder);
                                    this.link_menu = None;
                                    cx.notify();
                                })),
                        )
                    })
                    .child(menu_separator())
                    .child(copy)
            }
        }
    }
}

/// What a hovered link is and how to open it.
fn link_tip(target: &Target) -> impl IntoElement {
    let hint = match target {
        Target::Url(_) => "Ctrl+click to open · click for actions",
        Target::File { .. } => "Ctrl+click to edit · Ctrl+Shift+click for the default app",
    };
    div()
        .max_w(zpx(420.))
        .px(zpx(9.))
        .py(zpx(5.))
        .flex()
        .flex_col()
        .gap(zpx(1.))
        .rounded(zpx(radius::MD))
        .bg(token::raised())
        .border_1()
        .border_color(token::border())
        .shadow_md()
        .font_family(theme::look::font())
        .text_size(zpx(size::META))
        .child(
            div()
                .truncate()
                .text_color(token::text())
                .child(target.label()),
        )
        .child(div().text_color(token::text_muted()).child(hint))
}
