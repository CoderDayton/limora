//! A one-line text input's text, selection and editing, after GPUI Kit's
//! `InputState`. The editor's buffer does the work: undo, IME composition
//! and grapheme steps; its word motions move by word.
use crate::desktop::editor::core::{
    Rope,
    buffer::{Buffer, Selection},
    motion,
};
use gpui::{prelude::*, *};
use std::{ops::Range, time::Duration};

actions!(
    text_input,
    [
        Backspace,
        Delete,
        DeleteWordLeft,
        DeleteWordRight,
        Left,
        Right,
        SelectLeft,
        SelectRight,
        WordLeft,
        WordRight,
        SelectWordLeft,
        SelectWordRight,
        Home,
        End,
        SelectHome,
        SelectEnd,
        SelectAll,
        Copy,
        Cut,
        Paste,
        Undo,
        Redo
    ]
);

/// The key context the bindings apply in.
pub(super) const CONTEXT: &str = "TextInput";
/// How long the caret stays lit, and dark, while it blinks.
const BLINK: Duration = Duration::from_millis(530);
/// The longest text an input takes by default.
const MAX_LEN: usize = 4096;

struct Bindings;
impl Global for Bindings {}

fn bind(cx: &mut App) {
    if cx.try_global::<Bindings>().is_some() {
        return;
    }
    cx.set_global(Bindings);
    let at = Some(CONTEXT);
    cx.bind_keys([
        KeyBinding::new("backspace", Backspace, at),
        KeyBinding::new("shift-backspace", Backspace, at),
        KeyBinding::new("delete", Delete, at),
        KeyBinding::new("ctrl-backspace", DeleteWordLeft, at),
        KeyBinding::new("ctrl-delete", DeleteWordRight, at),
        KeyBinding::new("left", Left, at),
        KeyBinding::new("right", Right, at),
        KeyBinding::new("shift-left", SelectLeft, at),
        KeyBinding::new("shift-right", SelectRight, at),
        KeyBinding::new("ctrl-left", WordLeft, at),
        KeyBinding::new("ctrl-right", WordRight, at),
        KeyBinding::new("ctrl-shift-left", SelectWordLeft, at),
        KeyBinding::new("ctrl-shift-right", SelectWordRight, at),
        KeyBinding::new("home", Home, at),
        KeyBinding::new("end", End, at),
        KeyBinding::new("shift-home", SelectHome, at),
        KeyBinding::new("shift-end", SelectEnd, at),
        KeyBinding::new("ctrl-a", SelectAll, at),
        KeyBinding::new("ctrl-c", Copy, at),
        KeyBinding::new("ctrl-insert", Copy, at),
        KeyBinding::new("ctrl-x", Cut, at),
        KeyBinding::new("ctrl-v", Paste, at),
        KeyBinding::new("shift-insert", Paste, at),
        KeyBinding::new("ctrl-z", Undo, at),
        KeyBinding::new("ctrl-shift-z", Redo, at),
        KeyBinding::new("ctrl-y", Redo, at),
    ]);
    if crate::desktop::platform::keys::MAC {
        cx.bind_keys([
            KeyBinding::new("alt-backspace", DeleteWordLeft, at),
            KeyBinding::new("alt-delete", DeleteWordRight, at),
            KeyBinding::new("alt-left", WordLeft, at),
            KeyBinding::new("alt-right", WordRight, at),
            KeyBinding::new("alt-shift-left", SelectWordLeft, at),
            KeyBinding::new("alt-shift-right", SelectWordRight, at),
            KeyBinding::new("cmd-left", Home, at),
            KeyBinding::new("cmd-right", End, at),
            KeyBinding::new("cmd-shift-left", SelectHome, at),
            KeyBinding::new("cmd-shift-right", SelectEnd, at),
            KeyBinding::new("cmd-a", SelectAll, at),
            KeyBinding::new("cmd-c", Copy, at),
            KeyBinding::new("cmd-x", Cut, at),
            KeyBinding::new("cmd-v", Paste, at),
            KeyBinding::new("cmd-z", Undo, at),
            KeyBinding::new("cmd-shift-z", Redo, at),
        ]);
    }
}

