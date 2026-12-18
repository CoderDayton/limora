//! Tab labels, and renaming a tab in place.
use super::names;
use crate::desktop::{
    shell::{Rename, Shell},
    ui::{
        components::{Input, InputState, zpx},
        theme::{self, space},
    },
    workspace,
};
use gpui::{
    AppContext, Context, Div, InteractiveElement, KeyDownEvent, MouseButton, ParentElement,
    Stateful, StatefulInteractiveElement, Styled, Window, div,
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
        // With agent titles off, an agent's tab is named after the agent.
        let front = crate::desktop::shell::format::front_program(session);
        let agent = !self.settings.flag("agents.title_tabs")
            && crate::desktop::agents::Detection::of(&self.settings).agent(front);
        names::label(
            self.names.get(&session.selector).map(String::as_str),
            (!agent).then_some(title),
            if agent { front } else { &session.program },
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
        self.finish_rename(true, false, window, cx);
        self.space_menu = None;
        let input = cx.new(|cx| InputState::new("", window, cx));
        input.update(cx, |input, cx| input.set_text(&draft, cx));
        let focus = input.read(cx).focus_handle();
        self._rename_blur = Some(cx.on_blur(&focus, window, |this, window, cx| {
            this.finish_rename(true, false, window, cx)
        }));
        self.renaming = Some((target, input));
        window.focus(&focus, cx);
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
        let Some((target, input)) = self.renaming.take() else {
            return;
        };
        self._rename_blur = None;
        let draft: String = input.read(cx).text().trim().chars().take(64).collect();
        let draft = draft.as_str();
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
        match event.keystroke.key.as_str() {
            "enter" => self.finish_rename(true, true, window, cx),
            "escape" => self.finish_rename(false, true, window, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    /// The draft of `target` as an edit field, while it is being renamed.
    pub(crate) fn rename_field(
        &self,
        target: &Rename,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let (renaming, input) = self.renaming.as_ref()?;
        (renaming == target).then(|| {
            div()
                .id("rename-field")
                .min_w_0()
                // Clicks in the field are not clicks on the tab under it.
                .on_click(|_, _, cx| cx.stop_propagation())
                // Nor the start of a tab drag when selecting text.
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_mouse_up(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
                .child(
                    Input::new(input)
                        .h(zpx(24.))
                        .min_w_0()
                        .w_full()
                        .pl(zpx(space::S6))
                        .rounded(zpx(theme::radius::Radius(5.)))
                        .on_key_down(cx.listener(Self::rename_key)),
                )
        })
    }
}
