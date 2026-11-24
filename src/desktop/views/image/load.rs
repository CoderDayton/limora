//! Reading an image file: its pixels as GPUI holds them, and what to tell
//! the user about it.
use crate::desktop::terminal::images::render_image;
use gpui::RenderImage;
use image::{ColorType, ImageDecoder, ImageFormat, ImageReader};
use std::{io::Cursor, path::Path, sync::Arc, time::SystemTime};

/// Extensions shown in the image viewer rather than the text editor.
const EXTENSIONS: [&str; 14] = [
    "png", "jpg", "jpeg", "jpe", "gif", "webp", "bmp", "ico", "tif", "tiff", "qoi", "tga", "dds",
    "svg",
];
/// The largest file read, and the most pixels decoded: a decoded image takes
/// four bytes a pixel.
const MAX_BYTES: u64 = 512 * 1024 * 1024;
const MAX_PIXELS: u64 = 150_000_000;
const SVG_SIDE: f32 = 2048.;
const SVG_PIXELS: f32 = 16_000_000.;

/// Whether `path` names an image this viewer opens.
pub(crate) fn is_image(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            EXTENSIONS
                .iter()
                .any(|known| known.eq_ignore_ascii_case(extension))
        })
}

pub(super) struct Loaded {
    pub render: Arc<RenderImage>,
    pub width: u32,
    pub height: u32,
    pub format: String,
    /// Channels and depth, such as `RGBA · 8-bit`.
    pub colour: String,
    pub alpha: bool,
    pub vector: Option<(u32, u32)>,
    pub bytes: u64,
    pub modified: Option<SystemTime>,
    /// The file as it is, for the clipboard; `None` for a format the
    /// clipboard has no name for.
    pub encoded: Option<Arc<gpui::Image>>,
}

impl Loaded {
    pub(super) fn shown(&self) -> (f32, f32) {
        let (width, height) = self.vector.unwrap_or((self.width, self.height));
        (width as f32, height as f32)
    }

    pub(super) fn sharp_zoom(&self) -> f32 {
        self.vector
            .map_or(1., |(width, _)| self.width as f32 / width.max(1) as f32)
    }

    pub(super) fn drawn_pixel(&self, x: u32, y: u32) -> (u32, u32) {
        let Some((width, height)) = self.vector else {
            return (x, y);
        };
        let at = |at: u32, own: u32, drawn: u32| {
            let middle = (2 * u64::from(at) + 1) * u64::from(drawn) / (2 * u64::from(own.max(1)));
            (middle as u32).min(drawn.saturating_sub(1))
        };
        (at(x, width, self.width), at(y, height, self.height))
    }
}

pub(super) fn load(path: &Path) -> Result<Loaded, String> {
    let meta = std::fs::metadata(path).map_err(|error| error.to_string())?;
    if meta.len() > MAX_BYTES {
        return Err(format!(
            "{} is too large to open here",
            size_text(meta.len())
        ));
    }
    let bytes = std::fs::read(path).map_err(|error| error.to_string())?;
    if is_svg(path) {
        return load_svg(&bytes, &meta);
    }
    let reader = ImageReader::new(Cursor::new(&bytes))
        .with_guessed_format()
        .map_err(|error| error.to_string())?;
    let format = reader.format();
    let mut decoder = reader
        .into_decoder()
        .map_err(|error| format!("Not a readable image: {error}"))?;
    let (width, height) = decoder.dimensions();
    if u64::from(width) * u64::from(height) > MAX_PIXELS {
        return Err(format!(
            "{width} × {height} pixels is too large to open here"
        ));
    }
    let color = decoder.color_type();
    // Phone photos are stored sideways with a note to turn them.
    let orientation = decoder.orientation().ok();
    let mut decoded =
        image::DynamicImage::from_decoder(decoder).map_err(|error| error.to_string())?;
    if let Some(orientation) = orientation {
        decoded.apply_orientation(orientation);
    }
    let (width, height) = (decoded.width(), decoded.height());
    let render = render_image(width, height, decoded.to_rgba8().as_raw())
        .ok_or("The image could not be prepared")?;
    Ok(Loaded {
        render: Arc::new(render),
        width,
        height,
        format: format.map_or_else(|| "Image".into(), format_name),
        colour: colour_text(color),
        alpha: color.has_alpha(),
        vector: None,
        bytes: meta.len(),
        modified: meta.modified().ok(),
        encoded: format
            .and_then(clipboard_format)
            .map(|format| Arc::new(gpui::Image::from_bytes(format, bytes))),
    })
}