/// The text changed by typing, pasting, undo or the clear button; not by
/// [`InputState::set_text`].
pub(crate) struct Changed;

pub(crate) struct InputState {
    buffer: Buffer,
    pub(super) focus: FocusHandle,
    pub(super) placeholder: SharedString,
    /// IME text still being composed, as bytes.
    pub(super) marked: Option<Range<usize>>,
    /// How far the text is scrolled left to keep the caret in view.
    pub(super) scroll: Pixels,
    /// The text as last drawn, and where: the pointer maps through it.
    pub(super) line: Option<ShapedLine>,
    pub(super) bounds: Option<Bounds<Pixels>>,
    pub(super) caret_on: bool,
    /// Where the right-click menu is open.
    pub(super) menu: Option<Point<Pixels>>,
    selecting: bool,
    /// Typed into since the last blink, so the caret stays lit.
    typed: bool,
    blinker: Task<()>,
    _focus: [Subscription; 2],
}

impl EventEmitter<Changed> for InputState {}

impl InputState {
    pub(crate) fn new(
        placeholder: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        bind(cx);
        let focus = cx.focus_handle();
        let focused = cx.on_focus(&focus, window, |this, window, cx| this.blink(window, cx));
        let blurred = cx.on_blur(&focus, window, |this, _, cx| {
            this.selecting = false;
            this.menu = None;
            this.blinker = Task::ready(());
            cx.notify();
        });
        Self {
            buffer: Buffer::new(""),
            focus,
            placeholder: placeholder.into(),
            marked: None,
            scroll: px(0.),
            line: None,
            bounds: None,
            caret_on: true,
            menu: None,
            selecting: false,
            typed: false,
            blinker: Task::ready(()),
            _focus: [focused, blurred],
        }
    }

    pub(crate) fn text(&self) -> String {
        self.buffer.text().to_string()
    }

    pub(super) fn rope(&self) -> &Rope {
        self.buffer.text()
    }

    pub(super) fn selection(&self) -> Selection {
        self.buffer.primary()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.buffer.text().len() == 0
    }

    /// Give `input` keyboard focus.
    pub(crate) fn focus(input: &Entity<Self>, window: &mut Window, cx: &mut App) {
        let focus = input.read(cx).focus.clone();
        window.focus(&focus, cx);
    }

    pub(crate) fn focused(&self, window: &Window) -> bool {
        self.focus.is_focused(window)
    }

    pub(crate) fn focus_handle(&self) -> FocusHandle {
        self.focus.clone()
    }

    /// Type `text` after what is there, for keys that arrive before the
    /// input has focus.
    pub(crate) fn append(&mut self, text: &str, cx: &mut Context<Self>) {
        let end = self.rope().len();
        self.select(end..end, false);
        self.replace(text, cx);
    }

    pub(crate) fn set_placeholder(&mut self, placeholder: impl Into<SharedString>) {
        self.placeholder = placeholder.into();
    }

