//! Box-drawing, block and Powerline glyphs drawn to fill the whole cell, so TUI
//! borders join across rows at any line height. Fonts draw them only as tall as
//! their own metrics, which leaves seams when rows are taller than the font.
use gpui::{Bounds, Hsla, PathBuilder, Pixels, Point, Window, fill, point, px, size};

/// Arms of each line glyph U+2500–U+254F in code-point order, as up, right,
/// down, left: 0 none, 1 light, 2 heavy. Dashed forms are drawn solid.
#[rustfmt::skip]
const LINES: [[u8; 4]; 0x50] = [
    [0, 1, 0, 1], [0, 2, 0, 2], [1, 0, 1, 0], [2, 0, 2, 0],
    [0, 1, 0, 1], [0, 2, 0, 2], [1, 0, 1, 0], [2, 0, 2, 0],
    [0, 1, 0, 1], [0, 2, 0, 2], [1, 0, 1, 0], [2, 0, 2, 0],
    [0, 1, 1, 0], [0, 2, 1, 0], [0, 1, 2, 0], [0, 2, 2, 0],
    [0, 0, 1, 1], [0, 0, 1, 2], [0, 0, 2, 1], [0, 0, 2, 2],
    [1, 1, 0, 0], [1, 2, 0, 0], [2, 1, 0, 0], [2, 2, 0, 0],
    [1, 0, 0, 1], [1, 0, 0, 2], [2, 0, 0, 1], [2, 0, 0, 2],
    [1, 1, 1, 0], [1, 2, 1, 0], [2, 1, 1, 0], [1, 1, 2, 0],
    [2, 1, 2, 0], [2, 2, 1, 0], [1, 2, 2, 0], [2, 2, 2, 0],
    [1, 0, 1, 1], [1, 0, 1, 2], [2, 0, 1, 1], [1, 0, 2, 1],
    [2, 0, 2, 1], [2, 0, 1, 2], [1, 0, 2, 2], [2, 0, 2, 2],
    [0, 1, 1, 1], [0, 1, 1, 2], [0, 2, 1, 1], [0, 2, 1, 2],
    [0, 1, 2, 1], [0, 1, 2, 2], [0, 2, 2, 1], [0, 2, 2, 2],
    [1, 1, 0, 1], [1, 1, 0, 2], [1, 2, 0, 1], [1, 2, 0, 2],
    [2, 1, 0, 1], [2, 1, 0, 2], [2, 2, 0, 1], [2, 2, 0, 2],
    [1, 1, 1, 1], [1, 1, 1, 2], [1, 2, 1, 1], [1, 2, 1, 2],
    [2, 1, 1, 1], [1, 1, 2, 1], [2, 1, 2, 1], [2, 1, 1, 2],
    [2, 2, 1, 1], [1, 1, 2, 2], [1, 2, 2, 1], [2, 2, 1, 2],
    [1, 2, 2, 2], [2, 1, 2, 2], [2, 2, 2, 1], [2, 2, 2, 2],
    [0, 1, 0, 1], [0, 2, 0, 2], [1, 0, 1, 0], [2, 0, 2, 0],
];

/// Half lines U+2574–U+257F, same encoding.
#[rustfmt::skip]
const HALVES: [[u8; 4]; 12] = [
    [0, 0, 0, 1], [1, 0, 0, 0], [0, 1, 0, 0], [0, 0, 1, 0],
    [0, 0, 0, 2], [2, 0, 0, 0], [0, 2, 0, 0], [0, 0, 2, 0],
    [0, 2, 0, 1], [1, 0, 2, 0], [0, 1, 0, 2], [2, 0, 1, 0],
];

