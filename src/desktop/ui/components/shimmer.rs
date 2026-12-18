use super::motion::{EPOCH, Leaf, Leaves, animate, painted, stop_animating};
use super::zpx;
use crate::desktop::ui::theme::{look, size};
use gpui::{
    App, Bounds, ContentMask, Context, Element, ElementId, EntityId, FontWeight, GlobalElementId,
    Hsla, InspectorElementId, IntoElement, LayoutId, ParentElement, Pixels, Render, SharedString,
    Styled, StyledText, Window, div, point, px,
};

const SWEEP_MS: u128 = 1600;
const CYCLE_MS: u128 = 2300;
const LAYERS: usize = 10;
const SPREAD: f32 = 0.3;
const MIN_HALF: f32 = 24.;
const PEAK: f32 = 0.95;

fn sweep(elapsed_ms: u128) -> Option<f32> {
    let at = elapsed_ms % CYCLE_MS;
    (at < SWEEP_MS).then(|| at as f32 / SWEEP_MS as f32)
}

fn band(width: f32, phase: f32, layer: usize) -> Option<(f32, f32)> {
    let half = (width * SPREAD).max(MIN_HALF);
    let center = -half + phase * (width + 2. * half);
    let radius = half * (1. - layer as f32 / LAYERS as f32);
    let (left, right) = ((center - radius).max(0.), (center + radius).min(width));
    (right > left).then_some((left, right))
}

pub(crate) struct Shimmer {
    id: EntityId,
    text: SharedString,
    base: Hsla,
    light: Hsla,
}

impl Leaf for Shimmer {
    type Props = (SharedString, Hsla, Hsla);

    fn new((text, base, light): Self::Props, cx: &mut Context<Self>) -> Self {
        let id = cx.entity_id();
        animate(id, cx);
        Self {
            id,
            text,
            base,
            light,
        }
    }

    fn set(&mut self, (text, base, light): Self::Props) {
        self.text = text;
        self.base = base;
        self.light = light;
    }
}

impl Drop for Shimmer {
    fn drop(&mut self) {
        stop_animating(self.id);
    }
}

impl Render for Shimmer {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        painted();
        div()
            .min_w_0()
            .truncate()
            .text_size(zpx(size::LABEL))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(self.base)
            .child(Sheen {
                text: StyledText::new(self.text.clone()),
                light: self.light,
                phase: sweep(EPOCH.elapsed().as_millis()).filter(|_| look::motion()),
            })
    }
}

pub(crate) type Shimmers = Leaves<Shimmer>;

struct Sheen {
    text: StyledText,
    light: Hsla,
    phase: Option<f32>,
}

impl Sheen {
    fn highlight(&self, bounds: Bounds<Pixels>, phase: f32, window: &mut Window) {
        let width = f32::from(bounds.size.width);
        let light = self
            .light
            .opacity(1. - (1. - PEAK).powf(1. / LAYERS as f32));
        window.paint_layer(bounds, |window| {
            for (left, right) in (0..LAYERS).filter_map(|layer| band(width, phase, layer)) {
                let mask = ContentMask {
                    bounds: Bounds::from_corners(
                        point(bounds.left() + px(left), bounds.top()),
                        point(bounds.left() + px(right), bounds.bottom()),
                    ),
                };
                window.with_content_mask(Some(mask), |window| self.glyphs(bounds, light, window));
            }
        });
    }

    fn glyphs(&self, bounds: Bounds<Pixels>, tint: Hsla, window: &mut Window) {
        let layout = self.text.layout();
        let line_height = layout.line_height();
        for wrapped in layout.line_layouts() {
            let line = &wrapped.unwrapped_layout;
            let baseline = (line_height - line.ascent - line.descent) / 2. + line.ascent;
            for run in &line.runs {
                for glyph in run.glyphs.iter().filter(|glyph| !glyph.is_emoji) {
                    let origin = bounds.origin + point(glyph.position.x, baseline);
                    let origin = origin + point(px(0.), glyph.position.y);
                    let _ = window.paint_glyph(origin, run.font_id, glyph.id, line.font_size, tint);
                }
            }
        }
    }
}

impl IntoElement for Sheen {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Sheen {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        self.text.request_layout(id, inspector, window, cx)
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        state: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.text.prepaint(id, inspector, bounds, state, window, cx);
    }

    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        state: &mut (),
        prepaint: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.text
            .paint(id, inspector, bounds, state, prepaint, window, cx);
        if let Some(phase) = self.phase {
            self.highlight(bounds, phase, window);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{CYCLE_MS, LAYERS, SWEEP_MS, band, sweep};

    #[test]
    fn the_band_crosses_the_text_then_rests() {
        assert_eq!(sweep(0), Some(0.));
        assert_eq!(sweep(SWEEP_MS), None);
        assert_eq!(sweep(CYCLE_MS), Some(0.));
        assert_eq!(band(100., 0., 0), None);
        assert_eq!(band(100., 1., 0), None);
        let (early, late) = (band(100., 0.35, 0), band(100., 0.65, 0));
        assert!(early.is_some() && late.is_some() && early < late);
        let outer = band(100., 0.5, 0).map(|(left, right)| right - left);
        let inner = band(100., 0.5, LAYERS - 1).map(|(left, right)| right - left);
        assert!(inner < outer);
    }
}