    /// Put `text` in, selected, as a find box does with the selected word.
    /// Undo goes back to what was there.
    pub(crate) fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        let text = one_line(text, MAX_LEN);
        let all = 0..self.rope().len();
        if self.buffer.apply(vec![(all, text.clone())]).is_ok() {
            let _ = self.buffer.set_selections(vec![Selection {
                anchor: 0,
                head: text.len(),
            }]);
        }
        cx.notify();
    }

    /// Empty the input, as its clear button does.
    pub(crate) fn clear(&mut self, cx: &mut Context<Self>) {
        self.select(0..self.rope().len(), false);
        self.replace("", cx);
    }

    fn blink(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.caret_on = true;
        cx.notify();
        self.blinker = cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(BLINK).await;
                let on = this.update(cx, |this, cx| {
                    this.caret_on = std::mem::take(&mut this.typed) || !this.caret_on;
                    cx.notify();
                });
                if on.is_err() {
                    break;
                }
            }
        });
    }

    /// The caret lit after anything moves it, so it never vanishes mid-edit.
    fn moved(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.blink(window, cx);
        window.notify_text_selection_changed(&self.focus);
    }

    fn select(&mut self, range: Range<usize>, reversed: bool) {
        let (anchor, head) = if reversed {
            (range.end, range.start)
        } else {
            (range.start, range.end)
        };
        let _ = self.buffer.set_selections(vec![Selection { anchor, head }]);
    }

    fn move_to(&mut self, at: usize, extend: bool, window: &mut Window, cx: &mut Context<Self>) {
        let anchor = if extend { self.selection().anchor } else { at };
        let _ = self
            .buffer
            .set_selections(vec![Selection { anchor, head: at }]);
        self.moved(window, cx);
    }

    /// Replace the selection with `text`, cut to one line and the length cap.
    fn replace(&mut self, text: &str, cx: &mut Context<Self>) {
        let range = self.selection().range();
        let room = MAX_LEN.saturating_sub(self.rope().len() - range.len());
        let text = one_line(text, room);
        if text.is_empty() && range.is_empty() {
            return;
        }
        if self.buffer.insert(&text).is_ok() {
            self.caret_on = true;
            self.typed = true;
            cx.emit(Changed);
            cx.notify();
        }
    }

    /// Delete the selection, or from the caret to `end` when there is none.
    fn delete_to(&mut self, end: usize, cx: &mut Context<Self>) {
        let head = self.selection().head;
        if self.selection().range().is_empty() {
            self.select(end.min(head)..end.max(head), false);
        }
        self.replace("", cx);
    }

    fn step(&self, forward: bool) -> usize {
        let head = self.selection().head;
        if forward {
            self.buffer.next_grapheme(head)
        } else {
            self.buffer.previous_grapheme(head)
        }
    }

    fn backspace(&mut self, _: &Backspace, _: &mut Window, cx: &mut Context<Self>) {
        self.delete_to(self.step(false), cx);
    }
    fn delete(&mut self, _: &Delete, _: &mut Window, cx: &mut Context<Self>) {
        self.delete_to(self.step(true), cx);
    }
    fn delete_word_left(&mut self, _: &DeleteWordLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.delete_to(self.word(false), cx);
    }
    fn delete_word_right(&mut self, _: &DeleteWordRight, _: &mut Window, cx: &mut Context<Self>) {
        self.delete_to(self.word(true), cx);
    }
    fn left(&mut self, _: &Left, window: &mut Window, cx: &mut Context<Self>) {
        let range = self.selection().range();
        let at = if range.is_empty() {
            self.step(false)
        } else {
            range.start
        };
        self.move_to(at, false, window, cx);
    }
    fn right(&mut self, _: &Right, window: &mut Window, cx: &mut Context<Self>) {
        let range = self.selection().range();
        let at = if range.is_empty() {
            self.step(true)
        } else {
            range.end
        };
        self.move_to(at, false, window, cx);
    }
    fn select_left(&mut self, _: &SelectLeft, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.step(false), true, window, cx);
    }
    fn select_right(&mut self, _: &SelectRight, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.step(true), true, window, cx);
    }
    fn word(&self, forward: bool) -> usize {
        let head = self.selection().head;
        if forward {
            motion::word_right(self.rope(), head)
        } else {
            motion::word_left(self.rope(), head)
        }
    }
    fn word_left(&mut self, _: &WordLeft, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.word(false), false, window, cx);
    }
    fn word_right(&mut self, _: &WordRight, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.word(true), false, window, cx);
    }
    fn select_word_left(
        &mut self,
        _: &SelectWordLeft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_to(self.word(false), true, window, cx);
    }
    fn select_word_right(
        &mut self,
        _: &SelectWordRight,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_to(self.word(true), true, window, cx);
    }
    fn home(&mut self, _: &Home, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, false, window, cx);
    }
    fn end(&mut self, _: &End, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.rope().len(), false, window, cx);
    }
    fn select_home(&mut self, _: &SelectHome, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, true, window, cx);
    }
    fn select_end(&mut self, _: &SelectEnd, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.rope().len(), true, window, cx);
    }
    pub(super) fn select_all(
        &mut self,
        _: &SelectAll,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select(0..self.rope().len(), false);
        self.moved(window, cx);
    }
    pub(super) fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        let range = self.selection().range();
        if !range.is_empty() {
            let text = self.rope().slice(range).to_string();
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }
    pub(super) fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        self.copy(&Copy, window, cx);
        self.replace("", cx);
    }
    pub(super) fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.replace(&text, cx);
        }
    }
    fn undo(&mut self, _: &Undo, _: &mut Window, cx: &mut Context<Self>) {
        if self.buffer.undo().is_some() {
            cx.emit(Changed);
            cx.notify();
        }
    }
    fn redo(&mut self, _: &Redo, _: &mut Window, cx: &mut Context<Self>) {
        if self.buffer.redo().is_some() {
            cx.emit(Changed);
            cx.notify();
        }
    }

    /// Every editing action, for the input's element to listen on.
    pub(super) fn actions(
        state: &Entity<Self>,
        element: Stateful<Div>,
        window: &Window,
    ) -> Stateful<Div> {
        macro_rules! on {
            ($element:expr, $($handler:ident),*) => {
                $element$(.on_action(window.listener_for(state, Self::$handler)))*
            };
        }
        on!(
            element,
            backspace,
            delete,
            delete_word_left,
            delete_word_right,
            left,
            right,
            select_left,
            select_right,
            word_left,
            word_right,
            select_word_left,
            select_word_right,
            home,
            end,
            select_home,
            select_end,
            select_all,
            copy,
            cut,
            paste,
            undo,
            redo
        )
    }

    /// The byte under a window x, through the text as last drawn.
    fn index_at(&self, x: Pixels) -> usize {
        match (&self.line, self.bounds) {
            (Some(line), Some(bounds)) if !self.is_empty() => {
                line.closest_index_for_x(x - bounds.left() + self.scroll)
            }
            _ => 0,
        }
    }

    /// A press: place the caret, extend with Shift; a double press takes the
    /// word, a triple the whole text.
    pub(super) fn press(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus.clone(), cx);
        let at = self.index_at(event.position.x);
        match event.click_count {
            1 => {
                self.selecting = true;
                self.move_to(at, event.modifiers.shift, window, cx);
            }
            2 => {
                self.select(motion::word_at(self.rope(), at), false);
                self.moved(window, cx);
                self.offer_selection(cx);
            }
            _ => {
                self.select(0..self.rope().len(), false);
                self.moved(window, cx);
                self.offer_selection(cx);
            }
        }
    }

    /// A right press opens the menu. Outside the selection it moves the caret
    /// there first.
    pub(super) fn open_menu(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus.clone(), cx);
        let at = self.index_at(event.position.x);
        let range = self.selection().range();
        if range.is_empty() || at < range.start || at > range.end {
            self.move_to(at, false, window, cx);
        }
        self.menu = Some(event.position);
        cx.stop_propagation();
        cx.notify();
    }

    pub(super) fn close_menu(&mut self, cx: &mut Context<Self>) {
        if self.menu.take().is_some() {
            cx.notify();
        }
    }

    /// A drag after a press extends the selection; past either end the text
    /// scrolls as the caret follows.
    pub(super) fn drag(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.selecting && event.pressed_button == Some(MouseButton::Left) {
            let at = self.index_at(event.position.x);
            if at != self.selection().head {
                self.move_to(at, true, window, cx);
            }
        }
    }

    pub(super) fn release(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.selecting) {
            self.offer_selection(cx);
        }
    }

    /// Selected text is the primary selection, for middle-click paste.
    fn offer_selection(&self, _cx: &mut Context<Self>) {
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        {
            let range = self.selection().range();
            if !range.is_empty() {
                let text = self.rope().slice(range).to_string();
                _cx.write_to_primary(ClipboardItem::new_string(text));
            }
        }
    }

    /// A middle press pastes the primary selection where it lands.
    pub(super) fn middle_press(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus.clone(), cx);
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        if let Some(text) = cx.read_from_primary().and_then(|item| item.text()) {
            self.move_to(self.index_at(event.position.x), false, window, cx);
            self.replace(&text, cx);
        }
        #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
        let _ = event;
    }

    fn utf16(&self, range: Range<usize>) -> Range<usize> {
        self.rope().byte_to_utf16_idx(range.start)..self.rope().byte_to_utf16_idx(range.end)
    }

    fn bytes(&self, range: Range<usize>) -> Range<usize> {
        let at = |i: usize| {
            self.rope()
                .utf16_to_byte_idx(i.min(self.rope().len_utf16()))
        };
        let (a, b) = (at(range.start), at(range.end));
        a.min(b)..a.max(b)
    }
}