/// Double and mixed lines U+2550–U+256C on a 5×5 grid: columns are left space,
/// outer rail, gap, inner rail, right space (rows likewise, top to bottom).
/// Each row is a bit mask, leftmost column highest. A single line runs in the
/// gap, which is exactly where ─ and │ sit, so mixed glyphs meet them.
/// Order: ═ ║ ╒ ╓ ╔ ╕ ╖ ╗ ╘ ╙ ╚ ╛ ╜ ╝ ╞ ╟ ╠ ╡ ╢ ╣ ╤ ╥ ╦ ╧ ╨ ╩ ╪ ╫ ╬
#[rustfmt::skip]
const DOUBLES: [[u8; 5]; 29] = [
    [0b00000, 0b11111, 0b00000, 0b11111, 0b00000],
    [0b01010, 0b01010, 0b01010, 0b01010, 0b01010],
    [0b00000, 0b00111, 0b00100, 0b00111, 0b00100],
    [0b00000, 0b00000, 0b01111, 0b01010, 0b01010],
    [0b00000, 0b01111, 0b01000, 0b01011, 0b01010],
    [0b00000, 0b11100, 0b00100, 0b11100, 0b00100],
    [0b00000, 0b00000, 0b11110, 0b01010, 0b01010],
    [0b00000, 0b11110, 0b00010, 0b11010, 0b01010],
    [0b00100, 0b00111, 0b00100, 0b00111, 0b00000],
    [0b01010, 0b01010, 0b01111, 0b00000, 0b00000],
    [0b01010, 0b01011, 0b01000, 0b01111, 0b00000],
    [0b00100, 0b11100, 0b00100, 0b11100, 0b00000],
    [0b01010, 0b01010, 0b11110, 0b00000, 0b00000],
    [0b01010, 0b11010, 0b00010, 0b11110, 0b00000],
    [0b00100, 0b00111, 0b00100, 0b00111, 0b00100],
    [0b01010, 0b01010, 0b01011, 0b01010, 0b01010],
    [0b01010, 0b01011, 0b01000, 0b01011, 0b01010],
    [0b00100, 0b11100, 0b00100, 0b11100, 0b00100],
    [0b01010, 0b01010, 0b11010, 0b01010, 0b01010],
    [0b01010, 0b11010, 0b00010, 0b11010, 0b01010],
    [0b00000, 0b11111, 0b00000, 0b11111, 0b00100],
    [0b00000, 0b00000, 0b11111, 0b01010, 0b01010],
    [0b00000, 0b11111, 0b00000, 0b11011, 0b01010],
    [0b00100, 0b11111, 0b00000, 0b11111, 0b00000],
    [0b01010, 0b01010, 0b11111, 0b00000, 0b00000],
    [0b01010, 0b11011, 0b00000, 0b11111, 0b00000],
    [0b00100, 0b11111, 0b00100, 0b11111, 0b00100],
    [0b01010, 0b01010, 0b11111, 0b01010, 0b01010],
    [0b01010, 0b11011, 0b00000, 0b11011, 0b01010],
];

/// Quadrants U+2596–U+259F as upper-left, upper-right, lower-left, lower-right.
#[rustfmt::skip]
const QUADRANTS: [[bool; 4]; 10] = [
    [false, false, true, false], [false, false, false, true],
    [true, false, false, false], [true, false, true, true],
    [true, false, false, true], [true, true, true, false],
    [true, true, false, true], [false, true, false, false],
    [false, true, true, false], [false, true, true, true],
];

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Shape {
    /// A filled rectangle at this opacity.
    Rect(Bounds<Pixels>, f32),
    Polygon(Vec<Point<Pixels>>),
    /// Stroked: line to the bend, quadratic curve to the third point, line on.
    Corner([Point<Pixels>; 4]),
    Polyline(Vec<Point<Pixels>>),
}

/// A cell's edges and pixel-snapped centering, in absolute pixels.
#[derive(Clone, Copy)]
struct Cell {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl Cell {
    fn new(bounds: Bounds<Pixels>) -> Self {
        Self {
            x: bounds.origin.x.into(),
            y: bounds.origin.y.into(),
            w: bounds.size.width.into(),
            h: bounds.size.height.into(),
        }
    }

    fn rect(x0: f32, y0: f32, x1: f32, y1: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x0), px(y0)), size(px(x1 - x0), px(y1 - y0)))
    }

    /// Left edge of a centered vertical line `s` wide.
    fn vx(self, s: f32) -> f32 {
        self.x + ((self.w - s) / 2.).floor()
    }

    /// Top edge of a centered horizontal line `s` tall.
    fn hy(self, s: f32) -> f32 {
        self.y + ((self.h - s) / 2.).floor()
    }
}

fn arms(ch: char) -> Option<[u8; 4]> {
    match ch as u32 {
        code @ 0x2500..=0x254f => Some(LINES[(code - 0x2500) as usize]),
        code @ 0x2574..=0x257f => Some(HALVES[(code - 0x2574) as usize]),
        _ => None,
    }
}

