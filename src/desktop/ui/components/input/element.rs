//! Draws an input's text, selection and caret, scrolled to keep the caret
//! in view, and routes the pointer and the platform's text input to it.
use super::state::InputState;
use crate::desktop::ui::theme;
use gpui::*;

pub(super) struct TextElement(pub(super) Entity<InputState>);

pub(super) struct Layout {
    line: ShapedLine,
    /// Where the line is painted from, so its capitals sit in the middle.
    top: Pixels,
    selection: Option<PaintQuad>,
    caret: Option<PaintQuad>,
}

/// One run for the text, or three when IME text being composed is
/// underlined in the middle.
fn runs(
    style: &TextStyle,
    tint: Hsla,
    len: usize,
    marked: Option<std::ops::Range<usize>>,
) -> Vec<TextRun> {
    let run = |len, underline| TextRun {
        len,
        font: style.font(),
        color: tint,
        background_color: None,
        underline,
        strikethrough: None,
    };
    let Some(marked) = marked else {
        return vec![run(len, None)];
    };
    let underline = UnderlineStyle {
        color: Some(tint),
        thickness: px(1.),
        wavy: false,
    };
    [
        run(marked.start, None),
        run(marked.len(), Some(underline)),
        run(len - marked.end, None),
    ]
    .into_iter()
    .filter(|run| run.len > 0)
    .collect()
}

impl Element for TextElement {
    type RequestLayoutState = ();
    type PrepaintState = Layout;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = window.line_height().into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Layout {
        let state = self.0.read(cx);
        let style = window.text_style();
        let empty = state.is_empty();
        let (text, tint): (SharedString, Hsla) = if empty {
            (state.placeholder.clone(), theme::token::text_faint())
        } else {
            (state.text().into(), style.color)
        };
        let runs = runs(
            &style,
            tint,
            text.len(),
            state.marked.clone().filter(|_| !empty),
        );
        let font_size = style.font_size.to_pixels(window.rem_size());
        let line = window
            .text_system()
            .shape_line(text, font_size, &runs, None);
        let selection = state.selection();
        let x = |at: usize| if empty { px(0.) } else { line.x_for_index(at) };
        let caret_x = x(selection.head);
        // Scroll just enough to keep the caret inside, and no further than
        // the text's end.
        let width = bounds.size.width - px(2.);
        let focused = state.focused(window);
        // A blurred input shows its text from the start and no selection.
        let mut scroll = if focused { state.scroll } else { px(0.) };
        if focused && caret_x - scroll > width {
            scroll = caret_x - width;
        }
        if focused && caret_x < scroll {
            scroll = caret_x;
        }
        let scroll = scroll.min((line.width - width).max(px(0.))).max(px(0.));
        let range = selection.range();
        let left = bounds.left() - scroll;
        let selection = (focused && !range.is_empty()).then(|| {
            fill(
                Bounds::from_corners(
                    point(left + x(range.start), bounds.top()),
                    point(left + x(range.end), bounds.bottom()),
                ),
                theme::token::Tone::Accent.edge(),
            )
        });
        let caret = (state.caret_on && focused && window.is_window_active()).then(|| {
            fill(
                Bounds::new(
                    point(left + caret_x, bounds.top()),
                    size(px(1.5), bounds.size.height),
                ),
                theme::token::focus(),
            )
        });
        self.0.update(cx, |state, _| state.scroll = scroll);
        let text = window.text_system();
        let capital = text.cap_height(text.resolve_font(&style.font()), font_size);
        let baseline = window.pixel_snap(bounds.center().y + capital / 2.);
        // `paint` puts the baseline this far below the top it is given.
        let drop = (window.line_height() - line.ascent - line.descent) / 2. + line.ascent;
        Layout {
            line,
            top: baseline - drop,
            selection,
            caret,
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        layout: &mut Layout,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus = self.0.read(cx).focus.clone();
        window.handle_input(&focus, ElementInputHandler::new(bounds, self.0.clone()), cx);
        let scroll = self.0.read(cx).scroll;
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            if let Some(selection) = layout.selection.take() {
                window.paint_quad(selection);
            }
            let origin = point(bounds.left() - scroll, layout.top);
            let _ = layout.line.paint(
                origin,
                window.line_height(),
                TextAlign::Left,
                None,
                window,
                cx,
            );
            if let Some(caret) = layout.caret.take() {
                window.paint_quad(caret);
            }
        });
        let line = layout.line.clone();
        self.0.update(cx, |state, _| {
            state.line = Some(line);
            state.bounds = Some(bounds);
        });
        let state = self.0.clone();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble {
                state.update(cx, |state, cx| state.drag(event, window, cx));
            }
        });
        let state = self.0.clone();
        window.on_mouse_event(move |_: &MouseUpEvent, _, _, cx| {
            state.update(cx, |state, cx| state.release(cx));
        });
    }
}
