//! Zoom and pan of an image in a viewport. `zoom` is device pixels per image
//! pixel, so 1.0 shows the image at its real size on any display; sizes and
//! offsets are in logical pixels, `scale` converts.

pub(super) const MIN_ZOOM: f32 = 0.02;
pub(super) const MAX_ZOOM: f32 = 32.;
/// How much of the image stays in view at the furthest pan, in logical pixels.
const KEEP: f32 = 96.;
/// One zoom step, as a factor.
const STEP: f32 = 1.25;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Mode {
    Fit,
    Manual,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Viewport {
    pub mode: Mode,
    pub zoom: f32,
    pub grow: f32,
    /// Where the image's centre is from the viewport's, in logical pixels.
    pub offset: (f32, f32),
}

impl Default for Viewport {
    fn default() -> Self {
        Self {
            mode: Mode::Fit,
            zoom: 1.,
            grow: 1.,
            offset: (0., 0.),
        }
    }
}

pub(super) fn fit_zoom(image: (f32, f32), view: (f32, f32), scale: f32, grow: f32) -> f32 {
    let wide = view.0 * scale / image.0.max(1.);
    let tall = view.1 * scale / image.1.max(1.);
    wide.min(tall).clamp(MIN_ZOOM, grow.clamp(1., MAX_ZOOM))
}

impl Viewport {
    /// Bring the zoom and offset in line with the viewport's size: re-fit,
    /// or keep the image from being panned entirely out of view.
    pub fn apply(&mut self, image: (f32, f32), view: (f32, f32), scale: f32) {
        if self.mode == Mode::Fit {
            self.zoom = fit_zoom(image, view, scale, self.grow);
            self.offset = (0., 0.);
            return;
        }
        let shown = self.shown(image, scale);
        let limit =
            |shown: f32, view: f32| (shown + view) / 2. - KEEP.min(shown / 2.).min(view / 2.);
        self.offset.0 = self
            .offset
            .0
            .clamp(-limit(shown.0, view.0), limit(shown.0, view.0));
        self.offset.1 = self
            .offset
            .1
            .clamp(-limit(shown.1, view.1), limit(shown.1, view.1));
    }

    /// The image's size on screen, in logical pixels.
    pub fn shown(&self, image: (f32, f32), scale: f32) -> (f32, f32) {
        (image.0 * self.zoom / scale, image.1 * self.zoom / scale)
    }

    /// The image's top-left corner from the viewport's.
    pub fn origin(&self, image: (f32, f32), view: (f32, f32), scale: f32) -> (f32, f32) {
        let shown = self.shown(image, scale);
        (
            view.0 / 2. + self.offset.0 - shown.0 / 2.,
            view.1 / 2. + self.offset.1 - shown.1 / 2.,
        )
    }

    /// Zoom to `zoom` keeping the image point under `anchor`, given from the
    /// viewport's centre, where it is.
    pub fn zoom_to(&mut self, zoom: f32, anchor: (f32, f32)) {
        let zoom = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        let ratio = zoom / self.zoom;
        self.offset = (
            anchor.0 - (anchor.0 - self.offset.0) * ratio,
            anchor.1 - (anchor.1 - self.offset.1) * ratio,
        );
        self.zoom = zoom;
        self.mode = Mode::Manual;
    }

    /// Zoom in by `steps` (out when negative).
    pub fn zoom_by(&mut self, steps: f32, anchor: (f32, f32)) {
        self.zoom_to(self.zoom * STEP.powf(steps), anchor);
    }

    pub fn fit(&mut self) {
        self.mode = Mode::Fit;
    }

    /// Real size, or back to fit when already there.
    pub fn toggle(&mut self, anchor: (f32, f32)) {
        if self.mode == Mode::Manual || self.zoom >= 1. {
            self.fit();
        } else {
            self.zoom_to(1., anchor);
        }
    }

    pub fn pan(&mut self, dx: f32, dy: f32) {
        self.offset = (self.offset.0 + dx, self.offset.1 + dy);
        self.mode = Mode::Manual;
    }

    /// The image pixel at `at`, given from the viewport's centre.
    pub fn pixel_at(&self, at: (f32, f32), image: (f32, f32), scale: f32) -> Option<(u32, u32)> {
        let per = self.zoom / scale;
        let x = (at.0 - self.offset.0) / per + image.0 / 2.;
        let y = (at.1 - self.offset.1) / per + image.1 / 2.;
        ((0. ..image.0).contains(&x) && (0. ..image.1).contains(&y)).then_some((x as u32, y as u32))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const IMAGE: (f32, f32) = (4000., 3000.);
    const VIEW: (f32, f32) = (1000., 800.);

    #[test]
    fn fit_shrinks_a_large_image_and_leaves_a_small_one() {
        assert!((fit_zoom(IMAGE, VIEW, 1., 1.) - 0.25).abs() < 1e-6);
        assert_eq!(fit_zoom((64., 64.), VIEW, 1., 1.), 1.);
        // On a 2x display the same viewport holds twice the pixels.
        assert!((fit_zoom(IMAGE, VIEW, 2., 1.) - 0.5).abs() < 1e-6);
    }

    #[test]
    fn a_vector_fit_grows_to_the_view_up_to_its_limit() {
        let mut viewport = Viewport {
            grow: 32.,
            ..Viewport::default()
        };
        viewport.apply((64., 32.), VIEW, 1.);
        assert!((viewport.zoom - 1000. / 64.).abs() < 1e-4);
        assert_eq!(fit_zoom((16., 16.), VIEW, 1., 32.), 32.);
        assert_eq!(fit_zoom((4., 4.), VIEW, 1., 512.), MAX_ZOOM);
        assert!((fit_zoom(IMAGE, VIEW, 1., 32.) - 0.25).abs() < 1e-6);
    }

    #[test]
    fn zooming_keeps_the_point_under_the_pointer() {
        let mut viewport = Viewport::default();
        viewport.apply(IMAGE, VIEW, 1.);
        let anchor = (200., -100.);
        let before = viewport.pixel_at(anchor, IMAGE, 1.).unwrap();
        viewport.zoom_to(2., anchor);
        let after = viewport.pixel_at(anchor, IMAGE, 1.).unwrap();
        assert!(before.0.abs_diff(after.0) <= 1 && before.1.abs_diff(after.1) <= 1);
        assert_eq!(viewport.mode, Mode::Manual);
    }

    #[test]
    fn zoom_stays_within_its_limits() {
        let mut viewport = Viewport::default();
        viewport.zoom_to(1000., (0., 0.));
        assert_eq!(viewport.zoom, MAX_ZOOM);
        viewport.zoom_to(0.0001, (0., 0.));
        assert_eq!(viewport.zoom, MIN_ZOOM);
    }

    #[test]
    fn panning_may_leave_the_image_but_never_all_of_it() {
        let mut viewport = Viewport::default();
        viewport.zoom_to(1., (0., 0.));
        viewport.pan(100_000., -100_000.);
        viewport.apply(IMAGE, VIEW, 1.);
        // Past the edge until KEEP of it is left: (4000 + 1000) / 2 - 96 and
        // (3000 + 800) / 2 - 96.
        assert_eq!(viewport.offset, (2404., -1804.));
        // A small image pans freely inside that range.
        let mut small = Viewport::default();
        small.zoom_to(1., (0., 0.));
        small.pan(50., 50.);
        small.apply((100., 100.), VIEW, 1.);
        assert_eq!(small.offset, (50., 50.));
        small.pan(100_000., 0.);
        small.apply((100., 100.), VIEW, 1.);
        assert_eq!(small.offset.0, 500.);
    }

    #[test]
    fn double_click_toggles_between_real_size_and_fit() {
        let mut viewport = Viewport::default();
        viewport.apply(IMAGE, VIEW, 1.);
        viewport.toggle((0., 0.));
        assert_eq!((viewport.mode, viewport.zoom), (Mode::Manual, 1.));
        viewport.toggle((0., 0.));
        assert_eq!(viewport.mode, Mode::Fit);
    }

    #[test]
    fn the_centre_of_the_viewport_is_the_centre_of_a_fitted_image() {
        let mut viewport = Viewport::default();
        viewport.apply(IMAGE, VIEW, 1.);
        assert_eq!(viewport.pixel_at((0., 0.), IMAGE, 1.), Some((2000, 1500)));
        assert_eq!(viewport.pixel_at((900., 0.), IMAGE, 1.), None);
    }
}
