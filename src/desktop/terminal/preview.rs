//! A terminal's screen drawn small, without resizing its session.
use super::{TerminalView, paint};
use gpui::{
    Bounds, Context, Entity, IntoElement, Pixels, Render, Styled, Subscription, Window, canvas,
};

pub(crate) struct Preview {
    terminal: Entity<TerminalView>,
    rows: paint::RowCache,
    _changes: Subscription,
}

impl Preview {
    pub(crate) fn new(terminal: Entity<TerminalView>, cx: &mut Context<Self>) -> Self {
        Self {
            _changes: cx.observe(&terminal, |_, _, cx| cx.notify()),
            terminal,
            rows: paint::RowCache::default(),
        }
    }

    pub(crate) fn shows(&self, terminal: &Entity<TerminalView>) -> bool {
        &self.terminal == terminal
    }
}

impl Render for Preview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (preview, terminal) = (cx.entity(), self.terminal.clone());
        canvas(
            move |bounds, window, cx| {
                let mut rows = preview.update(cx, |this, _| std::mem::take(&mut this.rows));
                let prepared =
                    terminal.update(cx, |view, _| view.prepare_small(bounds, &mut rows, window));
                preview.update(cx, |this, _| this.rows = rows);
                prepared
            },
            |bounds, prepared, window, cx| {
                if let Some(prepared) = prepared {
                    paint::draw(bounds, prepared, window, cx);
                }
            },
        )
        .size_full()
    }
}

impl TerminalView {
    /// The whole screen, shrunk to fit `bounds`.
    fn prepare_small(
        &mut self,
        bounds: Bounds<Pixels>,
        rows: &mut paint::RowCache,
        window: &mut Window,
    ) -> Option<paint::Prepared> {
        let cells = &self.frame.as_ref()?.cells;
        let (cols, lines) = (cells.first()?.len() as f32, cells.len() as f32);
        let across = f32::from(bounds.size.width) / (cols * self.cell_width);
        let down = f32::from(bounds.size.height) / (lines * self.line_height);
        let scale = across.min(down).min(1.);
        let full = (
            self.cell_width,
            self.line_height,
            self.font_size,
            self.bounds,
        );
        self.cell_width *= scale;
        self.line_height *= scale;
        self.font_size *= scale;
        self.bounds = bounds;
        let mut prepared = paint::prepare(self, rows, window);
        prepared.scale_images(scale);
        (
            self.cell_width,
            self.line_height,
            self.font_size,
            self.bounds,
        ) = full;
        Some(prepared)
    }
}
