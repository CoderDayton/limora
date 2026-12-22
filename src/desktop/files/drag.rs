//! Dragging files onto a terminal: the chip that follows the pointer, and
//! the text a drop types, each path quoted for the shell.
use crate::desktop::ui::{
    components::{glyph, zpx},
    theme::{
        self, icon, size, space,
        token::{self, Tone},
    },
};
use gpui::{Context, IntoElement, ParentElement, Render, Styled, Window, div};
use std::path::{Path, PathBuf};

/// A file or folder picked up from the Files panel. A changed file in the
/// Changes list carries the pane key of its diff, which a drop beside a
/// pane opens instead of the file. A commit or pull request also carries the
/// text it types, its id or address, and its title.
#[derive(Clone)]
pub(crate) struct DraggedFile {
    pub(crate) path: PathBuf,
    pub(crate) directory: bool,
    pub(crate) diff: Option<String>,
    pub(crate) commit: Option<(String, String)>,
}

impl DraggedFile {
    pub(crate) fn typed(&self) -> String {
        match &self.commit {
            Some((id, _)) => format!("{id} "),
            None => typed([self.path.as_path()]),
        }
    }
}

impl Render for DraggedFile {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let name = match &self.commit {
            Some((_, summary)) => summary.clone(),
            None => self
                .path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default(),
        };
        div()
            .h(zpx(size::ROW + 8.))
            .min_w(zpx(220.))
            .max_w(zpx(420.))
            .px(zpx(theme::space::S16))
            .flex()
            .items_center()
            .justify_center()
            .gap(zpx(space::S8))
            .rounded(zpx(size::CONTROL_RADIUS))
            .bg(token::raised())
            .shadow_lg()
            .opacity(0.95)
            .font_family(theme::look::font())
            .text_size(zpx(size::BODY))
            .text_color(token::text())
            .child(
                if self
                    .diff
                    .as_deref()
                    .is_some_and(|key| crate::desktop::views::pull::parse_key(key).is_some())
                {
                    glyph(icon::PULL, size::ICON, Tone::Accent.solid())
                } else if self.commit.is_some() {
                    glyph(icon::HISTORY, size::ICON, Tone::Accent.solid())
                } else if self.directory {
                    glyph(icon::FOLDER, size::ICON, token::text_muted())
                } else {
                    crate::desktop::ui::components::file_glyph(&self.path, size::ICON, false)
                },
            )
            .child(div().min_w_0().truncate().child(name))
    }
}

/// What dropping `paths` types: each path, quoted where the shell needs it,
/// then a space so the next word can follow.
pub(crate) fn typed<'a>(paths: impl IntoIterator<Item = &'a Path>) -> String {
    let mut text = String::new();
    for path in paths {
        text.push_str(&quote(&path.to_string_lossy()));
        text.push(' ');
    }
    text
}

/// `text` as one shell word: bare when it only has safe characters,
/// otherwise in single quotes.
fn quote(text: &str) -> String {
    let safe = |ch: char| ch.is_alphanumeric() || "/._-+@%:,=~".contains(ch);
    if !text.is_empty() && text.chars().all(safe) {
        return text.to_owned();
    }
    format!("'{}'", text.replace('\'', r"'\''"))
}

#[cfg(test)]
mod tests {
    use super::typed;
    use std::path::Path;

    #[test]
    fn drops_type_quoted_paths_and_a_space() {
        let plain = Path::new("/home/vii/carryover/cmake/MocktailInput.cmake");
        assert_eq!(
            typed([plain]),
            "/home/vii/carryover/cmake/MocktailInput.cmake "
        );
        let odd = Path::new("/tmp/my file's (1).txt");
        assert_eq!(typed([odd]), r"'/tmp/my file'\''s (1).txt' ");
        assert_eq!(typed([Path::new("/a"), Path::new("/b c")]), "/a '/b c' ");
    }
}
