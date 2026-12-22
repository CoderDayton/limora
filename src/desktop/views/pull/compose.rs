//! A box to write markdown in: the app's editor without its line numbers.
use crate::desktop::{
    editor::{CodeEditor, EditorOptions, EditorTheme},
    settings::Settings,
    ui::{
        components::{outlined, zpx},
        theme::{radius, token},
    },
    views::file::editor_theme,
};
use gpui::{App, AppContext, Div, Entity, ParentElement, Styled, Window};

pub(crate) fn box_theme() -> EditorTheme {
    EditorTheme {
        background: token::raised_soft(),
        gutter: token::raised_soft(),
        active_line: gpui::transparent_black(),
        ..editor_theme()
    }
}

pub(crate) fn text_box(
    text: &str,
    settings: &Settings,
    window: &mut Window,
    cx: &mut App,
) -> Entity<CodeEditor> {
    let font = settings.editor_font();
    let options = EditorOptions {
        language: "md".into(),
        source: text.to_owned(),
        theme: box_theme(),
        font_family: font.family,
        font_size: font.size,
        line_height: font.line_height,
        tab_size: font.tab_size,
        blink: font.blink,
        word_wrap: true,
        minimap: false,
        gutter: false,
        ..Default::default()
    };
    cx.new(|cx| CodeEditor::new(options, window, cx))
}

pub(super) fn restyle(editor: &Entity<CodeEditor>, settings: &Settings, cx: &mut App) {
    let font = settings.editor_font();
    editor.update(cx, |editor, cx| {
        editor.set_font(&font.family, font.size, font.line_height, cx);
        editor.set_theme(box_theme(), cx);
    });
}

/// The box as it stands in a form, `height` design pixels tall.
pub(crate) fn framed(editor: &Entity<CodeEditor>, height: f32) -> Div {
    outlined(radius::MD, token::raised_soft())
        .w_full()
        .h(zpx(height))
        .flex_none()
        .overflow_hidden()
        .child(editor.clone())
}

pub(crate) fn written(editor: &Entity<CodeEditor>, cx: &App) -> String {
    editor.read(cx).text().to_string().trim().to_owned()
}
