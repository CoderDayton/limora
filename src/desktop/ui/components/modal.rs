//! Dialogs. [`Modal`] is the whole frame, so every dialog has the same header,
//! keys and buttons; the rest are the pieces that go inside one.
use super::{glyph, icon_button, line, meta, zpx};
use crate::desktop::ui::theme::{
    icon, radius, size, space,
    token::{self, Tone},
};
use gpui::{
    AnyElement, App, ClickEvent, Context, Div, ElementId, FocusHandle, FontWeight,
    InteractiveElement, Interactivity, IntoElement, KeyDownEvent, ParentElement, RenderOnce,
    SharedString, Stateful, StatefulInteractiveElement, Styled, WeakEntity, Window, div,
    prelude::FluentBuilder,
};
use std::rc::Rc;

/// A dimmed layer over the whole window that blocks what is under it, with
/// its child centred. Callers attach `on_click` to dismiss.
pub(crate) fn modal_backdrop(id: impl Into<ElementId>) -> Stateful<Div> {
    div()
        .id(id)
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .bg(token::scrim())
        .occlude()
}

type Act<V> = Rc<dyn Fn(&mut V, &mut Window, &mut Context<V>)>;
type Keys<V> = Box<dyn Fn(&mut V, &KeyDownEvent, &mut Window, &mut Context<V>) -> bool>;

fn press<V: 'static>(
    view: &WeakEntity<V>,
    act: &Act<V>,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    let (view, act) = (view.clone(), act.clone());
    move |_, window, cx| {
        let _ = view.update(cx, |this, cx| act(this, window, cx));
    }
}

/// A dialog of the view `V`: a header with a close button, the children, and
/// a row of buttons in the order they are added. Escape closes it and Enter
/// submits it, from any input inside.
#[derive(IntoElement)]
pub(crate) struct Modal<V: 'static> {
    view: WeakEntity<V>,
    panel: Stateful<Div>,
    close: Act<V>,
    back: Option<Act<V>>,
    title: Option<SharedString>,
    children: Vec<AnyElement>,
    aside: Option<AnyElement>,
    buttons: Vec<Stateful<Div>>,
    wide: bool,
    below: Vec<AnyElement>,
    enter: Option<Act<V>>,
    keys: Option<Keys<V>>,
}

impl<V: 'static> Modal<V> {
    pub(crate) fn new(
        id: impl Into<ElementId>,
        width: f32,
        focus: &FocusHandle,
        close: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
        cx: &Context<V>,
    ) -> Self {
        Self {
            view: cx.weak_entity(),
            // Clicks inside it never reach the backdrop.
            panel: div()
                .id(id)
                .track_focus(focus)
                .on_click(|_, _, cx| cx.stop_propagation())
                .w(zpx(width)),
            close: Rc::new(close),
            back: None,
            title: None,
            children: Vec::new(),
            aside: None,
            buttons: Vec::new(),
            wide: false,
            below: Vec::new(),
            enter: None,
            keys: None,
        }
    }

    /// A "Back" link above the title. The close button moves up to its row.
    pub(crate) fn back(
        mut self,
        act: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
    ) -> Self {
        self.back = Some(Rc::new(act));
        self
    }

    pub(crate) fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// A muted paragraph, in order with the children.
    pub(crate) fn note(self, text: impl Into<SharedString>) -> Self {
        self.child(modal_note(text))
    }

    /// What goes at the left end of the button row.
    pub(crate) fn aside(mut self, aside: impl IntoElement) -> Self {
        self.aside = Some(aside.into_any_element());
        self
    }

    /// Buttons fill the width of the dialog.
    pub(crate) fn wide(mut self) -> Self {
        self.wide = true;
        self
    }

    /// What goes under the buttons.
    pub(crate) fn below(mut self, element: impl IntoElement) -> Self {
        self.below.push(element.into_any_element());
        self
    }

    fn add(
        mut self,
        text: impl Into<SharedString>,
        tone: Option<Tone>,
        act: Option<Act<V>>,
    ) -> Self {
        let id = ("modal-button", self.buttons.len());
        let button = modal_button(id, text, tone);
        self.buttons.push(match act {
            Some(act) => button.on_click(press(&self.view, &act)),
            None => button.opacity(0.45).cursor_default(),
        });
        self
    }

    pub(crate) fn button(
        self,
        text: impl Into<SharedString>,
        act: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
    ) -> Self {
        self.add(text, None, Some(Rc::new(act)))
    }

    /// A "Cancel" button that closes the dialog.
    pub(crate) fn cancel(self) -> Self {
        let close = self.close.clone();
        self.add("Cancel", None, Some(close))
    }

    /// The main button, dimmed until `ready`. Only a click runs it.
    pub(crate) fn action(
        self,
        text: impl Into<SharedString>,
        tone: Tone,
        ready: bool,
        act: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
    ) -> Self {
        let act: Act<V> = Rc::new(act);
        self.add(text, Some(tone), ready.then_some(act))
    }

    /// What Enter does in a dialog with no main button.
    pub(crate) fn on_enter(
        mut self,
        act: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
    ) -> Self {
        self.enter = Some(Rc::new(act));
        self
    }

    /// The main button, which Enter runs too. Enter can come before the frame
    /// that shows `ready`, so `act` checks for itself.
    pub(crate) fn submit(
        mut self,
        text: impl Into<SharedString>,
        tone: Tone,
        ready: bool,
        act: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
    ) -> Self {
        let act: Act<V> = Rc::new(act);
        self.enter = Some(act.clone());
        self.add(text, Some(tone), ready.then_some(act))
    }

    /// Keys of the dialog's own, asked before Escape and Enter. It says
    /// whether it took the key.
    pub(crate) fn keys(
        mut self,
        keys: impl Fn(&mut V, &KeyDownEvent, &mut Window, &mut Context<V>) -> bool + 'static,
    ) -> Self {
        self.keys = Some(Box::new(keys));
        self
    }
}

