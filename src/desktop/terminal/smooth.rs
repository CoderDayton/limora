//! Smooth scrolling: wheel notches ease in and touchpads move by pixels.
//! The view may stop between two rows while it moves, and settles on a whole
//! row once the wheel rests.
use super::TerminalView;
use crate::desktop::ui::theme::look;
use gpui::{Context, Pixels, Window, px};
use std::time::{Duration, Instant};

/// A notch covers about two thirds of what is left in this long.
const EASE: f32 = 0.04;
/// What is left is finished at once below this many rows.
const NEAR: f32 = 0.02;
/// The wheel rests this long before the view settles; also long enough for
/// the mirror to have published the last move.
const REST: Duration = Duration::from_millis(120);
/// The longest frame a step counts, so a stall does not turn into a jump.
const FRAME_MAX: f32 = 0.05;

#[derive(Default)]
pub(super) struct Glide {
    /// Rows still to move, down when positive.
    left: f32,
    stepped: Option<Instant>,
    moved: Option<Instant>,
    /// A frame callback is waiting.
    running: bool,
}

impl Glide {
    /// Drop what is left to move.
    pub fn stop(&mut self) {
        self.left = 0.;
    }

    fn push(&mut self, rows: f32) {
        // A turn takes effect at once.
        if self.left * rows < 0. {
            self.left = 0.;
        }
        self.left += rows;
    }

    /// Take the part of what is left that `dt` seconds cover.
    fn step(&mut self, dt: f32) -> f32 {
        let part = self.left * (1. - (-dt.min(FRAME_MAX) / EASE).exp());
        let step = if (self.left - part).abs() < NEAR {
            self.left
        } else {
            part
        };
        self.left -= step;
        step
    }
}

/// The shortest way from `lean` to a whole row.
fn settle(lean: f32) -> f32 {
    if lean < 0.5 { lean } else { lean - 1. }
}

impl TerminalView {
    /// How far down the screen is drawn while it is between two rows.
    pub(super) fn shift(&self) -> Pixels {
        px((self.lean * f64::from(self.line_height)).round() as f32)
    }

    /// Scroll `rows` down; `notch` eases them in, otherwise they follow the
    /// fingers.
    pub(super) fn glide_by(
        &mut self,
        rows: f32,
        notch: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if notch && look::motion() {
            self.glide.push(rows);
        } else {
            self.glide.stop();
            self.glide_now(rows);
        }
        if !self.glide.running {
            self.glide.running = true;
            self.glide.stepped = Some(Instant::now());
            cx.on_next_frame(window, Self::glide_frame);
        }
    }

    fn glide_now(&mut self, rows: f32) {
        let now = Some(Instant::now());
        (self.scrolled, self.glide.moved) = (now, now);
        self.client.run(move |mirror| mirror.glide(f64::from(rows)));
    }

    fn glide_frame(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let now = Instant::now();
        let dt = self
            .glide
            .stepped
            .replace(now)
            .map_or(0., |at| (now - at).as_secs_f32());
        if self.glide.left != 0. {
            let step = self.glide.step(dt);
            self.glide_now(step);
        } else if self.glide.moved.is_none_or(|at| now - at >= REST) {
            let lean = self.client.view().lean as f32;
            if lean == 0. {
                self.glide.running = false;
                return;
            }
            if look::motion() {
                self.glide.push(settle(lean));
            } else {
                self.glide_now(settle(lean));
            }
        }
        cx.on_next_frame(window, Self::glide_frame);
    }
}

#[cfg(test)]
mod tests {
    use super::{Glide, settle};

    #[test]
    fn a_notch_eases_in_and_lands_exactly() {
        let mut glide = Glide::default();
        glide.push(3.);
        let (mut moved, mut last) = (0., f32::MAX);
        let mut frames = 0;
        while glide.left != 0. {
            let step = glide.step(1. / 60.);
            assert!(step > 0. && (step <= last || glide.left == 0.));
            (moved, last) = (moved + step, step);
            frames += 1;
            assert!(frames < 30, "still moving after half a second");
        }
        assert!((moved - 3.).abs() < 1e-4);
        assert!(frames > 5);
    }

    #[test]
    fn turning_around_drops_the_old_way() {
        let mut glide = Glide::default();
        glide.push(5.);
        glide.push(-1.);
        assert_eq!(glide.left, -1.);
        glide.push(-1.);
        assert_eq!(glide.left, -2.);
    }

    #[test]
    fn settling_takes_the_shorter_way() {
        assert_eq!(settle(0.25), 0.25);
        assert_eq!(settle(0.75), -0.25);
    }
}