/// Whether `ch` is drawn here rather than by the font.
pub(super) fn handles(ch: char) -> bool {
    arms(ch).is_some()
        || matches!(
            ch as u32,
            0x2550..=0x256c | 0x256d..=0x2570 | 0x2580..=0x259f | 0xe0b0..=0xe0b3
        )
}

/// Light stroke width for a font size; heavy is twice this.
pub(super) fn stroke(font_size: f32) -> f32 {
    (font_size / 16.).round().max(1.)
}

/// Each arm runs from its edge through the junction, so arms of different
/// weights still overlap at the center.
fn lines(c: Cell, [up, right, down, left]: [u8; 4], light: f32) -> Vec<Shape> {
    let width = |weight: u8| f32::from(weight) * light;
    let (vmax, hmax) = (width(up.max(down)), width(left.max(right)));
    let (cx, cy) = (c.x + (c.w / 2.).floor(), c.y + (c.h / 2.).floor());
    let mut out = Vec::new();
    if up > 0 {
        let s = width(up);
        let bottom = if hmax > 0. { c.hy(hmax) + hmax } else { cy };
        out.push(Cell::rect(c.vx(s), c.y, c.vx(s) + s, bottom));
    }
    if down > 0 {
        let s = width(down);
        let top = if hmax > 0. { c.hy(hmax) } else { cy };
        out.push(Cell::rect(c.vx(s), top, c.vx(s) + s, c.y + c.h));
    }
    if left > 0 {
        let s = width(left);
        let end = if vmax > 0. { c.vx(vmax) + vmax } else { cx };
        out.push(Cell::rect(c.x, c.hy(s), end, c.hy(s) + s));
    }
    if right > 0 {
        let s = width(right);
        let start = if vmax > 0. { c.vx(vmax) } else { cx };
        out.push(Cell::rect(start, c.hy(s), c.x + c.w, c.hy(s) + s));
    }
    out.into_iter().map(|rect| Shape::Rect(rect, 1.)).collect()
}

/// A double-line glyph: each run of set grid cells in a row becomes one rect.
fn doubles(c: Cell, code: u32, light: f32) -> Vec<Shape> {
    // Cell edge, three rail-width bands, cell edge.
    let edges = |start: f32, at: f32, end: f32| {
        let s = light;
        [start, at, at + s, at + 2. * s, at + 3. * s, end]
    };
    let xs = edges(c.x, c.vx(3. * light), c.x + c.w);
    let ys = edges(c.y, c.hy(3. * light), c.y + c.h);
    let mut out = Vec::new();
    for (row, mask) in DOUBLES[(code - 0x2550) as usize].into_iter().enumerate() {
        let on = |col: usize| mask & (0b10000 >> col) != 0;
        let mut col = 0;
        while col < 5 {
            if !on(col) {
                col += 1;
                continue;
            }
            let start = col;
            while col < 5 && on(col) {
                col += 1;
            }
            let rect = Cell::rect(xs[start], ys[row], xs[col], ys[row + 1]);
            out.push(Shape::Rect(rect, 1.));
        }
    }
    out
}

/// ╭╮╯╰, stroked through the light line centers.
fn rounded(c: Cell, code: u32, light: f32) -> Shape {
    let (cx, cy) = (c.vx(light) + light / 2., c.hy(light) + light / 2.);
    let r = (c.w / 2.).min(c.h / 2.);
    let down = matches!(code, 0x256d | 0x256e);
    let toward = if matches!(code, 0x256d | 0x2570) {
        1.
    } else {
        -1.
    };
    let p = |x: f32, y: f32| point(px(x), px(y));
    Shape::Corner([
        p(cx, if down { c.y + c.h } else { c.y }),
        p(cx, if down { cy + r } else { cy - r }),
        p(cx + toward * r, cy),
        p(if toward > 0. { c.x + c.w } else { c.x }, cy),
    ])
}