/// `text`'s first line, without control characters, cut to `room` bytes.
fn one_line(text: &str, room: usize) -> String {
    let mut out = String::new();
    for ch in text
        .lines()
        .next()
        .unwrap_or("")
        .chars()
        .filter(|ch| !ch.is_control())
    {
        if out.len() + ch.len_utf8() > room {
            break;
        }
        out.push(ch);
    }
    out
}

/// Typing and IME, through the platform's text input.
impl EntityInputHandler for InputState {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let bytes = self.bytes(range);
        *actual = Some(self.utf16(bytes.clone()));
        Some(self.rope().slice(bytes).to_string())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let selection = self.selection();
        Some(UTF16Selection {
            range: self.utf16(selection.range()),
            reversed: selection.head < selection.anchor,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.clone().map(|range| self.utf16(range))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        self.buffer.commit_composition();
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(range) = range.map(|range| self.bytes(range)).or(self.marked.take()) {
            self.select(range, false);
        }
        self.replace(text, cx);
        self.marked = None;
        self.buffer.commit_composition();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.buffer.begin_composition();
        let range = range
            .map(|range| self.bytes(range))
            .or(self.marked.clone())
            .unwrap_or(self.selection().range());
        let start = range.start;
        self.select(range, false);
        self.replace(text, cx);
        self.marked = (!text.is_empty()).then(|| start..start + text.len());
        if let Some(selected) = selected {
            let base = self.rope().byte_to_utf16_idx(start);
            let picked = self.bytes(base + selected.start..base + selected.end);
            self.select(picked, false);
        }
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let line = self.line.as_ref()?;
        let range = self.bytes(range);
        let left = bounds.left() - self.scroll;
        Some(Bounds::from_corners(
            point(left + line.x_for_index(range.start), bounds.top()),
            point(left + line.x_for_index(range.end), bounds.bottom()),
        ))
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let at = self.index_at(point.x);
        Some(self.rope().byte_to_utf16_idx(at))
    }
}

#[cfg(test)]
mod tests {
    use super::{InputState, one_line};
    use crate::desktop::ui::components::Input;
    use gpui::{
        AppContext, Context, Entity, IntoElement, Render, TestAppContext, VisualTestContext, Window,
    };

