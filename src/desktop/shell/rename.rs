//! Tab labels and renaming a tab in place.
use super::Shell;
use crate::desktop::{names, workspace};
use gpui::{Context, KeyDownEvent, Window};

impl Shell {
    pub(super) fn tab_label(&self, session: &workspace::Session) -> String {
        names::label(
            self.names.get(&session.selector).map(String::as_str),
            self.titles.get(&session.selector).map(String::as_str),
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
        self.renaming = Some((session.selector.clone(), self.tab_label(session)));
        window.focus(&self.rename_focus);
        cx.notify();
    }

    /// Commit or drop the draft. An empty name restores the automatic label.
    pub(super) fn finish_rename(
        &mut self,
        commit: bool,
        refocus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((selector, draft)) = self.renaming.take() else {
            return;
        };
        let current = self
            .snapshot
            .session(&selector)
            .map(|(_, session)| self.tab_label(session));
        // An untouched draft must not freeze the automatic label as a custom name.
        if commit && current.as_deref() != Some(draft.trim()) {
            let draft = draft.trim();
            if draft.is_empty() {
                self.names.remove(&selector);
            } else {
                self.names.insert(selector, draft.to_owned());
            }
            if let Err(error) = names::save(&self.root, &self.names) {
                self.error = Some(format!("Rename not saved: {error:#}"));
            }
        }
        if refocus && let Some(terminal) = &self.terminal {
            terminal.read(cx).focus(window);
        }
        cx.notify();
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
}
