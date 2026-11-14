use super::{
    core::{
        LineType, Rope,
        annotations::Diagnostics,
        buffer::{Buffer, Change, Selection},
        syntax::{Limits, SyntaxService},
    },
    element::{EditorElement, RowLayout},
    language_server::{LspState, ServerConfig, ServerStatus},
    theme::EditorTheme,
};
use gpui::{prelude::*, *};
use lru::LruCache;
use std::{num::NonZeroUsize, ops::Range, rc::Rc, sync::Arc, time::Duration};

pub type LinkFinder = Rc<dyn Fn(&str, usize) -> Option<Range<usize>>>;

/// Half a caret blink.
const BLINK: Duration = Duration::from_millis(530);

#[derive(Clone)]
pub struct EditorOptions {
    pub language: String,
    pub source: String,
    pub theme: EditorTheme,
    pub limits: Limits,
    pub server: Option<ServerConfig>,
    pub font_family: String,
    pub font_size: f32,
    pub line_height: f32,
    pub tab_size: usize,
    /// Indent with a tab rather than `tab_size` spaces.
    pub hard_tabs: bool,
    /// Dots in spaces and arrows across tabs.
    pub show_whitespace: bool,
    pub shaped_line_limit: usize,
    pub shaped_byte_limit: usize,
    pub max_rendered_line_bytes: usize,
    pub read_only: bool,
    /// The caret blinks while focused.
    pub blink: bool,
    /// Show the minimap beside the scrollbar when there is room.
    pub minimap: bool,
    /// Wrap long lines at the editor's width.
    pub word_wrap: bool,
}
impl Default for EditorOptions {
    fn default() -> Self {
        Self {
            language: "rust".into(),
            source: String::new(),
            theme: Default::default(),
            limits: Default::default(),
            server: None,
            font_family: "monospace".into(),
            font_size: 14.,
            line_height: 22.,
            tab_size: 4,
            hard_tabs: false,
            show_whitespace: false,
            shaped_line_limit: 512,
            shaped_byte_limit: 4 * 1024 * 1024,
            max_rendered_line_bytes: 64 * 1024,
            read_only: false,
            blink: false,
            minimap: true,
            word_wrap: false,
        }
    }
}
/// What [`CodeEditor::picture`] returns.
pub struct Picture {
    pub size: Size<Pixels>,
    /// Each line on screen as runs of text and colour.
    pub rows: Vec<Vec<(String, Hsla)>>,
    pub font_size: f32,
    pub line_height: f32,
    pub background: Hsla,
}
#[derive(Clone, Debug)]
pub enum EditorEvent {
    Changed { revision: u64 },
    Definition(Vec<lsp_types::LocationLink>),
    Follow { byte: usize },
    ServerStatus(ServerStatus),
}
#[derive(Clone, Copy, Debug, Default)]
pub struct RenderStats {
    pub shaped_lines: u64,
    pub shape_cache_hits: u64,
    pub visible_rows: usize,
    pub shape_cache_entries: usize,
    pub shape_cache_estimated_bytes: usize,
}