/// Block elements U+2580–U+259F.
fn block(c: Cell, code: u32) -> Vec<Shape> {
    let Cell { x, y, w, h } = c;
    let rect = match code {
        0x2580 => Cell::rect(x, y, x + w, y + (h / 2.).round()),
        0x2581..=0x2588 => {
            let eighths = (code - 0x2580) as f32;
            Cell::rect(x, y + h - (h * eighths / 8.).round(), x + w, y + h)
        }
        0x2589..=0x258f => {
            let eighths = (0x2590 - code) as f32;
            Cell::rect(x, y, x + (w * eighths / 8.).round(), y + h)
        }
        0x2590 => Cell::rect(x + (w / 2.).round(), y, x + w, y + h),
        0x2591..=0x2593 => {
            return vec![Shape::Rect(
                Cell::rect(x, y, x + w, y + h),
                (code - 0x2590) as f32 * 0.25,
            )];
        }
        0x2594 => Cell::rect(x, y, x + w, y + (h / 8.).round()),
        0x2595 => Cell::rect(x + w - (w / 8.).round(), y, x + w, y + h),
        _ => {
            let (mx, my) = (x + (w / 2.).round(), y + (h / 2.).round());
            let parts = [
                Cell::rect(x, y, mx, my),
                Cell::rect(mx, y, x + w, my),
                Cell::rect(x, my, mx, y + h),
                Cell::rect(mx, my, x + w, y + h),
            ];
            return parts
                .into_iter()
                .zip(QUADRANTS[(code - 0x2596) as usize])
                .filter(|(_, on)| *on)
                .map(|(part, _)| Shape::Rect(part, 1.))
                .collect();
        }
    };
    vec![Shape::Rect(rect, 1.)]
}

/// Powerline arrows U+E0B0–U+E0B3: solid and thin, pointing right then left.
fn powerline(c: Cell, code: u32) -> Shape {
    let (tip, base) = if code <= 0xe0b1 {
        (c.x + c.w, c.x)
    } else {
        (c.x, c.x + c.w)
    };
    let points = vec![
        point(px(base), px(c.y)),
        point(px(tip), px(c.y + c.h / 2.)),
        point(px(base), px(c.y + c.h)),
    ];
    if code.is_multiple_of(2) {
        Shape::Polygon(points)
    } else {
        Shape::Polyline(points)
    }
}

/// The shapes for `ch` in `cell`, or `None` when the font should draw it.
pub(super) fn shapes(ch: char, cell: Bounds<Pixels>, light: f32) -> Option<Vec<Shape>> {
    let c = Cell::new(cell);
    if let Some(arms) = arms(ch) {
        return Some(lines(c, arms, light));
    }
    let code = ch as u32;
    match code {
        0x2550..=0x256c => Some(doubles(c, code, light)),
        0x256d..=0x2570 => Some(vec![rounded(c, code, light)]),
        0x2580..=0x259f => Some(block(c, code)),
        0xe0b0..=0xe0b3 => Some(vec![powerline(c, code)]),
        _ => None,
    }
}

fn polyline(points: &[Point<Pixels>], mut path: PathBuilder) -> PathBuilder {
    path.move_to(points[0]);
    for &next in &points[1..] {
        path.line_to(next);
    }
    path
}