pub(crate) fn is_svg(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("svg"))
}

fn fonts() -> Arc<resvg::usvg::fontdb::Database> {
    static FONTS: std::sync::LazyLock<Arc<resvg::usvg::fontdb::Database>> =
        std::sync::LazyLock::new(|| {
            let mut fonts = resvg::usvg::fontdb::Database::new();
            fonts.load_system_fonts();
            Arc::new(fonts)
        });
    FONTS.clone()
}

fn load_svg(bytes: &[u8], meta: &std::fs::Metadata) -> Result<Loaded, String> {
    let options = resvg::usvg::Options {
        fontdb: fonts(),
        ..Default::default()
    };
    let tree = resvg::usvg::Tree::from_data(bytes, &options)
        .map_err(|error| format!("Not a readable SVG: {error}"))?;
    let own = tree.size();
    let longest = own.width().max(own.height());
    let mut scale = (SVG_SIDE / longest).max(1.);
    let area = own.width() * own.height() * scale * scale;
    if area > SVG_PIXELS {
        scale *= (SVG_PIXELS / area).sqrt();
    }
    let width = (own.width() * scale).round().max(1.) as u32;
    let height = (own.height() * scale).round().max(1.) as u32;
    let mut pixmap =
        resvg::tiny_skia::Pixmap::new(width, height).ok_or("The SVG could not be drawn")?;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(
            width as f32 / own.width(),
            height as f32 / own.height(),
        ),
        &mut pixmap.as_mut(),
    );
    let rgba: Vec<u8> = pixmap
        .pixels()
        .iter()
        .flat_map(|pixel| {
            let color = pixel.demultiply();
            [color.red(), color.green(), color.blue(), color.alpha()]
        })
        .collect();
    let render = render_image(width, height, &rgba).ok_or("The image could not be prepared")?;
    Ok(Loaded {
        render: Arc::new(render),
        width,
        height,
        format: "SVG".into(),
        colour: "Vector".into(),
        alpha: true,
        vector: Some((own.width().round() as u32, own.height().round() as u32)),
        bytes: meta.len(),
        modified: meta.modified().ok(),
        encoded: Some(Arc::new(gpui::Image::from_bytes(
            gpui::ImageFormat::Svg,
            bytes.to_vec(),
        ))),
    })
}

fn format_name(format: ImageFormat) -> String {
    match format {
        ImageFormat::Jpeg => "JPEG".into(),
        ImageFormat::WebP => "WebP".into(),
        other => format!("{other:?}").to_uppercase(),
    }
}

fn clipboard_format(format: ImageFormat) -> Option<gpui::ImageFormat> {
    Some(match format {
        ImageFormat::Png => gpui::ImageFormat::Png,
        ImageFormat::Jpeg => gpui::ImageFormat::Jpeg,
        ImageFormat::WebP => gpui::ImageFormat::Webp,
        ImageFormat::Gif => gpui::ImageFormat::Gif,
        ImageFormat::Bmp => gpui::ImageFormat::Bmp,
        ImageFormat::Tiff => gpui::ImageFormat::Tiff,
        _ => return None,
    })
}

/// Channels and bits per channel, such as `RGBA · 8-bit`.
fn colour_text(color: ColorType) -> String {
    let channels = color.channel_count();
    let name = match (color.has_color(), color.has_alpha()) {
        (true, true) => "RGBA",
        (true, false) => "RGB",
        (false, true) => "Grey + alpha",
        (false, false) => "Grey",
    };
    let bits = u32::from(color.bits_per_pixel()) / u32::from(channels);
    let float = matches!(color, ColorType::Rgb32F | ColorType::Rgba32F);
    format!("{name} · {bits}-bit{}", if float { " float" } else { "" })
}

