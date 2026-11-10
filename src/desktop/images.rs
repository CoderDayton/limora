//! Kitty graphics images drawn over a pane, cached per image so a still
//! picture is converted once.
use crate::terminal::{Engine, surface::Placement};
use gpui::{Bounds, Pixels, RenderImage, Window, point, px, size};
use std::{collections::HashMap, sync::Arc};

/// One image to draw: the whole image's bounds, and the part shown.
#[derive(Clone)]
pub(super) struct Shown {
    pub image: Arc<RenderImage>,
    pub bounds: Bounds<Pixels>,
    pub clip: Bounds<Pixels>,
    /// Drawn over the text rather than under it.
    pub above: bool,
}

#[derive(Default)]
pub(super) struct Images {
    /// By image id: its generation and its pixels, ready for the GPU.
    cache: HashMap<u32, (u64, Arc<RenderImage>)>,
    /// Images no longer on screen, to free from the GPU atlas.
    retired: Vec<Arc<RenderImage>>,
    pub shown: Vec<Shown>,
}

impl Images {
    /// Read the placements on screen. `cell` is a cell's drawn size, and
    /// `cell_pixels` the size the session was told, which placements use.
    pub fn update(&mut self, engine: &Engine, cell: (f32, f32), cell_pixels: (u16, u16)) {
        let cache = &self.cache;
        let known = |id, generation| cache.get(&id).is_some_and(|(have, _)| *have == generation);
        let placements = engine.kitty_placements(&known).unwrap_or_default();
        let scale = (
            cell.0 / f32::from(cell_pixels.0.max(1)),
            cell.1 / f32::from(cell_pixels.1.max(1)),
        );
        self.shown.clear();
        let mut seen = Vec::new();
        for placement in placements {
            let Some(image) = self.image(&placement) else {
                continue;
            };
            seen.push(placement.id);
            let (clip, bounds) = layout(&placement, cell, scale);
            self.shown.push(Shown {
                image,
                bounds,
                clip,
                above: placement.z >= 0,
            });
        }
        let gone: Vec<u32> = self
            .cache
            .keys()
            .filter(|id| !seen.contains(id))
            .copied()
            .collect();
        for id in gone {
            if let Some((_, image)) = self.cache.remove(&id) {
                self.retired.push(image);
            }
        }
    }

    /// Nothing drawn, and every cached image let go.
    pub fn clear(&mut self) {
        self.shown.clear();
        self.retired
            .extend(self.cache.drain().map(|(_, (_, image))| image));
    }

    /// Free retired images from the GPU atlas.
    pub fn release(&mut self, window: &mut Window) {
        for image in self.retired.drain(..) {
            let _ = window.drop_image(image);
        }
    }

    /// The cached image for a placement, converted when new or changed.
    fn image(&mut self, placement: &Placement) -> Option<Arc<RenderImage>> {
        if let Some(pixels) = &placement.pixels {
            let (width, height) = placement.image_size;
            let image = Arc::new(render_image(width, height, pixels)?);
            if let Some((_, old)) = self
                .cache
                .insert(placement.id, (placement.generation, image))
            {
                self.retired.push(old);
            }
        }
        self.cache
            .get(&placement.id)
            .map(|(_, image)| image.clone())
    }
}

/// Where a placement draws: the cells it covers, and the whole image's
/// bounds stretched so its source rectangle fills them.
fn layout(
    placement: &Placement,
    cell: (f32, f32),
    scale: (f32, f32),
) -> (Bounds<Pixels>, Bounds<Pixels>) {
    let origin = point(
        px(placement.col as f32 * cell.0),
        px(placement.row as f32 * cell.1),
    );
    let (width, height) = (
        placement.width as f32 * scale.0,
        placement.height as f32 * scale.1,
    );
    let clip = Bounds::new(origin, size(px(width), px(height)));
    let (source_x, source_y, source_width, source_height) = placement.source;
    let stretch = (
        width / source_width.max(1) as f32,
        height / source_height.max(1) as f32,
    );
    let (image_width, image_height) = placement.image_size;
    let bounds = Bounds::new(
        origin
            - point(
                px(source_x as f32 * stretch.0),
                px(source_y as f32 * stretch.1),
            ),
        size(
            px(image_width as f32 * stretch.0),
            px(image_height as f32 * stretch.1),
        ),
    );
    (clip, bounds)
}

/// RGBA pixels as GPUI's image, which holds BGRA.
pub(super) fn render_image(width: u32, height: u32, rgba: &[u8]) -> Option<RenderImage> {
    let mut bgra = rgba.to_vec();
    for pixel in bgra.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    let buffer = image::ImageBuffer::<image::Rgba<u8>, Vec<u8>>::from_raw(width, height, bgra)?;
    Some(RenderImage::new([image::Frame::new(buffer)]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cropped_placement_stretches_its_source_over_its_cells() {
        let placement = Placement {
            id: 1,
            generation: 1,
            z: 0,
            col: 2,
            row: 1,
            width: 40,
            height: 20,
            source: (10, 0, 20, 10),
            image_size: (40, 10),
            pixels: None,
        };
        // Cells drawn at 10x20 for a session told 10x20: no scaling.
        let (clip, bounds) = layout(&placement, (10., 20.), (1., 1.));
        assert_eq!(
            clip,
            Bounds::new(point(px(20.), px(20.)), size(px(40.), px(20.)))
        );
        // The 20-pixel-wide source fills 40 pixels: the image doubles, and
        // its left 10 pixels fall left of the cells.
        assert_eq!(
            bounds,
            Bounds::new(point(px(0.), px(20.)), size(px(80.), px(20.)))
        );
    }
}
