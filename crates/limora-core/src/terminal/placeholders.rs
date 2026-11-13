use super::surface::Cell;
use ghostty_vt::style::StyleColor;
use std::sync::Arc;

pub const PLACEHOLDER: char = '\u{10EEEE}';

const DIACRITICS: [u32; 297] = [
    0x0305, 0x030D, 0x030E, 0x0310, 0x0312, 0x033D, 0x033E, 0x033F, 0x0346, 0x034A, 0x034B, 0x034C,
    0x0350, 0x0351, 0x0352, 0x0357, 0x035B, 0x0363, 0x0364, 0x0365, 0x0366, 0x0367, 0x0368, 0x0369,
    0x036A, 0x036B, 0x036C, 0x036D, 0x036E, 0x036F, 0x0483, 0x0484, 0x0485, 0x0486, 0x0487, 0x0592,
    0x0593, 0x0594, 0x0595, 0x0597, 0x0598, 0x0599, 0x059C, 0x059D, 0x059E, 0x059F, 0x05A0, 0x05A1,
    0x05A8, 0x05A9, 0x05AB, 0x05AC, 0x05AF, 0x05C4, 0x0610, 0x0611, 0x0612, 0x0613, 0x0614, 0x0615,
    0x0616, 0x0617, 0x0657, 0x0658, 0x0659, 0x065A, 0x065B, 0x065D, 0x065E, 0x06D6, 0x06D7, 0x06D8,
    0x06D9, 0x06DA, 0x06DB, 0x06DC, 0x06DF, 0x06E0, 0x06E1, 0x06E2, 0x06E4, 0x06E7, 0x06E8, 0x06EB,
    0x06EC, 0x0730, 0x0732, 0x0733, 0x0735, 0x0736, 0x073A, 0x073D, 0x073F, 0x0740, 0x0741, 0x0743,
    0x0745, 0x0747, 0x0749, 0x074A, 0x07EB, 0x07EC, 0x07ED, 0x07EE, 0x07EF, 0x07F0, 0x07F1, 0x07F3,
    0x0816, 0x0817, 0x0818, 0x0819, 0x081B, 0x081C, 0x081D, 0x081E, 0x081F, 0x0820, 0x0821, 0x0822,
    0x0823, 0x0825, 0x0826, 0x0827, 0x0829, 0x082A, 0x082B, 0x082C, 0x082D, 0x0951, 0x0953, 0x0954,
    0x0F82, 0x0F83, 0x0F86, 0x0F87, 0x135D, 0x135E, 0x135F, 0x17DD, 0x193A, 0x1A17, 0x1A75, 0x1A76,
    0x1A77, 0x1A78, 0x1A79, 0x1A7A, 0x1A7B, 0x1A7C, 0x1B6B, 0x1B6D, 0x1B6E, 0x1B6F, 0x1B70, 0x1B71,
    0x1B72, 0x1B73, 0x1CD0, 0x1CD1, 0x1CD2, 0x1CDA, 0x1CDB, 0x1CE0, 0x1DC0, 0x1DC1, 0x1DC3, 0x1DC4,
    0x1DC5, 0x1DC6, 0x1DC7, 0x1DC8, 0x1DC9, 0x1DCB, 0x1DCC, 0x1DD1, 0x1DD2, 0x1DD3, 0x1DD4, 0x1DD5,
    0x1DD6, 0x1DD7, 0x1DD8, 0x1DD9, 0x1DDA, 0x1DDB, 0x1DDC, 0x1DDD, 0x1DDE, 0x1DDF, 0x1DE0, 0x1DE1,
    0x1DE2, 0x1DE3, 0x1DE4, 0x1DE5, 0x1DE6, 0x1DFE, 0x20D0, 0x20D1, 0x20D4, 0x20D5, 0x20D6, 0x20D7,
    0x20DB, 0x20DC, 0x20E1, 0x20E7, 0x20E9, 0x20F0, 0x2CEF, 0x2CF0, 0x2CF1, 0x2DE0, 0x2DE1, 0x2DE2,
    0x2DE3, 0x2DE4, 0x2DE5, 0x2DE6, 0x2DE7, 0x2DE8, 0x2DE9, 0x2DEA, 0x2DEB, 0x2DEC, 0x2DED, 0x2DEE,
    0x2DEF, 0x2DF0, 0x2DF1, 0x2DF2, 0x2DF3, 0x2DF4, 0x2DF5, 0x2DF6, 0x2DF7, 0x2DF8, 0x2DF9, 0x2DFA,
    0x2DFB, 0x2DFC, 0x2DFD, 0x2DFE, 0x2DFF, 0xA66F, 0xA67C, 0xA67D, 0xA6F0, 0xA6F1, 0xA8E0, 0xA8E1,
    0xA8E2, 0xA8E3, 0xA8E4, 0xA8E5, 0xA8E6, 0xA8E7, 0xA8E8, 0xA8E9, 0xA8EA, 0xA8EB, 0xA8EC, 0xA8ED,
    0xA8EE, 0xA8EF, 0xA8F0, 0xA8F1, 0xAAB0, 0xAAB2, 0xAAB3, 0xAAB7, 0xAAB8, 0xAABE, 0xAABF, 0xAAC1,
    0xFE20, 0xFE21, 0xFE22, 0xFE23, 0xFE24, 0xFE25, 0xFE26, 0x10A0F, 0x10A38, 0x1D185, 0x1D186,
    0x1D187, 0x1D188, 0x1D189, 0x1D1AA, 0x1D1AB, 0x1D1AC, 0x1D1AD, 0x1D242, 0x1D243, 0x1D244,
];

