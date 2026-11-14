use super::core::syntax::Token;
use gpui::{Hsla, rgb};
/// All colors are application-owned, including popups and severity decoration.
#[derive(Clone)]
pub struct EditorTheme {
    pub background: Hsla,
    pub foreground: Hsla,
    pub gutter: Hsla,
    pub muted: Hsla,
    pub selection: Hsla,
    /// Find matches other than the selected one.
    pub search: Hsla,
    pub caret: Hsla,
    pub active_line: Hsla,
    pub popup: Hsla,
    pub popup_selected: Hsla,
    pub popup_border: Hsla,
    pub popup_text: Hsla,
    pub popup_font: gpui::SharedString,
    pub code_background: Hsla,
    pub link: Hsla,
    pub error: Hsla,
    pub warning: Hsla,
    pub info: Hsla,
    pub hint: Hsla,
    pub comment: Hsla,
    pub string: Hsla,
    pub number: Hsla,
    pub keyword: Hsla,
    pub function: Hsla,
    pub type_name: Hsla,
    pub constant: Hsla,
}
impl Default for EditorTheme {
    fn default() -> Self {
        Self {
            background: rgb(0x181818).into(),
            foreground: rgb(0xd4d4d4).into(),
            gutter: rgb(0x202020).into(),
            muted: rgb(0x858585).into(),
            selection: gpui::hsla(0.59, 0.55, 0.4, 0.45),
            search: gpui::hsla(0.12, 0.8, 0.5, 0.3),
            caret: rgb(0xffffff).into(),
            active_line: rgb(0x212121).into(),
            popup: rgb(0x252526).into(),
            popup_selected: rgb(0x094771).into(),
            popup_border: rgb(0x3c3c3c).into(),
            popup_text: rgb(0xcccccc).into(),
            popup_font: gpui::SharedString::new_static("Geist"),
            code_background: rgb(0x1e1e1e).into(),
            link: rgb(0x4fc1ff).into(),
            error: rgb(0xf44747).into(),
            warning: rgb(0xe5c07b).into(),
            info: rgb(0x61afef).into(),
            hint: rgb(0x858585).into(),
            comment: rgb(0x6a9955).into(),
            string: rgb(0xce9178).into(),
            number: rgb(0xb5cea8).into(),
            keyword: rgb(0xc586c0).into(),
            function: rgb(0xdcdcaa).into(),
            type_name: rgb(0x4ec9b0).into(),
            constant: rgb(0x4fc1ff).into(),
        }
    }
}
/// `base` made bold or italic as `token` asks.
pub fn token_font(base: &gpui::Font, token: Option<Token>) -> gpui::Font {
    let mut font = base.clone();
    if let Some(token) = token {
        if token.bold() {
            font.weight = gpui::FontWeight::BOLD;
        }
        if token.italic() {
            font.style = gpui::FontStyle::Italic;
        }
    }
    font
}

impl EditorTheme {
    pub fn token(&self, token: Token) -> Hsla {
        match token {
            Token::Plain | Token::Operator | Token::Strong | Token::Emphasis => self.foreground,
            Token::Comment | Token::Punctuation => self.comment,
            Token::String | Token::Code | Token::Inserted => self.string,
            Token::Heading => self.keyword,
            Token::Link => self.function,
            Token::Tag => self.constant,
            Token::Attribute => self.number,
            Token::Deleted => self.error,
            Token::Number => self.number,
            Token::Keyword => self.keyword,
            Token::Function => self.function,
            Token::Type => self.type_name,
            Token::Constant => self.constant,
        }
    }
    pub fn severity(&self, s: lsp_types::DiagnosticSeverity) -> Hsla {
        match s {
            lsp_types::DiagnosticSeverity::ERROR => self.error,
            lsp_types::DiagnosticSeverity::WARNING => self.warning,
            lsp_types::DiagnosticSeverity::HINT => self.hint,
            _ => self.info,
        }
    }
}