/// Fully owned native editor. All document coordinates are UTF-8 byte offsets;
/// native IME and LSP positions convert explicitly at their boundaries.
pub struct CodeEditor {
    pub(crate) buffer: Buffer,
    pub(crate) focus: FocusHandle,
    pub(crate) options: EditorOptions,
    pub(crate) syntax: SyntaxService,
    pub(crate) cache: LruCache<usize, RowLayout>,
    pub(crate) cache_bytes: usize,
    pub(crate) rows: Vec<RowLayout>,
    pub(crate) bounds: Option<Bounds<Pixels>>,
    pub(crate) scroll_x: f32,
    pub(crate) scroll_y: f32,
    pub(crate) dragging: bool,
    /// The minimap and scrollbar as last painted, and a drag on either.
    pub(crate) overview: Option<super::overview::Layout>,
    pub(crate) scroll_drag: Option<super::overview::Drag>,
    pub(crate) overview_hover: bool,
    pub(crate) minimap_cache: super::overview::MinimapCache,
    /// Screen rows per line while wrapping.
    pub(crate) wrap: Option<super::wrap::WrapMap>,
    /// A wrap map being counted off the UI thread, and for what width.
    wrap_task: Option<(usize, Task<()>)>,
    pub(crate) marked: Option<Range<usize>>,
    pub(crate) diagnostics: Arc<Diagnostics>,
    pub(crate) completions: Vec<lsp_types::CompletionItem>,
    pub(crate) completion_index: usize,
    pub(crate) completion_revision: u64,
    pub(crate) completion_start: usize,
    pub(crate) hover: Option<super::hover::Content>,
    pub(crate) hover_byte: Option<usize>,
    pub(crate) link: Option<Range<usize>>,
    link_finder: Option<LinkFinder>,
    /// Language server tasks; reconnecting drops them all.
    pub(crate) tasks: Vec<Task<()>>,
    /// Repaints as highlighting arrives; kept apart from `tasks`.
    _syntax_task: Option<Task<()>>,
    pub(crate) completion_task: Option<Task<()>>,
    pub(crate) hover_task: Option<Task<()>>,
    pub(crate) lsp: Option<LspState>,
    pub(crate) status: ServerStatus,
    pub(crate) stats: RenderStats,
    pub(crate) preferred_x: Option<Pixels>,
    pub(crate) reveal: bool,
    /// The caret's blink phase; drawn while true.
    pub(crate) caret_on: bool,
    blinker: Option<Task<()>>,
    /// The find query and where it matches, in order.
    pub(crate) search: Option<super::core::search::Matcher>,
    pub(crate) matches: Arc<Vec<Range<usize>>>,
}
impl EventEmitter<EditorEvent> for CodeEditor {}
impl CodeEditor {
    pub fn new(mut options: EditorOptions, _: &mut Window, cx: &mut Context<Self>) -> Self {
        super::input::init(cx);
        options.tab_size = options.tab_size.clamp(1, 16);
        options.font_size = options.font_size.clamp(6., 72.);
        options.line_height = options.line_height.max(options.font_size);
        let source = std::mem::take(&mut options.source);
        let buffer = Buffer::new(&source);
        drop(source);
        let syntax = SyntaxService::new(options.language.clone(), options.limits.clone())
            .expect("create syntax worker");
        syntax.update(buffer.text().clone(), None);
        // Repaint as highlighting arrives. Unit tests skip it: GPUI's test
        // scheduler rejects wakes from the shared syntax threads.
        let mut syntax_task = None;
        if !cfg!(test) {
            let events = syntax.events();
            syntax_task = Some(cx.spawn(async move |this, cx| {
                while events.recv().await.is_ok() {
                    if this
                        .update(cx, |this, cx| {
                            this.clear_cache();
                            cx.notify();
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            }));
        }
        let server = options.server.take();
        let mut this = Self {
            focus: cx.focus_handle(),
            buffer,
            syntax,
            cache: LruCache::new(NonZeroUsize::new(options.shaped_line_limit.max(1)).unwrap()),
            options,
            cache_bytes: 0,
            rows: vec![],
            bounds: None,
            scroll_x: 0.,
            scroll_y: 0.,
            dragging: false,
            overview: None,
            scroll_drag: None,
            overview_hover: false,
            minimap_cache: Default::default(),
            wrap: None,
            wrap_task: None,
            marked: None,
            diagnostics: Arc::default(),
            completions: vec![],
            completion_index: 0,
            completion_revision: 0,
            completion_start: 0,
            hover: None,
            hover_byte: None,
            link: None,
            link_finder: None,
            tasks: Vec::new(),
            _syntax_task: syntax_task,
            completion_task: None,
            hover_task: None,
            lsp: None,
            status: ServerStatus::Disabled,
            stats: Default::default(),
            preferred_x: None,
            reveal: true,
            caret_on: true,
            blinker: None,
            search: None,
            matches: Default::default(),
        };
        if let Some(server) = server {
            this.connect(server, cx);
        }
        this
    }
    pub(crate) fn clear_cache(&mut self) {
        self.cache.clear();
        self.cache_bytes = 0;
    }
    pub fn syntax_stats(&self) -> super::core::syntax::Stats {
        self.syntax.stats()
    }
    pub fn syntax_error(&self) -> Option<String> {
        self.syntax.error()
    }
    pub fn text(&self) -> &Rope {
        self.buffer.text()
    }
    pub fn revision(&self) -> u64 {
        self.buffer.revision()
    }
    pub fn selections(&self) -> &[Selection] {
        self.buffer.selections()
    }
    pub fn set_selections(
        &mut self,
        selections: Vec<Selection>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        self.buffer.set_selections(selections)?;
        self.reveal = true;
        self.notify_selection(window, cx);
        Ok(())
    }
    pub fn insert(
        &mut self,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        if self.options.read_only {
            return Ok(());
        }
        let change = self.buffer.insert(text)?;
        self.changed(change, window, cx);
        Ok(())
    }
    pub fn set_value(
        &mut self,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        let change = self
            .buffer
            .apply(vec![(0..self.text().len(), text.into())])?;
        self.changed(change, window, cx);
        Ok(())
    }
    /// Replace a byte range, carets and selections moving with the text.
    pub fn replace(
        &mut self,
        range: std::ops::Range<usize>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        let change = self.buffer.apply(vec![(range, text.into())])?;
        self.changed(change, window, cx);
        Ok(())
    }
    /// Take in a change another program made to the file, outside undo: see
    /// [`Buffer::apply_outside`].
    pub fn apply_outside(
        &mut self,
        range: std::ops::Range<usize>,
        text: &str,
        rebase: &super::core::buffer::Rebase,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        let change = self.buffer.apply_outside(range, text.into(), rebase)?;
        self.changed(change, window, cx);
        Ok(())
    }
    /// Atomic LSP edits, UTF-16 ranges interpreted against one immutable pre-edit snapshot.
    pub fn apply_lsp_edits(
        &mut self,
        edits: Vec<lsp_types::TextEdit>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        if self.options.read_only {
            return Ok(());
        }
        let edits = edits
            .into_iter()
            .map(|e| {
                (
                    super::core::positions::utf16_range_to_bytes(self.text(), e.range),
                    e.new_text,
                )
            })
            .collect();
        let change = self.buffer.apply(edits)?;
        self.changed(change, window, cx);
        Ok(())
    }
    /// Wrap long lines at the editor's width, or scroll sideways.
    pub fn set_word_wrap(&mut self, wrap: bool, cx: &mut Context<Self>) {
        if self.options.word_wrap != wrap {
            self.options.word_wrap = wrap;
            self.wrap = None;
            self.rows.clear();
            cx.notify();
        }
    }
    /// Keep the wrap map for `columns`, or drop it when not wrapping, and
    /// return the columns to draw at. A large file keeps its old width
    /// while the new one is counted in the background, so a resize never
    /// waits on it.
    pub(crate) fn sync_wrap(
        &mut self,
        columns: Option<usize>,
        cx: &mut Context<Self>,
    ) -> Option<usize> {
        let Some(columns) = columns else {
            self.wrap = None;
            self.wrap_task = None;
            return None;
        };
        let (tab_size, max_line) = (self.options.tab_size, self.options.max_rendered_line_bytes);
        let old = match &self.wrap {
            Some(w) if w.columns == columns && w.tab_size == tab_size => {
                self.wrap_task = None;
                return Some(columns);
            }
            Some(w)
                if w.tab_size == tab_size
                    && self.text().len() > super::wrap::WRAP_IN_BACKGROUND =>
            {
                w.columns
            }
            _ => {
                self.wrap_task = None;
                let map = super::wrap::WrapMap::new(self.text(), columns, tab_size, max_line);
                self.wrap = Some(map);
                return Some(columns);
            }
        };
        if self.wrap_task.as_ref().is_none_or(|(at, _)| *at != columns) {
            let (text, revision) = (self.text().clone(), self.revision());
            let task = cx.spawn(async move |this, cx| {
                let map =
                    cx.background_executor()
                        .spawn(async move {
                            super::wrap::WrapMap::new(&text, columns, tab_size, max_line)
                        })
                        .await;
                let _ = this.update(cx, |this, cx| {
                    this.wrap_task = None;
                    // An edit since, or wrapping turned off, makes it stale;
                    // the next frame asks again.
                    if this.revision() == revision && this.wrap.is_some() {
                        this.wrap = Some(map);
                    }
                    cx.notify();
                });
            });
            self.wrap_task = Some((columns, task));
        }
        Some(old)
    }
    /// Indenting with tabs, and showing spaces and tabs.
    pub fn set_whitespace(&mut self, hard_tabs: bool, show: bool, cx: &mut Context<Self>) {
        if (self.options.hard_tabs, self.options.show_whitespace) != (hard_tabs, show) {
            self.options.hard_tabs = hard_tabs;
            self.options.show_whitespace = show;
            cx.notify();
        }
    }
    /// Columns a tab takes and spaces the Tab key inserts, held to 1-16.
    pub fn set_tab_size(&mut self, tab_size: usize, cx: &mut Context<Self>) {
        let tab_size = tab_size.clamp(1, 16);
        if self.options.tab_size == tab_size {
            return;
        }
        self.options.tab_size = tab_size;
        // Laid-out lines expand tabs to the old width.
        self.clear_cache();
        self.rows.clear();
        cx.notify();
    }
    pub fn set_theme(&mut self, theme: EditorTheme, cx: &mut Context<Self>) {
        self.options.theme = theme;
        self.clear_cache();
        cx.notify();
    }
    /// Change the font; every visible line is shaped again.
    pub fn set_font(&mut self, family: &str, size: f32, line_height: f32, cx: &mut Context<Self>) {
        let size = size.clamp(6., 72.);
        let line_height = line_height.max(size);
        if self.options.font_family == family
            && self.options.font_size == size
            && self.options.line_height == line_height
        {
            return;
        }
        self.options.font_family = family.to_owned();
        self.options.font_size = size;
        self.options.line_height = line_height;
        self.clear_cache();
        self.rows.clear();
        self.reveal = true;
        cx.notify();
    }
    pub fn set_read_only(&mut self, value: bool, cx: &mut Context<Self>) {
        self.options.read_only = value;
        self.marked = None;
        self.buffer.commit_composition();
        cx.notify();
    }
    pub fn server_status(&self) -> &ServerStatus {
        &self.status
    }
    /// The editor's size on screen, once laid out.
    pub fn size(&self) -> Option<Size<Pixels>> {
        self.bounds.map(|bounds| bounds.size)
    }
    /// The lines on screen as coloured runs, line numbers first: a picture
    /// of the editor, as a dragged pane shows it.
    pub fn picture(&self) -> Option<Picture> {
        let bounds = self.bounds?;
        let height = self.options.line_height;
        let first = (self.scroll_y / height).floor().max(0.) as usize;
        let first = self.wrap.as_ref().map_or(first, |w| w.locate(first).0);
        let shown = (f32::from(bounds.size.height) / height).ceil() as usize;
        let lines = self.text().len_lines(LineType::LF);
        let digits = lines.to_string().len();
        let theme = &self.options.theme;
        let rows = (first..(first + shown).min(lines))
            .map(|row| {
                let mut runs = vec![(format!("{:>digits$}  ", row + 1), theme.muted)];
                let line = self.text().line(row, LineType::LF).to_string();
                let line = line.trim_end_matches(['\n', '\r']);
                let syntax = self.syntax.colours(row);
                let mut at = 0;
                for run in syntax.iter().flat_map(|runs| runs.iter()) {
                    let (start, end) = (
                        run.bytes.start.min(line.len()),
                        run.bytes.end.min(line.len()),
                    );
                    if start > at && line.is_char_boundary(at) && line.is_char_boundary(start) {
                        runs.push((line[at..start].to_owned(), theme.foreground));
                    }
                    if end > start && line.is_char_boundary(start) && line.is_char_boundary(end) {
                        runs.push((line[start..end].to_owned(), theme.token(run.token)));
                        at = end;
                    }
                }
                if at < line.len() && line.is_char_boundary(at) {
                    runs.push((line[at..].to_owned(), theme.foreground));
                }
                let tab = " ".repeat(self.options.tab_size);
                for (text, _) in &mut runs {
                    *text = text.replace('\t', &tab);
                }
                runs
            })
            .collect();
        Some(Picture {
            size: bounds.size,
            rows,
            font_size: self.options.font_size,
            line_height: height,
            background: theme.background,
        })
    }
    pub fn render_stats(&self) -> RenderStats {
        RenderStats {
            shape_cache_entries: self.cache.len(),
            shape_cache_estimated_bytes: self.cache_bytes,
            ..self.stats
        }
    }
    pub fn focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        self.restart_blink(window, cx);
    }
    /// Show or hide the minimap.
    pub fn set_minimap(&mut self, minimap: bool, cx: &mut Context<Self>) {
        if self.options.minimap != minimap {
            self.options.minimap = minimap;
            cx.notify();
        }
    }
    /// Turn caret blinking on or off.
    pub fn set_blink(&mut self, blink: bool, window: &Window, cx: &mut Context<Self>) {
        self.options.blink = blink;
        self.restart_blink(window, cx);
    }
    /// Show the caret now, and blink from here while focused. Typing and
    /// moving keep it solid; it stops when focus leaves.
    pub(crate) fn restart_blink(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.caret_on = true;
        if !self.options.blink || !self.focus.is_focused(window) {
            self.blinker = None;
            return;
        }
        self.blinker = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(BLINK).await;
                let going = this.update_in(cx, |this, window, cx| {
                    if !this.focus.is_focused(window) {
                        this.caret_on = true;
                        cx.notify();
                        return false;
                    }
                    this.caret_on = !this.caret_on;
                    cx.notify();
                    true
                });
                if !matches!(going, Ok(true)) {
                    break;
                }
            }
        }));
    }
    pub fn set_diagnostics(
        &mut self,
        diagnostics: Vec<lsp_types::Diagnostic>,
        cx: &mut Context<Self>,
    ) {
        self.diagnostics = Arc::new(Diagnostics::new(self.text(), diagnostics));
        self.clear_cache();
        cx.notify();
    }
    pub fn diagnostics(&self) -> &Diagnostics {
        &self.diagnostics
    }
    pub(crate) fn changed(&mut self, change: Change, window: &Window, cx: &mut Context<Self>) {
        if change.edits.is_empty() {
            return;
        }
        self.restart_blink(window, cx);
        if self.search.is_some() {
            self.refresh_matches();
        }
        self.syntax
            .update(self.text().clone(), Some(change.first_row));
        if let Some(wrap) = &mut self.wrap {
            wrap.edit(&change);
        }
        let invalid = self
            .cache
            .iter()
            .filter_map(|(&row, _)| (row >= change.first_row).then_some(row))
            .collect::<Vec<_>>();
        for row in invalid {
            if let Some(old) = self.cache.pop(&row) {
                self.cache_bytes = self.cache_bytes.saturating_sub(old.weight);
            }
        }
        self.rows.clear();
        if !self.diagnostics.is_empty() {
            self.clear_cache();
        }
        self.diagnostics = Arc::default();
        self.completions.clear();
        self.hover = None;
        self.hover_byte = None;
        self.hover_task = None;
        self.preferred_x = None;
        self.reveal = true;
        if let Some(lsp) = &self.lsp {
            lsp.changed(&change, self.text());
        }
        window.notify_text_input_changed(&self.focus);
        cx.emit(EditorEvent::Changed {
            revision: self.revision(),
        });
        cx.notify();
    }
    pub(crate) fn notify_selection(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.restart_blink(window, cx);
        self.completions.clear();
        self.hover = None;
        window.notify_text_selection_changed(&self.focus);
        cx.notify();
    }
    pub(crate) fn caret_bounds(&self) -> Option<Bounds<Pixels>> {
        self.byte_bounds(self.buffer.primary().head)
    }
    pub(crate) fn byte_bounds(&self, caret: usize) -> Option<Bounds<Pixels>> {
        let row = self
            .rows
            .iter()
            .find(|r| caret >= r.start && caret <= r.start + r.source_len)?;
        let height = self.options.line_height;
        let at = row.position(row.display.to_display(caret - row.start), height);
        Some(Bounds::new(row.origin + at, size(px(1.5), px(height))))
    }
    pub fn set_link_finder(&mut self, finder: LinkFinder) {
        self.link_finder = Some(finder);
    }

    pub(crate) fn point_link(&mut self, at: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        let link = at.zip(self.link_finder.clone()).and_then(|(at, finder)| {
            let text = self.text();
            let byte = self.point_to_byte(at).min(text.len());
            let row = text.byte_to_line_idx(byte, LineType::LF);
            let start = text.line_to_byte_idx(row, LineType::LF);
            let line: String = text.line(row, LineType::LF).chars().collect();
            let first = text.byte_to_char_idx(start);
            let chars = finder(&line, text.byte_to_char_idx(byte) - first)?;
            Some(
                text.char_to_byte_idx(first + chars.start)
                    ..text.char_to_byte_idx(first + chars.end),
            )
        });
        if link != self.link {
            self.link = link;
            cx.notify();
        }
    }

    pub(crate) fn point_to_byte(&self, p: Point<Pixels>) -> usize {
        let Some(bounds) = self.bounds else {
            return 0;
        };
        let height = self.options.line_height;
        let visual = ((f32::from(p.y - bounds.origin.y) + self.scroll_y) / height)
            .floor()
            .max(0.) as usize;
        let row = self.wrap.as_ref().map_or(visual, |w| w.locate(visual).0);
        if let Some(layout) = self.rows.iter().find(|r| r.row == row) {
            let local = p - layout.origin;
            return layout.start + layout.display.to_source(layout.index_at(local, height));
        }
        self.text().line_to_byte_idx(
            row.min(self.text().len_lines(LineType::LF) - 1),
            LineType::LF,
        )
    }
    pub(crate) fn popup(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let anchor = if self.completions.is_empty() {
            self.byte_bounds(self.hover_byte?)?
        } else {
            self.caret_bounds()?
        };
        let theme = &self.options.theme;
        let look = super::hover::Look {
            theme,
            code_font: self.options.font_family.clone().into(),
            font_size: self.options.font_size,
        };
        let unit = self.options.font_size / 17.;
        let gap = px(4. * unit);
        let panel = if self.completions.is_empty() {
            super::hover::panel(self.hover.as_ref()?, &look)
        } else {
            let mut list = div()
                .id("editor-completions")
                .occlude()
                .flex()
                .flex_col()
                .min_w(px(240. * unit))
                .max_w(px(520. * unit))
                .p(px(4. * unit))
                .gap(px(1.))
                .bg(theme.popup)
                .border_1()
                .border_color(theme.popup_border)
                .rounded(px(10. * unit))
                .shadow_lg()
                .font_family(self.options.font_family.clone())
                .text_size(px((self.options.font_size * 0.88).max(11.)));
            let start = self.completion_index.saturating_sub(5);
            for (index, item) in self.completions.iter().enumerate().skip(start).take(12) {
                let selected = index == self.completion_index;
                let detail = item
                    .detail
                    .as_deref()
                    .map(|detail| detail.chars().take(80).collect::<String>());
                list = list.child(
                    div()
                        .id(("item", index))
                        .flex()
                        .items_center()
                        .gap(px(12. * unit))
                        .px(px(8. * unit))
                        .py(px(3. * unit))
                        .rounded(px(6. * unit))
                        .cursor_pointer()
                        .text_color(if selected {
                            theme.foreground
                        } else {
                            theme.popup_text
                        })
                        .when(selected, |row| row.bg(theme.popup_selected))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(item.label.chars().take(256).collect::<String>()),
                        )
                        .children(detail.map(|detail| {
                            div()
                                .flex_none()
                                .max_w(px(220. * unit))
                                .truncate()
                                .text_color(theme.muted)
                                .child(detail)
                        }))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.completion_index = index;
                                this.accept_completion(window, cx);
                            }),
                        ),
                );
            }
            list
        };
        Some(
            deferred(
                anchored()
                    .position(point(anchor.left(), anchor.bottom() + gap))
                    .snap_to_window_with_margin(px(8.))
                    .child(panel),
            )
            .with_priority(10)
            .into_any_element(),
        )
    }
}
impl Focusable for CodeEditor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl Render for CodeEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("fast-code-editor")
            .size_full()
            .relative()
            .overflow_hidden()
            .key_context("FastCodeEditor")
            .track_focus(&self.focus)
            .cursor(if self.link.is_some() {
                CursorStyle::PointingHand
            } else {
                CursorStyle::IBeam
            })
            .bg(self.options.theme.background)
            .font_family(self.options.font_family.clone())
            .text_size(px(self.options.font_size))
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::up))
            .on_action(cx.listener(Self::down))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_up))
            .on_action(cx.listener(Self::select_down))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::enter))
            .on_action(cx.listener(Self::tab))
            .on_action(cx.listener(Self::outdent))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::redo))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::escape))
            .on_action(cx.listener(Self::complete))
            .on_action(cx.listener(Self::definition))
            .on_action(cx.listener(Self::format_action))
            .on_action(cx.listener(Self::word_left))
            .on_action(cx.listener(Self::word_right))
            .on_action(cx.listener(Self::select_word_left))
            .on_action(cx.listener(Self::select_word_right))
            .on_action(cx.listener(Self::delete_word_left))
            .on_action(cx.listener(Self::delete_word_right))
            .on_action(cx.listener(Self::select_home))
            .on_action(cx.listener(Self::select_end))
            .on_action(cx.listener(Self::document_start))
            .on_action(cx.listener(Self::document_end))
            .on_action(cx.listener(Self::select_document_start))
            .on_action(cx.listener(Self::select_document_end))
            .on_action(cx.listener(Self::page_up))
            .on_action(cx.listener(Self::page_down))
            .on_action(cx.listener(Self::select_page_up))
            .on_action(cx.listener(Self::select_page_down))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if !hovered && this.overview_hover {
                    this.overview_hover = false;
                    cx.notify();
                }
            }))
            .on_scroll(cx.listener(Self::scroll))
            .child(EditorElement {
                editor: cx.entity(),
            })
            .children(self.popup(cx))
    }
}
