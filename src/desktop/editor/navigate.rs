use super::{
    CodeEditor, EditorEvent,
    core::{LineType, Rope, positions::byte_to_utf16},
    hover::Look,
    language_server::Session,
};
use crate::desktop::terminal::links::file_of_uri;
use gpui::{
    BackgroundExecutor, Context, Div, InteractiveElement, MouseButton, ParentElement, ScrollHandle,
    Stateful, StatefulInteractiveElement, Styled, div, prelude::FluentBuilder as _, px,
};
use lsp_types::{Location, LocationLink, Position};
use serde_json::json;
use std::{collections::HashMap, path::PathBuf};

const MAX_PLACES: usize = 500;
const PREVIEW_CHARS: usize = 160;
const MAX_PREVIEW_FILE: u64 = 4 * 1024 * 1024;

pub(crate) struct Locations {
    pub anchor: usize,
    title: String,
    places: Vec<Place>,
    index: usize,
    scroll: ScrollHandle,
}

struct Place {
    link: LocationLink,
    label: String,
    preview: String,
}

enum Found {
    Definitions(Vec<LocationLink>),
    Uses(Vec<LocationLink>),
}

impl CodeEditor {
    pub fn request_definition(&mut self, cx: &mut Context<Self>) {
        self.navigate(false, cx);
    }

    pub fn request_references(&mut self, cx: &mut Context<Self>) {
        self.navigate(true, cx);
    }

    fn navigate(&mut self, references: bool, cx: &mut Context<Self>) {
        let Some(session) = self.session() else {
            return;
        };
        let revision = self.revision();
        let byte = self.buffer.primary().head;
        let position = byte_to_utf16(self.text(), byte);
        self.hover.hide();
        self.tasks.retain(|task| !task.is_ready());
        self.tasks.push(cx.spawn(async move |this, cx| {
            let executor = cx.background_executor().clone();
            let ask = |references| ask(&session, references, position, revision, executor.clone());
            let found = if references {
                Found::Uses(uses(ask(true).await))
            } else {
                let links = definitions(ask(false).await);
                match links.as_slice() {
                    [only] if points_at(only, session.document_uri(), position) => {
                        Found::Uses(uses(ask(true).await))
                    }
                    _ => Found::Definitions(links),
                }
            };
            let _ = this.update(cx, |this, cx| {
                if this.revision() == revision {
                    this.present(found, byte, cx);
                }
            });
        }));
    }

    fn present(&mut self, found: Found, anchor: usize, cx: &mut Context<Self>) {
        match found {
            Found::Definitions(links) if links.len() <= 1 => {
                if !links.is_empty() {
                    cx.emit(EditorEvent::Definition(links));
                }
            }
            Found::Definitions(links) => {
                let title = format!("{} definitions", links.len());
                self.show_locations(title, links, anchor, cx);
            }
            Found::Uses(links) => {
                let title = match links.len() {
                    0 => "No references found".to_owned(),
                    1 => "1 reference".to_owned(),
                    n => format!("{n} references"),
                };
                self.show_locations(title, links, anchor, cx);
            }
        }
    }

    fn show_locations(
        &mut self,
        title: String,
        links: Vec<LocationLink>,
        anchor: usize,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.session() else {
            return;
        };
        let document = session.document_uri().to_owned();
        let root = self.project_uri().and_then(file_of_uri);
        let (text, revision) = (self.text().clone(), self.revision());
        self.tasks.push(cx.spawn(async move |this, cx| {
            let places = cx
                .background_executor()
                .spawn(async move { places(links, &document, root, &text) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.revision() == revision {
                    this.locations = Some(Locations {
                        anchor,
                        title,
                        places,
                        index: 0,
                        scroll: ScrollHandle::new(),
                    });
                    cx.notify();
                }
            });
        }));
    }

    pub(crate) fn step_location(&mut self, down: bool, cx: &mut Context<Self>) -> bool {
        let Some(locations) = &mut self.locations else {
            return false;
        };
        let last = locations.places.len().saturating_sub(1);
        locations.index = if down {
            (locations.index + 1).min(last)
        } else {
            locations.index.saturating_sub(1)
        };
        locations.scroll.scroll_to_item(locations.index + 1);
        cx.notify();
        true
    }

    pub(crate) fn open_location(&mut self, index: Option<usize>, cx: &mut Context<Self>) -> bool {
        let Some(locations) = self.locations.take() else {
            return false;
        };
        let index = index.unwrap_or(locations.index);
        if let Some(place) = locations.places.into_iter().nth(index) {
            cx.emit(EditorEvent::Definition(vec![place.link]));
        }
        cx.notify();
        true
    }

    pub(crate) fn locations_panel(
        &self,
        locations: &Locations,
        look: &Look,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let theme = &self.options.theme;
        let header = div()
            .px(look.space(8.))
            .py(look.space(4.))
            .text_color(theme.muted)
            .child(locations.title.clone());
        let rows = locations.places.iter().enumerate().map(|(index, place)| {
            let selected = index == locations.index;
            let hover = theme.popup_selected;
            div()
                .id(("location", index))
                .flex()
                .items_center()
                .gap(look.space(12.))
                .px(look.space(8.))
                .py(look.space(3.))
                .rounded(look.space(6. * crate::desktop::ui::theme::look::corners()))
                .cursor_pointer()
                .when(selected, |row| row.bg(theme.popup_selected))
                .hover(move |row| row.bg(hover))
                .child(
                    div()
                        .flex_none()
                        .text_color(theme.muted)
                        .child(place.label.clone()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_family(look.code_font())
                        .text_color(theme.foreground)
                        .child(place.preview.clone()),
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.open_location(Some(index), cx);
                    }),
                )
        });
        look.frame("editor-locations")
            .min_w(look.space(320.))
            .max_w(look.space(680.))
            .max_h(look.space(360.))
            .overflow_y_scroll()
            .track_scroll(&locations.scroll)
            .p(look.space(4.))
            .gap(px(1.))
            .child(header)
            .children(rows)
    }
}

