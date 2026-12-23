use std::io::Cursor;
use std::path::Path;

use anyhow::{Context as _, Result};
use cosmic_text::{Attrs, Buffer, Color, Family, FontSystem, Metrics, Shaping, SwashCache, Weight};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct NormalizedPoint {
    pub(crate) x: f32,
    pub(crate) y: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PenStroke {
    pub(crate) color: u32,
    pub(crate) width: f32,
    pub(crate) points: Vec<NormalizedPoint>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LineAnnotation {
    pub(crate) color: u32,
    pub(crate) width: f32,
    pub(crate) start: NormalizedPoint,
    pub(crate) end: NormalizedPoint,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TextAnnotation {
    pub(crate) color: u32,
    pub(crate) size: f32,
    pub(crate) origin: NormalizedPoint,
    pub(crate) text: String,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Annotation {
    Pen(PenStroke),
    Line(LineAnnotation),
    Text(TextAnnotation),
}

impl Annotation {
    pub(crate) fn is_valid(&self) -> bool {
        match self {
            Self::Pen(stroke) => !stroke.points.is_empty(),
            Self::Line(line) => line.start != line.end,
            Self::Text(text) => !text.text.trim().is_empty(),
        }
    }
}

pub(crate) fn save_annotations(
    path: &Path,
    annotations: &[Annotation],
    font_faces: &[&[u8]],
) -> Result<()> {
    let mut image = image::open(path)
        .with_context(|| format!("failed to load screenshot: {}", path.display()))?
        .to_rgba8();
    apply_annotations(&mut image, annotations, font_faces);
    let mut encoded = Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(image)
        .write_to(&mut encoded, image::ImageFormat::Png)
        .context("failed to encode edited screenshot")?;
    qol_fs::atomic_write(path, encoded.get_ref())
        .with_context(|| format!("failed to save edited screenshot: {}", path.display()))
}

fn apply_annotations(
    image: &mut image::RgbaImage,
    annotations: &[Annotation],
    font_faces: &[&[u8]],
) {
    let width = image.width() as f32;
    let height = image.height() as f32;
    let extent = width.min(height);
    let mut rasterizer: Option<TextRasterizer> = None;
    for annotation in annotations {
        match annotation {
            Annotation::Pen(stroke) => apply_pen(image, stroke, width, height, extent),
            Annotation::Line(line) => apply_line(image, line, width, height, extent),
            Annotation::Text(text) => {
                let rasterizer =
                    rasterizer.get_or_insert_with(|| TextRasterizer::new(annotations, font_faces));
                rasterizer.draw(image, text);
            }
        }
    }
}

fn apply_pen(
    image: &mut image::RgbaImage,
    stroke: &PenStroke,
    width: f32,
    height: f32,
    extent: f32,
) {
    let Some(first) = stroke.points.first().copied() else {
        return;
    };
    let radius = (stroke.width * extent / 2.0).max(0.5);
    let color = opaque(stroke.color);
    let first = pixel_point(first, width, height);
    draw_disc(image, first, radius, color);
    for points in stroke.points.windows(2) {
        draw_segment(
            image,
            pixel_point(points[0], width, height),
            pixel_point(points[1], width, height),
            radius,
            color,
        );
    }
}

fn apply_line(
    image: &mut image::RgbaImage,
    line: &LineAnnotation,
    width: f32,
    height: f32,
    extent: f32,
) {
    let start = pixel_point(line.start, width, height);
    let end = pixel_point(line.end, width, height);
    let radius = (line.width * extent / 2.0).max(0.5);
    let color = channels(line.color);
    let min_x = (start.0.min(end.0) - radius - 0.5).floor().max(0.0) as u32;
    let min_y = (start.1.min(end.1) - radius - 0.5).floor().max(0.0) as u32;
    let max_x = (start.0.max(end.0) + radius + 0.5)
        .ceil()
        .min(image.width().saturating_sub(1) as f32) as u32;
    let max_y = (start.1.max(end.1) + radius + 0.5)
        .ceil()
        .min(image.height().saturating_sub(1) as f32) as u32;
    for y in min_y..=max_y {
        for x in min_x..=max_x {
            let distance = distance_to_segment((x as f32 + 0.5, y as f32 + 0.5), start, end);
            let coverage = (0.5 + radius - distance).clamp(0.0, 1.0);
            blend_over(image, x, y, color, coverage);
        }
    }
}

pub(crate) fn distance_to_segment(point: (f32, f32), start: (f32, f32), end: (f32, f32)) -> f32 {
    let dx = end.0 - start.0;
    let dy = end.1 - start.1;
    let length_squared = dx * dx + dy * dy;
    let progress = if length_squared > 0.0 {
        (((point.0 - start.0) * dx + (point.1 - start.1) * dy) / length_squared).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let closest_x = start.0 + dx * progress;
    let closest_y = start.1 + dy * progress;
    (point.0 - closest_x).hypot(point.1 - closest_y)
}

fn blend_over(image: &mut image::RgbaImage, x: u32, y: u32, color: [u8; 3], coverage: f32) {
    let coverage = coverage.clamp(0.0, 1.0);
    if coverage <= 0.0 {
        return;
    }
    if coverage >= 1.0 {
        image.put_pixel(x, y, image::Rgba([color[0], color[1], color[2], 255]));
        return;
    }
    let destination = *image.get_pixel(x, y);
    let destination_alpha = f32::from(destination[3]) / 255.0;
    let alpha = coverage + destination_alpha * (1.0 - coverage);
    let channel = |source: u8, target: u8| {
        let value = (f32::from(source) * coverage
            + f32::from(target) * destination_alpha * (1.0 - coverage))
            / alpha;
        value.round().clamp(0.0, 255.0) as u8
    };
    image.put_pixel(
        x,
        y,
        image::Rgba([
            channel(color[0], destination[0]),
            channel(color[1], destination[1]),
            channel(color[2], destination[2]),
            (alpha * 255.0).round().clamp(0.0, 255.0) as u8,
        ]),
    );
}

fn channels(color: u32) -> [u8; 3] {
    [
        ((color >> 16) & 0xff) as u8,
        ((color >> 8) & 0xff) as u8,
        (color & 0xff) as u8,
    ]
}

fn opaque(color: u32) -> image::Rgba<u8> {
    let [red, green, blue] = channels(color);
    image::Rgba([red, green, blue, 255])
}

struct TextRasterizer {
    font_system: FontSystem,
    swash: SwashCache,
}

impl TextRasterizer {
    fn new(annotations: &[Annotation], font_faces: &[&[u8]]) -> Self {
        let font_system = if faces_cover_annotations(annotations, font_faces) {
            let mut db = cosmic_text::fontdb::Database::new();
            for face in font_faces {
                db.load_font_data((*face).to_vec());
            }
            FontSystem::new_with_locale_and_db("en-US".to_owned(), db)
        } else {
            let mut font_system = FontSystem::new();
            for face in font_faces {
                font_system.db_mut().load_font_data((*face).to_vec());
            }
            font_system
        };
        Self {
            font_system,
            swash: SwashCache::new(),
        }
    }

    fn draw(&mut self, image: &mut image::RgbaImage, text: &TextAnnotation) {
        let width = image.width() as f32;
        let height = image.height() as f32;
        let font_size = (text.size * width.min(height)).max(1.0);
        let metrics = Metrics::new(font_size, font_size * qol_theme::text::LINE_TEXT);
        let mut buffer = Buffer::new(&mut self.font_system, metrics);
        buffer.set_size(&mut self.font_system, None, None);
        let attrs = Attrs::new()
            .family(Family::Name(qol_theme::font_ui()))
            .weight(Weight::NORMAL);
        buffer.set_text(&mut self.font_system, &text.text, &attrs, Shaping::Advanced);
        buffer.shape_until_scroll(&mut self.font_system, false);
        let origin_x = (text.origin.x * (width - 1.0)) as i32;
        let origin_y = (text.origin.y * (height - 1.0)) as i32;
        let [red, green, blue] = channels(text.color);
        let image_width = image.width();
        let image_height = image.height();
        buffer.draw(
            &mut self.font_system,
            &mut self.swash,
            Color::rgb(red, green, blue),
            |x, y, width, height, color| {
                let [red, green, blue, alpha] = color.as_rgba();
                if alpha == 0 {
                    return;
                }
                for dy in 0..height {
                    for dx in 0..width {
                        let pixel_x = origin_x + x + dx as i32;
                        let pixel_y = origin_y + y + dy as i32;
                        if pixel_x < 0 || pixel_y < 0 {
                            continue;
                        }
                        let pixel_x = pixel_x as u32;
                        let pixel_y = pixel_y as u32;
                        if pixel_x >= image_width || pixel_y >= image_height {
                            continue;
                        }
                        if alpha == 255 {
                            image.put_pixel(pixel_x, pixel_y, image::Rgba([red, green, blue, 255]));
                        } else {
                            blend_over(
                                image,
                                pixel_x,
                                pixel_y,
                                [red, green, blue],
                                f32::from(alpha) / 255.0,
                            );
                        }
                    }
                }
            },
        );
    }
}

fn faces_cover_annotations(annotations: &[Annotation], font_faces: &[&[u8]]) -> bool {
    let faces: Vec<_> = font_faces
        .iter()
        .copied()
        .filter_map(|face| cosmic_text::ttf_parser::Face::parse(face, 0).ok())
        .collect();
    annotations.iter().all(|annotation| match annotation {
        Annotation::Text(text) => text.text.chars().all(|ch| {
            ch.is_whitespace() || faces.iter().any(|face| face.glyph_index(ch).is_some())
        }),
        Annotation::Pen(_) | Annotation::Line(_) => true,
    })
}

fn pixel_point(point: NormalizedPoint, width: f32, height: f32) -> (f32, f32) {
    (point.x * (width - 1.0), point.y * (height - 1.0))
}

fn draw_segment(
    image: &mut image::RgbaImage,
    from: (f32, f32),
    to: (f32, f32),
    radius: f32,
    color: image::Rgba<u8>,
) {
    let dx = to.0 - from.0;
    let dy = to.1 - from.1;
    let steps = dx.hypot(dy).ceil().max(1.0) as u32;
    for step in 0..=steps {
        let progress = step as f32 / steps as f32;
        draw_disc(
            image,
            (from.0 + dx * progress, from.1 + dy * progress),
            radius,
            color,
        );
    }
}

fn draw_disc(
    image: &mut image::RgbaImage,
    center: (f32, f32),
    radius: f32,
    color: image::Rgba<u8>,
) {
    let min_x = (center.0 - radius).floor().max(0.0) as u32;
    let min_y = (center.1 - radius).floor().max(0.0) as u32;
    let max_x = (center.0 + radius)
        .ceil()
        .min(image.width().saturating_sub(1) as f32) as u32;
    let max_y = (center.1 + radius)
        .ceil()
        .min(image.height().saturating_sub(1) as f32) as u32;
    let radius_squared = radius * radius;
    for y in min_y..=max_y {
        for x in min_x..=max_x {
            let dx = x as f32 - center.0;
            let dy = y as f32 - center.1;
            if dx * dx + dy * dy <= radius_squared {
                image.put_pixel(x, y, color);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        apply_annotations, Annotation, LineAnnotation, NormalizedPoint, PenStroke, TextAnnotation,
    };
    use qol_gpui::fonts::FACES;

    #[test]
    fn raster_pen_paints_endpoints_and_preserves_other_pixels() {
        let mut image = image::RgbaImage::from_pixel(20, 20, image::Rgba([1, 2, 3, 255]));
        let annotations = [Annotation::Pen(PenStroke {
            color: 0xff0000,
            width: 0.1,
            points: vec![
                NormalizedPoint { x: 0.25, y: 0.25 },
                NormalizedPoint { x: 0.75, y: 0.75 },
            ],
        })];

        apply_annotations(&mut image, &annotations, &FACES);

        assert_eq!(*image.get_pixel(5, 5), image::Rgba([255, 0, 0, 255]));
        assert_eq!(*image.get_pixel(14, 14), image::Rgba([255, 0, 0, 255]));
        assert_eq!(*image.get_pixel(0, 19), image::Rgba([1, 2, 3, 255]));
    }

    #[test]
    fn raster_line_paints_endpoints_midpoint_and_preserves_other_pixels() {
        let mut image = image::RgbaImage::from_pixel(20, 20, image::Rgba([1, 2, 3, 255]));
        let annotations = [Annotation::Line(LineAnnotation {
            color: 0xff0000,
            width: 0.1,
            start: NormalizedPoint { x: 0.25, y: 0.25 },
            end: NormalizedPoint { x: 0.75, y: 0.75 },
        })];

        apply_annotations(&mut image, &annotations, &FACES);

        assert_eq!(*image.get_pixel(4, 4), image::Rgba([255, 0, 0, 255]));
        assert_eq!(*image.get_pixel(9, 9), image::Rgba([255, 0, 0, 255]));
        assert_eq!(*image.get_pixel(14, 14), image::Rgba([255, 0, 0, 255]));
        assert_eq!(*image.get_pixel(0, 19), image::Rgba([1, 2, 3, 255]));
    }

    #[test]
    fn annotation_validity_rejects_empty_text_and_zero_length_lines() {
        let point = NormalizedPoint { x: 0.5, y: 0.5 };
        let empty = Annotation::Text(TextAnnotation {
            color: 0xffffff,
            size: 0.1,
            origin: point,
            text: String::new(),
        });
        let spaces = Annotation::Text(TextAnnotation {
            color: 0xffffff,
            size: 0.1,
            origin: point,
            text: "   ".to_string(),
        });
        let line = Annotation::Line(LineAnnotation {
            color: 0xffffff,
            width: 0.1,
            start: point,
            end: point,
        });
        let dot = Annotation::Pen(PenStroke {
            color: 0xff0000,
            width: 0.1,
            points: vec![point],
        });

        assert!(!empty.is_valid());
        assert!(!spaces.is_valid());
        assert!(!line.is_valid());
        assert!(dot.is_valid());
    }

    #[test]
    fn raster_text_paints_pixels_and_preserves_far_corner() {
        let background = image::Rgba([1, 2, 3, 255]);
        let mut image = image::RgbaImage::from_pixel(80, 40, background);
        let annotations = [Annotation::Text(TextAnnotation {
            color: 0xffffff,
            size: 0.4,
            origin: NormalizedPoint { x: 0.1, y: 0.1 },
            text: "A".to_string(),
        })];

        apply_annotations(&mut image, &annotations, &FACES);

        let painted = (0..30).any(|y| (0..30).any(|x| *image.get_pixel(x, y) != background));
        assert!(painted);
        assert_eq!(*image.get_pixel(79, 39), background);
    }
}