impl<V: 'static> ParentElement for Modal<V> {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl<V: 'static> InteractiveElement for Modal<V> {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.panel.interactivity()
    }
}

impl<V: 'static> RenderOnce for Modal<V> {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let close =
            icon_button("dialog-close", icon::CLOSE).on_click(press(&self.view, &self.close));
        let title = self.title.map(modal_title);
        let row = || div().flex().items_center();
        let panel = match self.back {
            Some(back) => self
                .panel
                .child(
                    row()
                        .justify_between()
                        .child(back_link().on_click(press(&self.view, &back)))
                        .child(close),
                )
                .children(title),
            None => self.panel.child(
                row()
                    .gap(zpx(space::S12))
                    .child(div().flex_1().min_w_0().children(title))
                    .child(close),
            ),
        };
        let wide = self.wide;
        let footed = self.aside.is_some() || !self.buttons.is_empty();
        let buttons = self
            .buttons
            .into_iter()
            .map(|button| button.when(wide, |button| button.flex_1().justify_center()));
        let footer = row()
            .mt(zpx(space::S4))
            .justify_end()
            .gap(zpx(space::S8))
            .children(
                self.aside
                    .map(|aside| div().flex_1().min_w_0().child(aside)),
            )
            .children(buttons);
        let (view, on_close, on_enter, keys) = (self.view, self.close, self.enter, self.keys);
        panel
            .flex()
            .flex_col()
            .gap(zpx(space::S14))
            .p(zpx(space::S24))
            .rounded(zpx(radius::XXL))
            .bg(token::pane())
            .border(line())
            .border_color(token::border())
            .shadow_lg()
            .children(self.children)
            .when(footed, |panel| panel.child(footer))
            .children(self.below)
            .on_key_down(move |event, window, cx| {
                let taken = view.update(cx, |this, cx| {
                    if keys
                        .as_ref()
                        .is_some_and(|keys| keys(this, event, window, cx))
                    {
                        return true;
                    }
                    let act = match event.keystroke.key.as_str() {
                        "escape" => Some(&on_close),
                        "enter" => on_enter.as_ref(),
                        _ => None,
                    };
                    if let Some(act) = act {
                        act(this, window, cx);
                    }
                    act.is_some()
                });
                if taken.unwrap_or(false) {
                    cx.stop_propagation();
                }
            })
    }
}

fn back_link() -> Stateful<Div> {
    div()
        .id("dialog-back")
        .flex()
        .items_center()
        .gap(zpx(space::S6))
        .text_size(zpx(size::SMALL))
        .text_color(token::text_muted())
        .cursor_pointer()
        .hover(|link| link.text_color(token::text()))
        .child(glyph(
            icon::CHEVRON_LEFT,
            size::ICON_SMALL,
            token::text_muted(),
        ))
        .child("Back")
}

