//! Tab labels, and renaming a tab or a space in place.
use super::{Rename, Shell};
use crate::desktop::{
    components::{line, zpx},
    names, spaces,
    theme::{self, color},
    workspace,
};
use gpui::{
    BoxShadow, Context, Div, InteractiveElement, KeyDownEvent, ParentElement, Styled, Window, div,
    point, px,
};
use std::path::{Path, PathBuf};

impl Shell {
    /// A session's name: the user's, else the title its program set (live
    /// in an open pane, else the one saved with the session), else the
    /// program.
    pub(super) fn tab_label(&self, session: &workspace::Session) -> String {
        let title = self
            .titles
            .get(&session.selector)
            .map(String::as_str)
            .unwrap_or(&session.title);
        // The title of a program that has exited names nothing.
        let title = match self.stale_titles.get(&session.selector) {
            Some(stale) if stale == title => "",
            _ => title,
        };
        let title = names::without_folder(title, &session.cwd);
        names::label(
            self.names.get(&session.selector).map(String::as_str),
            Some(title),
            &session.program,
        )
        .to_owned()
    }

    pub(super) fn start_rename(
        &mut self,
        session: &workspace::Session,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let draft = self.tab_label(session);
        self.begin_rename(Rename::Tab(session.selector.clone()), draft, window, cx);
    }

    pub(super) fn start_space_rename(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let draft = self.space_name(&path);
        self.begin_rename(Rename::Space(path), draft, window, cx);
    }

    fn begin_rename(
        &mut self,
        target: Rename,
        draft: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.space_menu = None;
        self.renaming = Some((target, draft));
        window.focus(&self.rename_focus, cx);
        cx.notify();
    }

    /// A space's shown name: its custom name, else its folder's.
    fn space_name(&self, path: &Path) -> String {
        self.snapshot
            .spaces
            .iter()
            .find(|space| space.path == path)
            .map_or_else(|| workspace::folder_name(path), |space| space.name.clone())
    }

    /// Commit or drop the draft. An empty name restores the automatic one.
    pub(super) fn finish_rename(
        &mut self,
        commit: bool,
        refocus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((target, draft)) = self.renaming.take() else {
            return;
        };
        let draft = draft.trim();
        match target {
            Rename::Tab(selector) => {
                let current = self
                    .snapshot
                    .session(&selector)
                    .map(|(_, session)| self.tab_label(session));
                // An untouched draft must not freeze the automatic label.
                if commit && current.as_deref() != Some(draft) {
                    if draft.is_empty() {
                        self.names.remove(&selector);
                    } else {
                        self.names.insert(selector, draft.to_owned());
                    }
                    if let Err(error) = names::save(&self.root, &self.names) {
                        self.error = Some(format!("Rename not saved: {error:#}"));
                    }
                }
            }
            Rename::Space(path) => {
                if commit && draft != self.space_name(&path) {
                    // The folder's own name is the default, not a custom one.
                    let name = Some(draft.to_owned())
                        .filter(|name| !name.is_empty() && *name != workspace::folder_name(&path));
                    self.rename_space(path, name, cx);
                }
            }
        }
        if refocus {
            match &self.terminal {
                Some(terminal) => terminal.update(cx, |terminal, cx| terminal.focus(window, cx)),
                None => window.focus(&self.chrome_focus, cx),
            }
        }
        cx.notify();
    }

    /// Save a space's name and show it at once, ahead of the next refresh.
    fn rename_space(&mut self, path: PathBuf, name: Option<String>, cx: &mut Context<Self>) {
        if let Some(space) = self.snapshot.spaces.iter_mut().find(|s| s.path == path) {
            space.name = name
                .clone()
                .unwrap_or_else(|| workspace::folder_name(&path));
        }
        let root = self.root.clone();
        cx.spawn(async move |this, cx| {
            let saved = cx
                .background_executor()
                .spawn(async move { spaces::rename(&root, &path, name) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Err(error) = saved {
                    this.error = Some(format!("Rename not saved: {error:#}"));
                }
                this.refresh(cx);
            });
        })
        .detach();
    }

    pub(super) fn rename_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let keystroke = &event.keystroke;
        match keystroke.key.as_str() {
            "enter" => self.finish_rename(true, true, window, cx),
            "escape" => self.finish_rename(false, true, window, cx),
            key => {
                if let Some((_, draft)) = &mut self.renaming
                    && !keystroke.modifiers.control
                    && !keystroke.modifiers.platform
                    && names::edit(draft, key, keystroke.key_char.as_deref())
                {
                    cx.notify();
                }
            }
        }
        cx.stop_propagation();
    }

    /// The draft of `target` as an edit field, while it is being renamed.
    pub(super) fn rename_field(&self, target: &Rename, cx: &mut Context<Self>) -> Option<Div> {
        let (renaming, draft) = self.renaming.as_ref()?;
        (renaming == target).then(|| {
            div()
                .track_focus(&self.rename_focus)
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .px(zpx(6.))
                .rounded(zpx(5.))
                .bg(color(theme::APP))
                .border(line())
                .border_color(color(theme::ACCENT))
                .shadow(vec![BoxShadow {
                    color: color(theme::ACCENT).opacity(0.18),
                    offset: point(px(0.), px(0.)),
                    blur_radius: px(0.),
                    spread_radius: px(3.),
                    inset: false,
                }])
                .text_color(color(theme::TEXT))
                .on_key_down(
                    cx.listener(|this, event, window, cx| this.rename_key(event, window, cx)),
                )
                .child(format!("{draft}▏"))
        })
    }
}
