//! Tab labels, and renaming a tab in place.
use super::names;
use crate::desktop::{
    shell::{Rename, Shell},
    ui::{
        components::{line, zpx},
        theme::{self, space, token},
    },
    workspace,
};
use gpui::{
    BoxShadow, Context, Div, InteractiveElement, KeyDownEvent, ParentElement, Styled, Window, div,
    point, px,
};

impl Shell {
    /// A session's name: the user's, else the title its program set (live
    /// in an open pane, else the one saved with the session), else the
    /// program.
    pub(crate) fn tab_label(&self, session: &workspace::Session) -> String {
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
        let title = names::without_folder(names::without_spinner(title), &session.cwd);
        names::label(
            self.names.get(&session.selector).map(String::as_str),
            Some(title),
            &session.program,
        )
        .to_owned()
    }

    pub(crate) fn start_rename(
        &mut self,
        session: &workspace::Session,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let draft = self.tab_label(session);
        self.begin_rename(Rename::Tab(session.selector.clone()), draft, window, cx);
    }

    pub(crate) fn rename_selector(
        &mut self,
        selector: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let session = self
            .snapshot
            .session(selector)
            .map(|(_, session)| session.clone());
        if let Some(session) = session {
            self.start_rename(&session, window, cx);
        }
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

    /// Commit or drop the draft. An empty name restores the automatic one.
    pub(crate) fn finish_rename(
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
        }
        if refocus {
            self.focus_pane(window, cx);
        }
        cx.notify();
    }

    pub(crate) fn rename_key(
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
    pub(crate) fn rename_field(&self, target: &Rename, cx: &mut Context<Self>) -> Option<Div> {
        let (renaming, draft) = self.renaming.as_ref()?;
        (renaming == target).then(|| {
            div()
                .track_focus(&self.rename_focus)
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .px(zpx(space::S6))
                .rounded(zpx(theme::radius::Radius(5.)))
                .bg(token::app())
                .border(line())
                .border_color(token::focus())
                .shadow(vec![BoxShadow {
                    color: theme::token::Tone::Accent.tint_strong(),
                    offset: point(px(0.), px(0.)),
                    blur_radius: px(0.),
                    spread_radius: px(3.),
                    inset: false,
                }])
                .text_color(token::text())
                .on_key_down(
                    cx.listener(|this, event, window, cx| this.rename_key(event, window, cx)),
                )
                .child(format!("{draft}▏"))
        })
    }
}