async fn ask(
    session: &Session,
    references: bool,
    position: Position,
    revision: u64,
    executor: BackgroundExecutor,
) -> Option<serde_json::Value> {
    let mut params = json!({
        "textDocument": {"uri": session.document_uri()},
        "position": position,
    });
    let method = if references {
        params["context"] = json!({"includeDeclaration": false});
        "textDocument/references"
    } else {
        "textDocument/definition"
    };
    session
        .request(method, params, revision, executor)
        .await
        .ok()
}

fn definitions(value: Option<serde_json::Value>) -> Vec<LocationLink> {
    use lsp_types::GotoDefinitionResponse as Response;
    match value.and_then(|v| serde_json::from_value::<Option<Response>>(v).ok().flatten()) {
        Some(Response::Link(links)) => links,
        Some(Response::Scalar(found)) => vec![link(found)],
        Some(Response::Array(found)) => found.into_iter().map(link).collect(),
        None => vec![],
    }
}

fn uses(value: Option<serde_json::Value>) -> Vec<LocationLink> {
    value
        .and_then(|v| {
            serde_json::from_value::<Option<Vec<Location>>>(v)
                .ok()
                .flatten()
        })
        .unwrap_or_default()
        .into_iter()
        .map(link)
        .collect()
}

fn link(found: Location) -> LocationLink {
    LocationLink {
        origin_selection_range: None,
        target_uri: found.uri,
        target_range: found.range,
        target_selection_range: found.range,
    }
}

fn points_at(link: &LocationLink, uri: &str, at: Position) -> bool {
    let range = link.target_selection_range;
    link.target_uri.as_str() == uri && range.start <= at && at <= range.end
}

fn places(
    mut links: Vec<LocationLink>,
    document: &str,
    root: Option<PathBuf>,
    text: &Rope,
) -> Vec<Place> {
    links.sort_by(|a, b| {
        let key = |l: &LocationLink| {
            let range = l.target_selection_range;
            (
                l.target_uri.as_str() != document,
                l.target_uri.to_string(),
                range.start,
            )
        };
        key(a).cmp(&key(b))
    });
    let mut files: HashMap<String, Option<String>> = HashMap::new();
    links
        .into_iter()
        .take(MAX_PLACES)
        .map(|link| {
            let uri = link.target_uri.as_str().to_owned();
            let line = link.target_selection_range.start.line as usize;
            let preview = if uri == document {
                rope_line(text, line)
            } else {
                files
                    .entry(uri.clone())
                    .or_insert_with(|| read_preview_file(&uri))
                    .as_deref()
                    .and_then(|source| source.lines().nth(line))
                    .unwrap_or_default()
                    .to_owned()
            };
            Place {
                label: format!("{}:{}", shown_path(&uri, root.as_ref()), line + 1),
                preview: preview.trim().chars().take(PREVIEW_CHARS).collect(),
                link,
            }
        })
        .collect()
}

fn rope_line(text: &Rope, line: usize) -> String {
    if line >= text.len_lines(LineType::LF) {
        return String::new();
    }
    text.line(line, LineType::LF).to_string()
}

fn read_preview_file(uri: &str) -> Option<String> {
    let path = file_of_uri(uri)?;
    let size = std::fs::metadata(&path).ok()?.len();
    (size <= MAX_PREVIEW_FILE)
        .then(|| std::fs::read_to_string(&path).ok())
        .flatten()
}

fn shown_path(uri: &str, root: Option<&PathBuf>) -> String {
    let Some(path) = file_of_uri(uri) else {
        return uri.to_owned();
    };
    root.and_then(|root| path.strip_prefix(root).ok())
        .unwrap_or(&path)
        .display()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(uri: &str, line: u32, character: u32) -> LocationLink {
        let start = Position::new(line, character);
        let range = lsp_types::Range::new(start, Position::new(line, character + 3));
        link(Location::new(uri.parse().unwrap(), range))
    }

    #[test]
    fn a_definition_points_at_the_caret_only_inside_its_name() {
        let found = at("file:///p/a.rs", 4, 3);
        assert!(points_at(&found, "file:///p/a.rs", Position::new(4, 4)));
        assert!(!points_at(&found, "file:///p/a.rs", Position::new(5, 4)));
        assert!(!points_at(&found, "file:///p/b.rs", Position::new(4, 4)));
    }

    #[test]
    fn places_list_this_file_first_with_paths_from_the_project() {
        let text = Rope::from("fn main() {}\n    helper();\n");
        let links = vec![
            at("file:///p/src/z.rs", 0, 0),
            at("file:///p/src/a.rs", 1, 4),
        ];
        let places = places(
            links,
            "file:///p/src/a.rs",
            Some(PathBuf::from("/p")),
            &text,
        );
        assert_eq!(places[0].label, "src/a.rs:2");
        assert_eq!(places[0].preview, "helper();");
        assert_eq!(places[1].label, "src/z.rs:1");
        assert_eq!(places[1].preview, "");
    }
}
