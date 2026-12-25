use super::{
    CodeEditor,
    core::{LineType, Rope, buffer::Selection, motion::word_at, syntax::Token},
    input::{Copy as CopyText, Cut, Paste, SelectAll},
};
use crate::desktop::{
    platform::keys::keys,
    ui::components::{menu, menu_command, menu_separator, zpx},
};
use gpui::{prelude::*, *};

type Command = fn(&mut CodeEditor, &mut Window, &mut Context<CodeEditor>);

const MIN_WIDTH: f32 = 220.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Target {
    Selection,
    Symbol,
    Text,
    Blank,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct ContextMenu {
    at: Point<Pixels>,
    target: Target,
    clipboard: bool,
}

fn names_a_symbol(token: Option<Token>) -> bool {
    matches!(
        token,
        None | Some(Token::Plain | Token::Function | Token::Type | Token::Constant)
    )
}

pub(crate) fn target(text: &Rope, byte: usize, selected: bool, token: Option<Token>) -> Target {
    if selected {
        return Target::Selection;
    }
    let row = text.byte_to_line_idx(byte.min(text.len()), LineType::LF);
    if text
        .line(row, LineType::LF)
        .chars()
        .all(char::is_whitespace)
    {
        return Target::Blank;
    }
    let word = word_at(text, byte);
    let is_word = text
        .slice(word)
        .chars()
        .next()
        .is_some_and(|ch| ch.is_alphanumeric() || ch == '_');
    if is_word && names_a_symbol(token) {
        Target::Symbol
    } else {
        Target::Text
    }
}

impl CodeEditor {
    fn token_at(&self, byte: usize) -> Option<Token> {
        let word = word_at(self.text(), byte);
        let probe = if word.end == byte && word.start < byte {
            byte - 1
        } else {
            byte
        };
        let row = self.text().byte_to_line_idx(probe, LineType::LF);
        let column = probe - self.text().line_to_byte_idx(row, LineType::LF);
        self.syntax
            .colours(row)?
            .iter()
            .find(|run| run.bytes.contains(&column))
            .map(|run| run.token)
    }

    pub(crate) fn open_context_menu(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus(window, cx);
        let byte = self.point_to_byte(event.position);
        let inside = self
            .selections()
            .iter()
            .any(|s| !s.range().is_empty() && s.range().contains(&byte));
        if !inside {
            let _ = self.buffer.set_selections(vec![Selection::caret(byte)]);
            self.notify_selection(window, cx);
        }
        let clipboard = cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .is_some_and(|text| !text.is_empty());
        self.hover.hide();
        self.completions.clear();
        self.locations = None;
        self.context_menu = Some(ContextMenu {
            at: event.position,
            target: target(self.text(), byte, inside, self.token_at(byte)),
            clipboard,
        });
        cx.stop_propagation();
        cx.notify();
    }

    pub(crate) fn context_menu_overlay(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let open = self.context_menu?;
        Some(
            deferred(
                anchored()
                    .position(open.at)
                    .snap_to_window_with_margin(px(8.))
                    .child(self.context_menu_panel(open, cx)),
            )
            .with_priority(11)
            .into_any_element(),
        )
    }

    fn context_menu_panel(&self, open: ContextMenu, cx: &Context<Self>) -> impl IntoElement {
        let editable = !self.options.read_only;
        let navigate = open.target == Target::Symbol && self.can_navigate();
        let selection = open.target == Target::Selection;
        let line = matches!(open.target, Target::Symbol | Target::Text);
        let (cut, copy) = if selection {
            ("Cut", "Copy")
        } else {
            ("Cut Line", "Copy Line")
        };
        let command = |id: &'static str, text, shortcut, run: Command| {
            menu_command(id, text, shortcut, true).on_click(cx.listener(
                move |this, _, window, cx| {
                    this.context_menu = None;
                    run(this, window, cx);
                    cx.notify();
                },
            ))
        };
        menu("editor-context-menu", MIN_WIDTH)
            .w_auto()
            .min_w(zpx(MIN_WIDTH))
            .font_family(self.options.theme.popup_font.clone())
            .on_mouse_down_out(cx.listener(|this, event: &MouseDownEvent, _, cx| {
                let reopening = event.button == MouseButton::Right
                    && this.bounds.is_some_and(|b| b.contains(&event.position));
                if !reopening {
                    this.context_menu = None;
                    cx.notify();
                }
            }))
            .when(navigate, |menu| {
                menu.child(command(
                    "definition",
                    "Go to Definition",
                    "F12",
                    |this, _, cx| this.request_definition(cx),
                ))
                .child(command(
                    "references",
                    "Find References",
                    "Shift+F12",
                    |this, _, cx| this.request_references(cx),
                ))
                .child(menu_separator())
            })
            .when((selection || line) && editable, |menu| {
                menu.child(command(
                    "cut",
                    cut,
                    keys("Cmd+X", "Ctrl+X"),
                    |this, window, cx| this.cut(&Cut, window, cx),
                ))
            })
            .when(selection || line, |menu| {
                menu.child(command(
                    "copy",
                    copy,
                    keys("Cmd+C", "Ctrl+C"),
                    |this, window, cx| this.copy(&CopyText, window, cx),
                ))
            })
            .when(editable && open.clipboard, |menu| {
                menu.child(command(
                    "paste",
                    "Paste",
                    keys("Cmd+V", "Ctrl+V"),
                    |this, window, cx| this.paste(&Paste, window, cx),
                ))
            })
            .child(menu_separator())
            .child(command(
                "select-all",
                "Select All",
                keys("Cmd+A", "Ctrl+A"),
                |this, window, cx| this.select_all(&SelectAll, window, cx),
            ))
            .when(editable && self.can_format(), |menu| {
                menu.child(command(
                    "format",
                    "Format Document",
                    keys("Cmd+Shift+I", "Ctrl+Shift+I"),
                    |this, window, cx| this.format(window, cx).detach(),
                ))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{Rope, Target, Token, target};

    #[test]
    fn the_menu_fits_what_was_clicked() {
        let text = Rope::from("fn alpha() {}\n\n   \n// note\n");
        let at = |needle: &str| text.to_string().find(needle).unwrap();
        let kind = |byte, token| target(&text, byte, false, token);
        assert_eq!(target(&text, 0, true, None), Target::Selection);
        assert_eq!(kind(at("lpha"), Some(Token::Function)), Target::Symbol);
        assert_eq!(kind(at("alpha") + 5, Some(Token::Function)), Target::Symbol);
        assert_eq!(kind(at("{}"), Some(Token::Plain)), Target::Text);
        assert_eq!(kind(1, Some(Token::Keyword)), Target::Text);
        assert_eq!(kind(at("ote"), Some(Token::Comment)), Target::Text);
        assert_eq!(kind(at("\n\n") + 1, None), Target::Blank);
        assert_eq!(kind(at("   ") + 1, None), Target::Blank);
        assert_eq!(kind(text.len(), None), Target::Blank);
    }
}