pub(super) struct Virtual {
    pub image: u32,
    pub placement: u32,
    pub z: i32,
    pub grid: (u32, u32),
    pub source: (u32, u32, u32, u32),
}

#[derive(Debug, PartialEq)]
pub(super) struct Part {
    pub image: u32,
    pub z: i32,
    pub col: i32,
    pub row: i32,
    pub offset: (u32, u32),
    pub width: u32,
    pub height: u32,
    pub source: (f32, f32, f32, f32),
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Mark {
    image: u32,
    placement: u32,
    row: u32,
    col: u32,
}

fn color_id(color: StyleColor) -> Option<u32> {
    match color {
        StyleColor::Palette(index) => Some(u32::from(index.0)),
        StyleColor::Rgb(rgb) => {
            Some(u32::from(rgb.r) << 16 | u32::from(rgb.g) << 8 | u32::from(rgb.b))
        }
        StyleColor::None => None,
    }
}

fn number(ch: char) -> Option<u32> {
    DIACRITICS
        .binary_search(&u32::from(ch))
        .ok()
        .map(|at| at as u32)
}

fn mark(cell: &Cell, before: Option<Mark>) -> Option<Mark> {
    let mut chars = cell.text.chars();
    if chars.next()? != PLACEHOLDER {
        return None;
    }
    let low = color_id(cell.style.fg_color)?;
    let placement = color_id(cell.style.underline_color).unwrap_or(0);
    let (row, col, high) = (
        chars.next().and_then(number),
        chars.next().and_then(number),
        chars.next().and_then(number),
    );
    let before = before.filter(|b| b.image & 0xFF_FFFF == low && b.placement == placement);
    let row = row.or(before.map(|b| b.row)).unwrap_or(0);
    let col = col
        .or(before.filter(|b| b.row == row).map(|b| b.col + 1))
        .unwrap_or(0);
    let high = high.or(before.map(|b| b.image >> 24)).unwrap_or(0);
    Some(Mark {
        image: high << 24 | low,
        placement,
        row,
        col,
    })
}

pub(super) fn resolve(
    rows: &[Arc<Vec<Cell>>],
    virtuals: &[Virtual],
    cell: (u32, u32),
) -> Vec<Part> {
    let mut parts = Vec::new();
    for (y, line) in rows.iter().enumerate() {
        if !line.iter().any(|cell| cell.text.starts_with(PLACEHOLDER)) {
            continue;
        }
        let (mut before, mut run) = (None, None::<(Mark, usize, u32)>);
        for (x, item) in line.iter().enumerate() {
            let here = mark(item, before);
            before = here;
            let grows = matches!((run, here), (Some((start, _, len)), Some(next))
                if (next.image, next.placement, next.row) == (start.image, start.placement, start.row)
                    && next.col == start.col + len);
            if grows && let Some((_, _, len)) = run.as_mut() {
                *len += 1;
                continue;
            }
            parts.extend(run.and_then(|run| part(run, y, virtuals, cell)));
            run = here.map(|mark| (mark, x, 1));
        }
        parts.extend(run.and_then(|run| part(run, y, virtuals, cell)));
    }
    parts
}

fn part(
    (mark, x, len): (Mark, usize, u32),
    y: usize,
    virtuals: &[Virtual],
    (cell_width, cell_height): (u32, u32),
) -> Option<Part> {
    let placement = virtuals.iter().find(|v| {
        v.image == mark.image && (mark.placement == 0 || v.placement == mark.placement)
    })?;
    let (cols, rows) = placement.grid;
    let (source_x, source_y, source_width, source_height) = placement.source;
    if [
        cell_width,
        cell_height,
        cols,
        rows,
        source_width,
        source_height,
    ]
    .contains(&0)
    {
        return None;
    }
    let (box_width, box_height) = (f64::from(cols * cell_width), f64::from(rows * cell_height));
    let scale = (box_width / f64::from(source_width)).min(box_height / f64::from(source_height));
    let left = (box_width - f64::from(source_width) * scale) / 2.;
    let top = (box_height - f64::from(source_height) * scale) / 2.;
    let (cell_left, cell_top) = (
        f64::from(mark.col * cell_width),
        f64::from(mark.row * cell_height),
    );
    let x0 = cell_left.max(left);
    let x1 = (cell_left + f64::from(len * cell_width)).min(box_width - left);
    let y0 = cell_top.max(top);
    let y1 = (cell_top + f64::from(cell_height)).min(box_height - top);
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    Some(Part {
        image: mark.image,
        z: placement.z,
        col: x as i32,
        row: y as i32,
        offset: (
            (x0 - cell_left).round() as u32,
            (y0 - cell_top).round() as u32,
        ),
        width: (x1 - x0).round() as u32,
        height: (y1 - y0).round() as u32,
        source: (
            (f64::from(source_x) + (x0 - left) / scale) as f32,
            (f64::from(source_y) + (y0 - top) / scale) as f32,
            ((x1 - x0) / scale) as f32,
            ((y1 - y0) / scale) as f32,
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ghostty_vt::style::{PaletteIndex, RgbColor, Style};

    fn cell(text: &str, fg: StyleColor) -> Cell {
        Cell {
            text: text.into(),
            width: 1,
            foreground: RgbColor::default(),
            background: RgbColor::default(),
            style: Style {
                fg_color: fg,
                ..Style::default()
            },
            link: None,
        }
    }

    fn at(n: usize) -> char {
        char::from_u32(DIACRITICS[n]).unwrap()
    }

    #[test]
    fn the_table_is_sorted_so_lookups_find_each_number() {
        assert!(DIACRITICS.is_sorted());
        assert_eq!(number(at(0)), Some(0));
        assert_eq!(number(at(296)), Some(296));
        assert_eq!(number('a'), None);
    }

    #[test]
    fn colours_and_diacritics_name_the_image_row_and_column() {
        let rgb = StyleColor::Rgb(RgbColor { r: 1, g: 2, b: 3 });
        let first = mark(
            &cell(&format!("{PLACEHOLDER}{}{}{}", at(4), at(9), at(2)), rgb),
            None,
        );
        assert_eq!(
            first,
            Some(Mark {
                image: 2 << 24 | 0x010203,
                placement: 0,
                row: 4,
                col: 9
            })
        );
        let next = mark(&cell(&PLACEHOLDER.to_string(), rgb), first).unwrap();
        assert_eq!(
            (next.image, next.row, next.col),
            (first.unwrap().image, 4, 10)
        );
        let other = StyleColor::Palette(PaletteIndex(5));
        let fresh = mark(&cell(&PLACEHOLDER.to_string(), other), first).unwrap();
        assert_eq!((fresh.image, fresh.row, fresh.col), (5, 0, 0));
        assert_eq!(mark(&cell("x", rgb), None), None);
    }

    #[test]
    fn a_tall_image_shows_only_where_it_lies_in_its_box() {
        let virtuals = [Virtual {
            image: 9,
            placement: 0,
            z: 0,
            grid: (4, 2),
            source: (0, 0, 10, 20),
        }];
        let blank = cell(" ", StyleColor::None);
        let line = |row: usize| {
            let mut cells = vec![blank.clone()];
            for col in 0..4 {
                let text = format!("{PLACEHOLDER}{}{}", at(row), at(col));
                cells.push(cell(&text, StyleColor::Palette(PaletteIndex(9))));
            }
            Arc::new(cells)
        };
        let parts = resolve(&[line(0), line(1)], &virtuals, (10, 20));
        assert_eq!(parts.len(), 2);
        assert_eq!(
            parts[0],
            Part {
                image: 9,
                z: 0,
                col: 1,
                row: 0,
                offset: (10, 0),
                width: 20,
                height: 20,
                source: (0., 0., 10., 10.),
            }
        );
        assert_eq!((parts[1].row, parts[1].source), (1, (0., 10., 10., 10.)));
    }
}