fn modal_title(text: SharedString) -> Div {
    div()
        .truncate()
        .text_size(zpx(22.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(text)
}

/// A key name in a small outlined chip, such as "Enter".
pub(crate) fn key_hint(key: &'static str) -> Div {
    div()
        .flex_none()
        .px(zpx(space::S8))
        .rounded(zpx(radius::SM))
        .border(line())
        .border_color(token::border())
        .child(meta(key))
}

pub(crate) fn modal_button(
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
    tone: Option<Tone>,
) -> Stateful<Div> {
    let text = text.into();
    let button = div()
        .id(id)
        .h(zpx(size::ROW + 4.))
        .px(zpx(space::S14))
        .flex()
        .items_center()
        .gap(zpx(space::S10))
        .rounded(zpx(size::CONTROL_RADIUS))
        .border(line())
        .cursor_pointer()
        .child(text);
    match tone {
        Some(tone) => button
            .bg(tone.solid())
            .border_color(tone.solid())
            .text_color(token::app())
            .font_weight(FontWeight::SEMIBOLD)
            .hover(|button| button.opacity(0.9)),
        None => button
            .bg(token::raised())
            .border_color(token::border())
            .hover(|button| button.bg(token::hover_raised())),
    }
}

/// What the dialog is about, such as a folder, in a box of its own.
pub(crate) fn modal_row(glyph_icon: &'static str, text: impl Into<SharedString>) -> Div {
    div()
        .px(zpx(space::S12))
        .py(zpx(space::S10))
        .flex()
        .items_center()
        .gap(zpx(space::S10))
        .rounded(zpx(radius::MD))
        .bg(token::raised())
        .border(line())
        .border_color(token::border())
        .child(glyph(glyph_icon, size::ICON_SMALL, token::text_muted()))
        .child(meta(text).min_w_0().truncate())
}

pub(crate) fn modal_notice(glyph_icon: &'static str, text: impl Into<SharedString>) -> Div {
    div()
        .px(zpx(space::S12))
        .py(zpx(space::S8))
        .flex()
        .items_center()
        .gap(zpx(space::S10))
        .rounded(zpx(radius::MD))
        .bg(Tone::Danger.tint())
        .text_size(zpx(size::SMALL))
        .text_color(Tone::Danger.solid())
        .child(glyph(glyph_icon, size::ICON_SMALL, Tone::Danger.solid()))
        .child(div().flex_1().min_w_0().child(text.into()))
}

pub(crate) fn modal_note(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(zpx(size::SMALL))
        .text_color(token::text_muted())
        .child(text.into())
}

#[cfg(test)]
mod tests {
    use super::super::{Input, InputState};
    use super::*;
    use gpui::{AppContext, Entity, Render, TestAppContext};

    struct Host {
        focus: FocusHandle,
        name: Entity<InputState>,
        ready: bool,
        log: Vec<&'static str>,
    }

    impl Render for Host {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            Modal::new(
                "host",
                400.,
                &self.focus,
                |this: &mut Self, _, _| this.log.push("close"),
                cx,
            )
            .keys(|this, event, _, _| {
                let own = event.keystroke.key == "tab";
                if own {
                    this.log.push("tab");
                }
                own
            })
            .title("Host")
            .child(Input::new(&self.name))
            .cancel()
            .submit("Go", Tone::Accent, self.ready, |this, _, _| {
                this.log.push("go")
            })
        }
    }

    #[gpui::test]
    fn keys_pressed_in_an_input_reach_the_dialog(cx: &mut TestAppContext) {
        let (host, cx) = cx.add_window_view(|window, cx| Host {
            focus: cx.focus_handle(),
            name: cx.new(|cx| InputState::new("", window, cx)),
            ready: false,
            log: Vec::new(),
        });
        let name = cx.update(|_, cx| host.read(cx).name.clone());
        cx.update(|window, cx| InputState::focus(&name, window, cx));
        cx.refresh().unwrap();
        cx.simulate_input("ab");
        cx.simulate_keystrokes("tab enter escape");
        cx.update(|_, cx| {
            assert_eq!(host.read(cx).log, ["tab", "go", "close"]);
            assert_eq!(name.read(cx).text(), "ab");
        });
    }
}
