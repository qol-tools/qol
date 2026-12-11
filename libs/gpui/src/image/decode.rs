use std::ffi::OsStr;
use std::path::Path;
use std::sync::Arc;

use ::image::metadata::Orientation;
use ::image::{DynamicImage, ImageDecoder, ImageReader};
use anyhow::{anyhow, Context, Result};
use gpui::RenderImage;
use qol_image_scale::{downscale_bgra, PixelSize};

pub const MAX_DECODE_EDGE: u32 = 8192;

pub const VIEWABLE_EXTENSIONS: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "webp", "bmp", "tif", "tiff", "ico", "tga", "qoi",
];

const BYTES_PER_PIXEL: usize = 4;
const ALPHA: usize = 3;

#[derive(Clone)]
pub struct DecodedImage {
    pub image: Arc<RenderImage>,
    pub width: u32,
    pub height: u32,
    pub source_width: u32,
    pub source_height: u32,
    pub see_through: bool,
}

pub fn is_viewable(path: &Path) -> bool {
    path.extension()
        .and_then(OsStr::to_str)
        .is_some_and(|extension| {
            VIEWABLE_EXTENSIONS
                .iter()
                .any(|viewable| viewable.eq_ignore_ascii_case(extension))
        })
}

pub fn decode_file(path: &Path, max_edge: Option<u32>) -> Result<DecodedImage> {
    let reader = ImageReader::open(path)
        .with_context(|| format!("open {}", path.display()))?
        .with_guessed_format()
        .with_context(|| format!("read {}", path.display()))?;
    let mut decoder = reader
        .into_decoder()
        .with_context(|| format!("decode {}", path.display()))?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut decoded = DynamicImage::from_decoder(decoder)
        .with_context(|| format!("decode {}", path.display()))?;
    decoded.apply_orientation(orientation);
    let has_alpha = decoded.color().has_alpha();
    let source = PixelSize::new(decoded.width(), decoded.height());
    let mut pixels = decoded.into_rgba8().into_raw();
    let see_through = has_alpha && pixels_have_alpha(&pixels);
    swap_red_blue(&mut pixels);
    let target = fitted_size(source, max_edge);
    let (pixels, size) = if target == source {
        (pixels, source)
    } else {
        let scaled = downscale_bgra(&pixels, source, target)
            .ok_or_else(|| anyhow!("downscale {} to {target:?}", path.display()))?;
        (scaled, target)
    };
    let image = super::render_image(pixels, size.width, size.height)
        .ok_or_else(|| anyhow!("pixel buffer of {} does not match its size", path.display()))?;
    Ok(DecodedImage {
        image,
        width: size.width,
        height: size.height,
        source_width: source.width,
        source_height: source.height,
        see_through,
    })
}

fn pixels_have_alpha(pixels: &[u8]) -> bool {
    pixels
        .as_chunks::<BYTES_PER_PIXEL>()
        .0
        .iter()
        .any(|pixel| pixel[ALPHA] < u8::MAX)
}

fn swap_red_blue(pixels: &mut [u8]) {
    for pixel in pixels.as_chunks_mut::<BYTES_PER_PIXEL>().0 {
        pixel.swap(0, 2);
    }
}

fn fitted_size(source: PixelSize, max_edge: Option<u32>) -> PixelSize {
    let Some(max_edge) = max_edge.filter(|edge| *edge > 0) else {
        return source;
    };
    let longest = source.width.max(source.height);
    if longest <= max_edge {
        return source;
    }
    let scaled = |edge: u32| -> u32 {
        let value =
            (u64::from(edge) * u64::from(max_edge) + u64::from(longest) / 2) / u64::from(longest);
        u32::try_from(value).unwrap_or(max_edge).max(1)
    };
    PixelSize::new(scaled(source.width), scaled(source.height))
}

#[cfg(test)]
mod tests {
    use super::{decode_file, fitted_size, is_viewable, MAX_DECODE_EDGE, VIEWABLE_EXTENSIONS};
    use ::image::codecs::jpeg::JpegEncoder;
    use ::image::{ExtendedColorType, ImageEncoder, Rgb, RgbImage, Rgba, RgbaImage};
    use qol_image_scale::PixelSize;
    use std::path::Path;

    #[test]
    fn is_viewable_matches_the_listed_extensions_ignoring_case() {
        let cases = [
            ("a.png", true),
            ("a.PNG", true),
            ("dir/photo.JpG", true),
            ("a.jpeg", true),
            ("a.gif", true),
            ("a.webp", true),
            ("a.bmp", true),
            ("a.tif", true),
            ("a.TIFF", true),
            ("a.ico", true),
            ("a.tga", true),
            ("a.qoi", true),
            ("a.svg", false),
            ("a.avif", false),
            ("a.heic", false),
            ("a.txt", false),
            ("png", false),
            ("a.png.txt", false),
            ("", false),
            (".png", false),
        ];
        for (path, expected) in cases {
            assert_eq!(is_viewable(Path::new(path)), expected, "{path}");
        }
        for extension in VIEWABLE_EXTENSIONS {
            assert!(
                is_viewable(Path::new(&format!("x.{extension}"))),
                "{extension}"
            );
        }
    }