pub(super) fn paint(ch: char, cell: Bounds<Pixels>, color: Hsla, light: f32, window: &mut Window) {
    for shape in shapes(ch, cell, light).unwrap_or_default() {
        let path = match shape {
            Shape::Rect(bounds, opacity) => {
                window.paint_quad(fill(bounds, color.opacity(opacity)));
                continue;
            }
            Shape::Polygon(points) => {
                let mut path = polyline(&points, PathBuilder::fill());
                path.close();
                path
            }
            Shape::Corner([start, bend, end, tail]) => {
                let mut path = PathBuilder::stroke(px(light));
                path.move_to(start);
                path.line_to(bend);
                path.curve_to(end, point(bend.x, end.y));
                path.line_to(tail);
                path
            }
            Shape::Polyline(points) => polyline(&points, PathBuilder::stroke(px(light))),
        };
        if let Ok(path) = path.build() {
            window.paint_path(path, color);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cell() -> Bounds<Pixels> {
        Bounds::new(point(px(0.), px(0.)), size(px(10.), px(21.)))
    }

    fn rects(ch: char) -> Vec<Bounds<Pixels>> {
        shapes(ch, cell(), 1.)
            .unwrap()
            .into_iter()
            .map(|shape| match shape {
                Shape::Rect(bounds, _) => bounds,
                other => panic!("expected rect, got {other:?}"),
            })
            .collect()
    }

    fn extent(
        parts: &[Bounds<Pixels>],
        start: fn(&Bounds<Pixels>) -> Pixels,
        end: fn(&Bounds<Pixels>) -> Pixels,
    ) -> (f32, f32) {
        let low = parts
            .iter()
            .map(|b| f32::from(start(b)))
            .fold(f32::MAX, f32::min);
        let high = parts
            .iter()
            .map(|b| f32::from(end(b)))
            .fold(f32::MIN, f32::max);
        (low, high)
    }

    #[test]
    fn lines_reach_the_cell_edges_so_rows_join() {
        assert_eq!(extent(&rects('│'), Bounds::top, Bounds::bottom), (0., 21.));
        assert_eq!(extent(&rects('─'), Bounds::left, Bounds::right), (0., 10.));
        assert!(rects('┌').iter().any(|b| f32::from(b.bottom()) == 21.));
        assert!(rects('┘').iter().any(|b| f32::from(b.top()) == 0.));
    }

    #[test]
    fn heavy_arms_are_twice_as_thick() {
        assert!(rects('┃').iter().all(|b| f32::from(b.size.width) == 2.));
        assert!(rects('│').iter().all(|b| f32::from(b.size.width) == 1.));
    }

    #[test]
    fn blocks_powerline_and_corners_are_drawn_but_text_is_not() {
        assert_eq!(rects('█'), vec![cell()]);
        assert_eq!(rects('▌').len(), 1);
        assert_eq!(rects('▙').len(), 3);
        assert!(handles('\u{e0b0}'));
        assert!(handles('╭'));
        assert!(!handles('a'));
        assert_eq!(stroke(16.), 1.);
        assert_eq!(stroke(24.), 2.);
    }

    fn covers(parts: &[Bounds<Pixels>], x: f32, y: f32) -> bool {
        parts.iter().any(|b| b.contains(&point(px(x), px(y))))
    }

    #[test]
    fn every_double_line_is_drawn() {
        for code in 0x2550..=0x256c {
            let ch = char::from_u32(code).unwrap();
            assert!(handles(ch), "{ch}");
            assert!(!rects(ch).is_empty(), "{ch}");
        }
    }

    #[test]
    fn double_rails_reach_the_edges_one_stroke_apart() {
        // 10×21 cell at stroke 1: rails at x 3 and 5, y 9 and 11; single lines at 4 and 10.
        let across = rects('═');
        assert_eq!(extent(&across, Bounds::left, Bounds::right), (0., 10.));
        assert!(covers(&across, 0.5, 9.5) && covers(&across, 9.5, 11.5));
        assert!(!covers(&across, 5., 10.5));
        let down = rects('║');
        assert_eq!(extent(&down, Bounds::top, Bounds::bottom), (0., 21.));
        assert!(covers(&down, 3.5, 0.5) && covers(&down, 5.5, 20.5));
        assert!(!covers(&down, 4.5, 10.));
    }

    #[test]
    fn double_junctions_leave_the_gaps_open() {
        let cross = rects('╬');
        assert!(!covers(&cross, 4.5, 10.5), "center");
        assert!(!covers(&cross, 4.5, 2.), "between the upper rails");
        assert!(!covers(&cross, 1., 10.5), "between the left rails");
        let corner = rects('╔');
        assert!(covers(&corner, 3.5, 9.5) && covers(&corner, 9.5, 9.5));
        assert!(covers(&corner, 5.5, 11.5) && covers(&corner, 5.5, 20.5));
        assert!(!covers(&corner, 4.5, 10.5));
    }

    #[test]
    fn mixed_junctions_line_up_with_single_lines() {
        // ╞'s single stroke sits where │ does; ╟'s single stroke where ─ does.
        let x = f32::from(rects('│')[0].left()) + 0.5;
        assert!(covers(&rects('╞'), x, 0.5) && covers(&rects('╞'), x, 20.5));
        let y = f32::from(rects('─')[0].top()) + 0.5;
        assert!(covers(&rects('╟'), 9.5, y));
        assert!(!covers(&rects('╟'), 4.5, y), "stays out of the rail gap");
        assert!(covers(&rects('╫'), 4.5, y), "crosses the rails");
    }
}
