//! Sixel images, shown through the engine's Kitty graphics: each finished
//! Sixel sequence is decoded and placed as a Kitty image where it ended.

const MAX_SIDE: usize = 4096;
const MAX_PIXELS: usize = 8 * 1024 * 1024;
const REGISTERS: usize = 1024;
const CHUNK: usize = 4096;
const ESC: u8 = 0x1b;

const VT340: [[u8; 3]; 16] = [
    [0, 0, 0],
    [20, 20, 80],
    [80, 13, 13],
    [20, 80, 20],
    [80, 20, 80],
    [20, 80, 80],
    [80, 80, 20],
    [53, 53, 53],
    [26, 26, 26],
    [33, 33, 60],
    [60, 26, 26],
    [33, 60, 33],
    [60, 33, 60],
    [33, 60, 60],
    [60, 60, 33],
    [80, 80, 80],
];

#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
enum State {
    #[default]
    Ground,
    Escape,
    Header,
    Body,
    BodyEscape,
}

#[derive(Default)]
pub(super) struct Scanner {
    state: State,
    body: Vec<u8>,
    overflow: bool,
    limit: usize,
}

impl Scanner {
    pub(super) fn new(limit: usize) -> Self {
        Self {
            limit,
            ..Self::default()
        }
    }

    pub(super) fn feed(&mut self, bytes: &[u8]) -> Vec<(usize, Vec<u8>)> {
        let mut done = Vec::new();
        let mut index = 0;
        while index < bytes.len() {
            if self.state == State::Ground {
                // Only ESC leaves plain output.
                let Some(skip) = bytes[index..].iter().position(|&byte| byte == ESC) else {
                    break;
                };
                index += skip;
            }
            let byte = bytes[index];
            index += 1;
            if let Some(body) = self.step(byte) {
                done.push((index, body));
            }
        }
        done
    }

    fn step(&mut self, byte: u8) -> Option<Vec<u8>> {
        self.state = match (self.state, byte) {
            (State::Ground | State::Header, ESC) => State::Escape,
            (State::Ground, _) => State::Ground,
            (State::Escape, b'P') => State::Header,
            (State::Escape, ESC) => State::Escape,
            (State::Escape, _) => State::Ground,
            (State::Header, b'0'..=b'9' | b';') => State::Header,
            (State::Header, b'q') => self.open(),
            (State::Header, _) => State::Ground,
            (State::Body, ESC) => State::BodyEscape,
            (State::Body, 0x18 | 0x1a) => self.close(State::Ground),
            (State::Body, _) => self.keep(byte),
            (State::BodyEscape, b'\\') => return self.finish(),
            (State::BodyEscape, b'P') => self.close(State::Header),
            (State::BodyEscape, ESC) => self.close(State::Escape),
            (State::BodyEscape, _) => self.close(State::Ground),
        };
        None
    }

    fn open(&mut self) -> State {
        self.body.clear();
        self.overflow = false;
        State::Body
    }

    fn keep(&mut self, byte: u8) -> State {
        if self.body.len() < self.limit {
            self.body.push(byte);
        } else {
            self.overflow = true;
        }
        State::Body
    }

    fn close(&mut self, next: State) -> State {
        self.body = Vec::new();
        next
    }