/// `2.3 MB`, `640 KB`, `12 B`.
pub(super) fn size_text(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024. && unit < UNITS.len() - 1 {
        value /= 1024.;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// `16:9` when the sides reduce to small numbers.
pub(super) fn ratio_text(width: u32, height: u32) -> Option<String> {
    let divisor = gcd(width, height).max(1);
    let (wide, tall) = (width / divisor, height / divisor);
    (wide <= 32 && tall <= 32 && (wide, tall) != (1, 1)).then(|| format!("{wide}:{tall}"))
}

fn gcd(a: u32, b: u32) -> u32 {
    if b == 0 { a } else { gcd(b, a % b) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn images_are_told_by_extension_in_any_case() {
        assert!(is_image(Path::new("/a/photo.JPG")));
        assert!(is_image(Path::new("icon.png")));
        assert!(!is_image(Path::new("notes.txt")));
        assert!(is_image(Path::new("logo.svg")));
        assert!(is_image(Path::new("/a/logo.SVG")));
        assert!(!is_image(Path::new("png")));
    }

    #[test]
    fn sizes_and_ratios_read_naturally() {
        assert_eq!(size_text(12), "12 B");
        assert_eq!(size_text(2_400_000), "2.3 MB");
        assert_eq!(ratio_text(1920, 1080).as_deref(), Some("16:9"));
        assert_eq!(ratio_text(512, 512), None);
        assert_eq!(ratio_text(1001, 997), None);
    }

    #[test]
    fn a_png_loads_with_its_size_format_and_alpha() {
        let dir: PathBuf =
            std::env::temp_dir().join(format!("limora-image-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("two.png");
        let mut buffer = image::RgbaImage::new(2, 1);
        buffer.put_pixel(0, 0, image::Rgba([255, 0, 0, 255]));
        buffer.put_pixel(1, 0, image::Rgba([0, 0, 255, 128]));
        buffer.save(&path).unwrap();
        let loaded = load(&path).unwrap();
        assert_eq!((loaded.width, loaded.height), (2, 1));
        assert_eq!(loaded.format, "PNG");
        assert_eq!(loaded.colour, "RGBA · 8-bit");
        assert!(loaded.alpha && loaded.encoded.is_some());
        // GPUI holds BGRA: the first pixel is red.
        assert_eq!(&loaded.render.as_bytes(0).unwrap()[..4], &[0, 0, 255, 255]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_svg_is_drawn_sharp_and_keeps_its_own_size() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("mark.svg");
        std::fs::write(
            &path,
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="12"><rect width="12" height="12" fill="#ff0000"/></svg>"##,
        )?;
        let loaded = load(&path).map_err(anyhow::Error::msg)?;
        assert_eq!(loaded.format, "SVG");
        assert_eq!(loaded.vector, Some((24, 12)));
        assert_eq!((loaded.width, loaded.height), (2048, 1024));
        assert_eq!(loaded.shown(), (24., 12.));
        assert!((loaded.sharp_zoom() - 2048. / 24.).abs() < 1e-3);
        assert_eq!(loaded.drawn_pixel(0, 0), (42, 42));
        assert_eq!(loaded.drawn_pixel(23, 11), (2005, 981));
        assert!(loaded.alpha);
        let bytes = loaded
            .render
            .as_bytes(0)
            .ok_or(anyhow::anyhow!("no pixels"))?;
        assert_eq!(&bytes[..4], &[0, 0, 255, 255], "left half red, as BGRA");
        let right = (loaded.width as usize - 1) * 4;
        assert_eq!(bytes[right + 3], 0, "right half clear");
        Ok(())
    }

    #[test]
    fn a_broken_svg_says_so() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("broken.svg");
        std::fs::write(&path, "<svg")?;
        assert!(load(&path).is_err());
        Ok(())
    }

    #[test]
    fn a_file_that_is_not_an_image_says_so() {
        let dir: PathBuf =
            std::env::temp_dir().join(format!("limora-notimage-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("fake.png");
        std::fs::write(&path, b"not a picture").unwrap();
        assert!(load(&path).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
