//! The "Edit space" dialog: a space's name and its optional icon.
use crate::desktop::{
    shell::{Dialog, Shell},
    spaces,
    tabs::names,
    ui::{
        components::{glyph, label, line, modal_button, modal_panel, zpx},
        theme::{self, SPACE_ICONS, radius, size, space, token},
    },
    workspace,
};
use gpui::{
    Context, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div,
};
use std::path::PathBuf;

const WIDTH: f32 = 480.;

/// A space being edited: its folder and the draft of its name and icon.
pub(crate) struct SpaceEdit {
    path: PathBuf,
    name: String,
    icon: Option<String>,
}

impl Shell {
    pub(crate) fn start_space_edit(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let space = self.snapshot.spaces.iter().find(|space| space.path == path);
        self.space_edit = Some(SpaceEdit {
            name: space.map(|space| space.name.clone()).unwrap_or_default(),
            icon: space.and_then(|space| space.icon.clone()),
            path: path.clone(),
        });
        self.show_dialog(Dialog::EditSpace(path), window, cx);
    }

    pub(crate) fn edit_space_dialog(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (name, chosen) = self
            .space_edit
            .as_ref()
            .map(|edit| (edit.name.clone(), edit.icon.clone()))
            .unwrap_or_default();
        let header = self.dialog_header("Edit space", cx).into_any_element();
        let initial = name
            .chars()
            .next()
            .unwrap_or('?')
            .to_uppercase()
            .to_string();
        let tint = theme::badge(&name);
        let option = |id: SharedString, on: bool| {
            div()
                .id(id)
                .size(zpx(40.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(zpx(radius::MD))
                .cursor_pointer()
                .border(line())
                .border_color(if on { token::focus() } else { token::border() })
                .bg(if on {
                    token::Tone::Accent.tint_strong()
                } else {
                    token::app()
                })
                .hover(|option| option.bg(token::raised()))
        };
        let letter = option("space-icon-none".into(), chosen.is_none())
            .text_size(zpx(18.))
            .text_color(tint)
            .child(initial)
            .on_click(cx.listener(|this, _, _, cx| this.pick_space_icon(None, cx)));
        let icons = SPACE_ICONS.iter().map(|(key, path)| {
            let key = (*key).to_owned();
            option(
                SharedString::from(format!("space-icon-{key}")),
                chosen.as_deref() == Some(key.as_str()),
            )
            .child(glyph(path, size::ICON, token::text()))
            .on_click(
                cx.listener(move |this, _, _, cx| this.pick_space_icon(Some(key.clone()), cx)),
            )
        });
        let cells: Vec<_> = std::iter::once(letter.into_any_element())
            .chain(icons.map(IntoElement::into_any_element))
            .collect();
        modal_panel("edit-space", WIDTH)
            .track_focus(&self.dialog_focus)
            .on_key_down(cx.listener(Self::edit_space_key))
            .child(header)
            .child(label("NAME"))
            .child(
                div()
                    .h(zpx(size::ROW + 6.))
                    .px(zpx(space::S12))
                    .flex()
                    .items_center()
                    .rounded(zpx(radius::MD))
                    .bg(token::app())
                    .border(line())
                    .border_color(token::focus())
                    .text_size(zpx(size::SMALL))
                    .text_color(token::text())
                    .child(format!("{name}▏")),
            )
            .child(label("ICON").mt(zpx(space::S4)))
            .child(div().flex().flex_wrap().gap(zpx(space::S6)).children(cells))
            .child(
                div()
                    .mt(zpx(space::S4))
                    .flex()
                    .justify_end()
                    .gap(zpx(space::S8))
                    .child(
                        modal_button("edit-cancel", "Cancel", None).on_click(
                            cx.listener(|this, _, window, cx| this.close_dialog(window, cx)),
                        ),
                    )
                    .child(
                        modal_button("edit-save", "Save", Some(theme::token::Tone::Accent))
                            .on_click(
                                cx.listener(|this, _, window, cx| this.save_space_edit(window, cx)),
                            ),
                    ),
            )
    }

    fn pick_space_icon(&mut self, icon: Option<String>, cx: &mut Context<Self>) {
        if let Some(edit) = &mut self.space_edit {
            edit.icon = icon;
            cx.notify();
        }
    }

    fn edit_space_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let keystroke = &event.keystroke;
        match keystroke.key.as_str() {
            "escape" => self.close_dialog(window, cx),
            "enter" => self.save_space_edit(window, cx),
            key => {
                if let Some(edit) = &mut self.space_edit
                    && !keystroke.modifiers.control
                    && !keystroke.modifiers.platform
                    && names::edit(&mut edit.name, key, keystroke.key_char.as_deref())
                {
                    cx.notify();
                }
            }
        }
        cx.stop_propagation();
    }

    /// Save the draft, show it at once, and close the dialog.
    fn save_space_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(SpaceEdit { path, name, icon }) = self.space_edit.take() else {
            return;
        };
        self.close_dialog(window, cx);
        // The folder's own name is the default, not a custom one.
        let name = Some(name.trim().to_owned())
            .filter(|name| !name.is_empty() && *name != workspace::folder_name(&path));
        if let Some(space) = self.snapshot.spaces.iter_mut().find(|s| s.path == path) {
            space.name = name
                .clone()
                .unwrap_or_else(|| workspace::folder_name(&path));
            space.icon = icon.clone();
        }
        let root = self.root.clone();
        cx.spawn(async move |this, cx| {
            let saved = cx
                .background_executor()
                .spawn(async move { spaces::edit(&root, &path, name, icon) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Err(error) = saved {
                    this.error = Some(format!("Space not saved: {error:#}"));
                }
                this.refresh(cx);
            });
        })
        .detach();
    }
}