    fn finish(&mut self) -> Option<Vec<u8>> {
        self.state = State::Ground;
        let body = std::mem::take(&mut self.body);
        (!self.overflow && !body.is_empty()).then_some(body)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Image {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
}

struct Walk {
    x: usize,
    y: usize,
    color: [u8; 3],
    palette: Vec<[u8; 3]>,
    raster: (usize, usize),
}

impl Walk {
    fn new() -> Self {
        let mut palette = vec![[0; 3]; REGISTERS];
        for (slot, rgb) in palette.iter_mut().zip(VT340) {
            *slot = rgb.map(percent);
        }
        Self {
            x: 0,
            y: 0,
            color: palette[0],
            palette,
            raster: (0, 0),
        }
    }

    fn run(
        mut self,
        body: &[u8],
        mut paint: impl FnMut(usize, usize, u8, usize, [u8; 3]),
    ) -> (usize, usize) {
        let mut index = 0;
        while index < body.len() {
            let byte = body[index];
            index += 1;
            match byte {
                b'"' => {
                    let params = numbers(body, &mut index);
                    self.raster = (param(&params, 2), param(&params, 3));
                }
                b'#' => self.color(&numbers(body, &mut index)),
                b'!' => {
                    let count = param(&numbers(body, &mut index), 0).max(1);
                    if let Some(&bits) = body.get(index).filter(|b| (0x3f..=0x7e).contains(*b)) {
                        index += 1;
                        paint(self.x, self.y, bits - 0x3f, count, self.color);
                        self.x = self.x.saturating_add(count);
                    }
                }
                b'$' => self.x = 0,
                b'-' => (self.x, self.y) = (0, self.y.saturating_add(6)),
                0x3f..=0x7e => {
                    paint(self.x, self.y, byte - 0x3f, 1, self.color);
                    self.x = self.x.saturating_add(1);
                }
                _ => {}
            }
        }
        self.raster
    }

    fn color(&mut self, params: &[usize]) {
        let Some(&register) = params.first() else {
            return;
        };
        let slot = register % REGISTERS;
        if params.len() >= 5 {
            let (a, b, c) = (params[2], params[3], params[4]);
            self.palette[slot] = match params[1] {
                1 => hls(a, b, c),
                _ => [a, b, c].map(|v| percent(v.min(100) as u8)),
            };
        }
        self.color = self.palette[slot];
    }
}

fn numbers(body: &[u8], index: &mut usize) -> Vec<usize> {
    let mut out = vec![0usize];
    while let Some(&byte) = body.get(*index) {
        match byte {
            b'0'..=b'9' => {
                if let Some(last) = out.last_mut() {
                    *last = last
                        .saturating_mul(10)
                        .saturating_add(usize::from(byte - b'0'));
                }
            }
            b';' if out.len() < 16 => out.push(0),
            b';' => {}
            _ => break,
        }
        *index += 1;
    }
    out
}

fn param(params: &[usize], at: usize) -> usize {
    params.get(at).copied().unwrap_or(0)
}

fn percent(value: u8) -> u8 {
    ((u16::from(value.min(100)) * 255 + 50) / 100) as u8
}

fn hls(hue: usize, lightness: usize, saturation: usize) -> [u8; 3] {
    let hue = ((hue + 240) % 360) as f32 / 360.;
    let (l, s) = (
        lightness.min(100) as f32 / 100.,
        saturation.min(100) as f32 / 100.,
    );
    let q = if l < 0.5 { l * (1. + s) } else { l + s - l * s };
    let p = 2. * l - q;
    let channel = |t: f32| {
        let t = t.rem_euclid(1.);
        let v = match t {
            t if t < 1. / 6. => p + (q - p) * 6. * t,
            t if t < 0.5 => q,
            t if t < 2. / 3. => p + (q - p) * (2. / 3. - t) * 6.,
            _ => p,
        };
        (v * 255.).round() as u8
    };
    [channel(hue + 1. / 3.), channel(hue), channel(hue - 1. / 3.)]
}

pub(super) fn decode(body: &[u8]) -> Option<Image> {
    let (mut width, mut height) = (0usize, 0usize);
    let raster = Walk::new().run(body, |x, y, bits, count, _| {
        if bits != 0 && x < MAX_SIDE {
            width = width.max(x.saturating_add(count).min(MAX_SIDE));
            height = height.max(y.saturating_add(8 - bits.leading_zeros() as usize));
        }
    });
    let width = width.max(raster.0).min(MAX_SIDE);
    let height = height.max(raster.1).min(MAX_SIDE);
    if width == 0 || height == 0 || width * height > MAX_PIXELS {
        return None;
    }
    let mut rgba = vec![0u8; width * height * 4];
    Walk::new().run(body, |x, y, bits, count, rgb| {
        for row in (0..6).filter(|row| bits & (1 << row) != 0) {
            let y = y + row;
            if y >= height {
                continue;
            }
            for x in x..x.saturating_add(count).min(width) {
                let at = (y * width + x) * 4;
                rgba[at..at + 4].copy_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
            }
        }
    });
    Some(Image {
        width,
        height,
        rgba,
    })
}

pub(super) fn kitty(image: &Image) -> Vec<u8> {
    let data = base64(&image.rgba);
    let chunks: Vec<&[u8]> = data.chunks(CHUNK).collect();
    let mut out = Vec::with_capacity(data.len() + chunks.len() * 16 + 64);
    for (index, chunk) in chunks.iter().enumerate() {
        let more = u8::from(index + 1 < chunks.len());
        out.extend_from_slice(b"\x1b_G");
        if index == 0 {
            out.extend_from_slice(
                format!("a=T,f=32,s={},v={},q=2,", image.width, image.height).as_bytes(),
            );
        }
        out.extend_from_slice(format!("m={more};").as_bytes());
        out.extend_from_slice(chunk);
        out.extend_from_slice(b"\x1b\\");
    }
    out
}

fn base64(bytes: &[u8]) -> Vec<u8> {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Vec::with_capacity(bytes.len().div_ceil(3) * 4);
    for group in bytes.chunks(3) {
        let n = group
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, &b)| n | u32::from(b) << (16 - 8 * i));
        for i in 0..4 {
            out.push(match i <= group.len() {
                true => ALPHABET[(n >> (18 - 6 * i) & 63) as usize],
                false => b'=',
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_the_standard_alphabet() {
        assert_eq!(base64(b"Man"), b"TWFu");
        assert_eq!(base64(b"Ma"), b"TWE=");
        assert_eq!(base64(b"M"), b"TQ==");
        assert_eq!(base64(b""), b"");
    }

    #[test]
    fn other_dcs_sequences_pass_by() {
        let mut scanner = Scanner::new(1024);
        assert!(scanner.feed(b"\x1bP$qm\x1b\\\x1bP+q544e\x1b\\").is_empty());
        assert_eq!(scanner.feed(b"\x1bPq~\x1b\\"), [(6, b"~".to_vec())]);
    }

    #[test]
    fn a_body_past_the_limit_is_dropped() {
        let mut scanner = Scanner::new(2);
        assert!(scanner.feed(b"\x1bPq~~~\x1b\\").is_empty());
        assert_eq!(scanner.feed(b"\x1bPq~\x1b\\").len(), 1);
    }

    #[test]
    fn hls_hue_starts_at_blue() {
        assert_eq!(hls(0, 50, 100), [0, 0, 255]);
        assert_eq!(hls(120, 50, 100), [255, 0, 0]);
        assert_eq!(hls(240, 50, 100), [0, 255, 0]);
    }

    #[test]
    fn huge_repeats_stay_bounded() {
        let image = decode(b"!999999999~").expect("image");
        assert_eq!((image.width, image.height), (MAX_SIDE, 6));
    }
}