    struct Host(Entity<InputState>);

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            Input::new(&self.0)
        }
    }

    fn text(input: &Entity<InputState>, cx: &mut VisualTestContext) -> String {
        cx.update(|_, cx| input.read(cx).text())
    }

    #[gpui::test]
    fn keys_edit_select_undo_and_cut(cx: &mut TestAppContext) {
        let (host, cx) =
            cx.add_window_view(|window, cx| Host(cx.new(|cx| InputState::new("", window, cx))));
        let input = cx.update(|_, cx| host.read(cx).0.clone());
        cx.update(|window, cx| InputState::focus(&input, window, cx));
        cx.refresh().unwrap();
        cx.simulate_input("héllo wörld");
        cx.simulate_keystrokes("ctrl-backspace");
        assert_eq!(text(&input, cx), "héllo ");
        cx.simulate_keystrokes("ctrl-z");
        assert_eq!(text(&input, cx), "héllo wörld");
        cx.simulate_keystrokes("home shift-end ctrl-x");
        assert_eq!(text(&input, cx), "");
        let cut = cx.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()));
        assert_eq!(cut.as_deref(), Some("héllo wörld"));
        cx.simulate_keystrokes("ctrl-v left left backspace");
        assert_eq!(text(&input, cx), "héllo wöld");
    }

    struct Narrow(Entity<InputState>);

    impl Render for Narrow {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            use gpui::{Styled, div, px};
            gpui::ParentElement::child(div(), Input::new(&self.0).w(px(120.)).h(px(60.)))
        }
    }

    #[gpui::test]
    fn blur_unscrolls_and_a_click_in_the_padding_places_the_caret(cx: &mut TestAppContext) {
        let (host, cx) =
            cx.add_window_view(|window, cx| Narrow(cx.new(|cx| InputState::new("", window, cx))));
        let input = cx.update(|_, cx| host.read(cx).0.clone());
        cx.update(|window, cx| {
            window.activate_window();
            InputState::focus(&input, window, cx);
        });
        cx.refresh().unwrap();
        let text = "a line much longer than the input is wide, so it scrolls";
        cx.simulate_input(text);
        cx.refresh().unwrap();
        cx.run_until_parked();
        assert!(cx.update(|_, cx| input.read(cx).scroll > gpui::px(0.)));

        cx.update(|window, cx| window.blur(cx));
        cx.refresh().unwrap();
        cx.run_until_parked();
        assert!(cx.update(|_, cx| input.read(cx).scroll == gpui::px(0.)));

        // Well above the line of text, still inside the frame.
        cx.simulate_click(gpui::point(gpui::px(30.), gpui::px(4.)), Default::default());
        cx.update(|window, cx| {
            let state = input.read(cx);
            assert!(state.focused(window));
            assert!(state.selection().head < text.len() / 2);
        });
    }

    #[gpui::test]
    fn a_right_press_opens_the_menu_and_escape_only_closes_it(cx: &mut TestAppContext) {
        let (host, cx) =
            cx.add_window_view(|window, cx| Narrow(cx.new(|cx| InputState::new("", window, cx))));
        let input = cx.update(|_, cx| host.read(cx).0.clone());
        cx.update(|window, cx| InputState::focus(&input, window, cx));
        cx.refresh().unwrap();
        cx.simulate_input("one two");
        cx.simulate_keystrokes("ctrl-a");
        cx.refresh().unwrap();
        let at = gpui::point(gpui::px(12.), gpui::px(30.));
        cx.simulate_mouse_down(at, gpui::MouseButton::Right, Default::default());
        cx.update(|_, cx| {
            let state = input.read(cx);
            assert!(state.menu.is_some());
            assert_eq!(state.selection().range(), 0.."one two".len());
        });
        cx.refresh().unwrap();
        cx.simulate_keystrokes("escape");
        cx.update(|window, cx| {
            let state = input.read(cx);
            assert!(state.menu.is_none() && state.focused(window));
            assert_eq!(state.text(), "one two");
        });
    }

    #[test]
    fn pasted_text_keeps_one_clean_line_within_the_cap() {
        assert_eq!(one_line("a\tb\nc", 10), "ab");
        assert_eq!(one_line("héllo", 3), "hé");
        assert_eq!(one_line("", 3), "");
    }
}