    #[test]
    fn fitted_size_keeps_the_aspect_ratio_and_the_long_edge() {
        let cases = [
            ((400, 200), Some(100), (100, 50)),
            ((200, 400), Some(100), (50, 100)),
            ((300, 300), Some(100), (100, 100)),
            ((400, 200), Some(400), (400, 200)),
            ((400, 200), Some(500), (400, 200)),
            ((400, 200), None, (400, 200)),
            ((400, 200), Some(0), (400, 200)),
            ((10000, 1), Some(100), (100, 1)),
            ((9000, 6000), Some(MAX_DECODE_EDGE), (8192, 5461)),
        ];
        for ((width, height), max_edge, (expected_width, expected_height)) in cases {
            assert_eq!(
                fitted_size(PixelSize::new(width, height), max_edge),
                PixelSize::new(expected_width, expected_height),
                "{width}x{height} cap {max_edge:?}"
            );
        }
    }

    #[test]
    fn decode_reads_size_and_reports_opaque_rgb() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("opaque.png");
        RgbImage::from_pixel(3, 2, Rgb([10, 20, 30]))
            .save(&path)
            .expect("write png");
        let decoded = decode_file(&path, None).expect("decode");
        assert_eq!((decoded.width, decoded.height), (3, 2));
        assert_eq!((decoded.source_width, decoded.source_height), (3, 2));
        assert!(!decoded.see_through);
        let bytes = decoded.image.as_bytes(0).expect("frame");
        assert_eq!(&bytes[..4], &[30, 20, 10, 255]);
    }

    #[test]
    fn decode_reports_see_through_only_when_a_pixel_is_not_opaque() {
        let dir = tempfile::tempdir().expect("tempdir");
        let solid = dir.path().join("solid.png");
        RgbaImage::from_pixel(4, 4, Rgba([1, 2, 3, 255]))
            .save(&solid)
            .expect("write png");
        assert!(!decode_file(&solid, None).expect("decode").see_through);

        let holed = dir.path().join("holed.png");
        let mut image = RgbaImage::from_pixel(4, 4, Rgba([1, 2, 3, 255]));
        image.put_pixel(2, 1, Rgba([9, 9, 9, 100]));
        image.save(&holed).expect("write png");
        let decoded = decode_file(&holed, None).expect("decode");
        assert!(decoded.see_through);
        assert_eq!((decoded.width, decoded.height), (4, 4));
        let bytes = decoded.image.as_bytes(0).expect("frame");
        let index = (4 + 2) * 4;
        assert_eq!(&bytes[index..index + 4], &[9, 9, 9, 100]);
    }

    #[test]
    fn decode_caps_the_long_edge_and_keeps_the_source_size() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("wide.png");
        RgbaImage::from_pixel(400, 200, Rgba([200, 100, 50, 255]))
            .save(&path)
            .expect("write png");
        let decoded = decode_file(&path, Some(100)).expect("decode");
        assert_eq!((decoded.width, decoded.height), (100, 50));
        assert_eq!((decoded.source_width, decoded.source_height), (400, 200));
        let bytes = decoded.image.as_bytes(0).expect("frame");
        assert_eq!(bytes.len(), 100 * 50 * 4);
        assert!(bytes
            .as_chunks::<4>()
            .0
            .iter()
            .all(|pixel| pixel[0].abs_diff(50) <= 1
                && pixel[1].abs_diff(100) <= 1
                && pixel[2].abs_diff(200) <= 1
                && pixel[3] == 255));

        let uncapped = decode_file(&path, Some(400)).expect("decode");
        assert_eq!((uncapped.width, uncapped.height), (400, 200));
    }

    #[test]
    fn decode_applies_exif_orientation() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("rotated.jpg");
        let mut exif = Vec::new();
        exif.extend_from_slice(&[0x49, 0x49, 42, 0, 8, 0, 0, 0]);
        exif.extend_from_slice(&1u16.to_le_bytes());
        exif.extend_from_slice(&0x0112u16.to_le_bytes());
        exif.extend_from_slice(&3u16.to_le_bytes());
        exif.extend_from_slice(&1u32.to_le_bytes());
        exif.extend_from_slice(&6u16.to_le_bytes());
        exif.extend_from_slice(&0u16.to_le_bytes());
        exif.extend_from_slice(&0u32.to_le_bytes());
        let mut bytes = Vec::new();
        let mut encoder = JpegEncoder::new(&mut bytes);
        encoder.set_exif_metadata(exif).expect("exif");
        encoder
            .write_image(&[128u8; 4 * 2 * 3], 4, 2, ExtendedColorType::Rgb8)
            .expect("encode jpeg");
        std::fs::write(&path, &bytes).expect("write jpeg");
        let decoded = decode_file(&path, None).expect("decode");
        assert_eq!((decoded.source_width, decoded.source_height), (2, 4));
        assert_eq!((decoded.width, decoded.height), (2, 4));
    }

    #[test]
    fn decode_refuses_files_that_are_not_images() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("note.png");
        std::fs::write(&path, b"not an image").expect("write");
        assert!(decode_file(&path, None).is_err());
        assert!(decode_file(&dir.path().join("missing.png"), None).is_err());
    }
}
