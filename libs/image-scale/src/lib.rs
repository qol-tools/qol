use image::imageops::{self, FilterType};
use image::{ImageBuffer, Rgba};

mod bgra;

pub use bgra::BgraImage;

const BYTES_PER_PIXEL: usize = 4;
const ALPHA: usize = 3;
const HEADROOM: f32 = 0.5;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PixelSize {
    pub width: u32,
    pub height: u32,
}

impl PixelSize {
    pub const fn new(width: u32, height: u32) -> Self {
        Self { width, height }
    }

    pub const fn is_empty(self) -> bool {
        self.width == 0 || self.height == 0
    }

    pub const fn pixels(self) -> u64 {
        self.width as u64 * self.height as u64
    }

    fn byte_len(self) -> Option<usize> {
        usize::try_from(self.pixels())
            .ok()?
            .checked_mul(BYTES_PER_PIXEL)
    }
}

pub fn target(source: PixelSize, drawn: PixelSize) -> Option<PixelSize> {
    if source.is_empty() || drawn.is_empty() {
        return None;
    }
    let shrinks = source.width > drawn.width || source.height > drawn.height;
    shrinks.then_some(drawn)
}

pub fn downscale_bgra(bytes: &[u8], source: PixelSize, target: PixelSize) -> Option<Vec<u8>> {
    if source.is_empty() || target.is_empty() || source.byte_len()? != bytes.len() {
        return None;
    }
    let premultiplied = bytes
        .as_chunks::<BYTES_PER_PIXEL>()
        .0
        .iter()
        .flat_map(premultiply)
        .collect();
    let source_image =
        ImageBuffer::<Rgba<f32>, Vec<f32>>::from_raw(source.width, source.height, premultiplied)?;
    let resized = imageops::resize(
        &source_image,
        target.width,
        target.height,
        FilterType::CatmullRom,
    );
    Some(
        resized
            .as_raw()
            .as_chunks::<BYTES_PER_PIXEL>()
            .0
            .iter()
            .flat_map(straighten)
            .collect(),
    )
}

fn premultiply(pixel: &[u8; BYTES_PER_PIXEL]) -> [f32; BYTES_PER_PIXEL] {
    let alpha = unit(pixel[ALPHA]) * HEADROOM;
    [
        unit(pixel[0]) * alpha,
        unit(pixel[1]) * alpha,
        unit(pixel[2]) * alpha,
        alpha,
    ]
}

fn straighten(pixel: &[f32; BYTES_PER_PIXEL]) -> [u8; BYTES_PER_PIXEL] {
    let alpha = pixel[ALPHA];
    let alpha_byte = byte(alpha / HEADROOM);
    if alpha_byte == 0 {
        return [0; BYTES_PER_PIXEL];
    }
    [
        byte(pixel[0] / alpha),
        byte(pixel[1] / alpha),
        byte(pixel[2] / alpha),
        alpha_byte,
    ]
}

fn unit(channel: u8) -> f32 {
    f32::from(channel) / 255.0
}

fn byte(value: f32) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0).round() as u8
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn size(width: u32, height: u32) -> PixelSize {
        PixelSize::new(width, height)
    }

    fn filled(source: PixelSize, pixel: [u8; 4]) -> Vec<u8> {
        pixel.repeat(source.pixels() as usize)
    }

    fn pixels(bytes: &[u8]) -> impl Iterator<Item = &[u8; BYTES_PER_PIXEL]> {
        bytes.as_chunks::<BYTES_PER_PIXEL>().0.iter()
    }

    fn near(actual: u8, expected: u8) -> bool {
        actual.abs_diff(expected) <= 1
    }

    #[test]
    fn target_shrinks_only_when_the_source_is_larger_on_an_axis() {
        let cases = [
            (size(64, 64), size(32, 32), Some(size(32, 32))),
            (size(64, 16), size(32, 32), Some(size(32, 32))),
            (size(16, 64), size(32, 32), Some(size(32, 32))),
            (size(33, 32), size(32, 32), Some(size(32, 32))),
            (size(512, 512), size(36, 36), Some(size(36, 36))),
            (size(32, 32), size(32, 32), None),
            (size(16, 16), size(32, 32), None),
            (size(16, 32), size(32, 32), None),
            (size(64, 64), size(0, 32), None),
            (size(64, 64), size(32, 0), None),
            (size(64, 64), size(0, 0), None),
            (size(0, 64), size(32, 32), None),
            (size(64, 0), size(32, 32), None),
        ];
        for (source, drawn, expected) in cases {
            assert_eq!(
                target(source, drawn),
                expected,
                "source {source:?} drawn {drawn:?}"
            );
        }
    }

    #[test]
    fn downscale_refuses_sizes_that_do_not_match_the_bytes() {
        let source = size(4, 4);
        let bytes = filled(source, [10, 20, 30, 255]);
        let cases = [
            (&bytes[..bytes.len() - 4], source, size(2, 2)),
            (&bytes[..], size(4, 3), size(2, 2)),
            (&bytes[..], size(0, 4), size(2, 2)),
            (&bytes[..], source, size(0, 2)),
            (&bytes[..], source, size(2, 0)),
        ];
        for (bytes, source, target) in cases {
            assert_eq!(
                downscale_bgra(bytes, source, target),
                None,
                "source {source:?} target {target:?} len {}",
                bytes.len()
            );
        }
    }

    #[test]
    fn downscale_blends_a_checkerboard_instead_of_aliasing_it() {
        let source = size(16, 16);
        let bytes: Vec<u8> = (0..source.pixels())
            .flat_map(|index| {
                let (x, y) = (index % 16, index / 16);
                let value = if (x + y) % 2 == 0 { 255 } else { 0 };
                [value, value, value, 255]
            })
            .collect();
        let resized = downscale_bgra(&bytes, source, size(4, 4)).expect("valid sizes");
        for pixel in pixels(&resized) {
            assert!(pixel[..3].iter().all(|&channel| channel.abs_diff(128) <= 4));
            assert_eq!(pixel[ALPHA], 255);
        }
    }

    #[test]
    fn downscale_keeps_transparent_colour_out_of_edges() {
        let source = size(8, 8);
        let bytes: Vec<u8> = (0..source.pixels())
            .flat_map(|index| {
                if index % 8 < 4 {
                    [0, 0, 255, 255]
                } else {
                    [255, 255, 255, 0]
                }
            })
            .collect();
        let resized = downscale_bgra(&bytes, source, size(4, 4)).expect("valid sizes");
        for pixel in pixels(&resized).filter(|pixel| pixel[ALPHA] > 0) {
            assert_eq!(&pixel[..3], &[0, 0, 255]);
        }
    }

    fn shrink() -> impl Strategy<Value = (PixelSize, PixelSize)> {
        (1u32..48, 1u32..48).prop_flat_map(|(width, height)| {
            (Just(size(width, height)), (1..=width, 1..=height))
                .prop_map(|(source, (width, height))| (source, size(width, height)))
        })
    }

    proptest! {
        #[test]
        fn target_is_drawn_exactly_when_an_axis_shrinks(
            source in (0u32..4096, 0u32..4096),
            drawn in (0u32..4096, 0u32..4096),
        ) {
            let (source, drawn) = (size(source.0, source.1), size(drawn.0, drawn.1));
            let shrinks = !source.is_empty()
                && !drawn.is_empty()
                && (source.width > drawn.width || source.height > drawn.height);
            prop_assert_eq!(target(source, drawn), shrinks.then_some(drawn));
        }

        #[test]
        fn downscale_fills_exactly_the_target(
            (source, target_size) in shrink(),
            seed in any::<u8>(),
        ) {
            let bytes: Vec<u8> = (0..source.pixels() as usize * BYTES_PER_PIXEL)
                .map(|index| (index as u8).wrapping_mul(31).wrapping_add(seed))
                .collect();
            let resized = downscale_bgra(&bytes, source, target_size).expect("valid sizes");
            prop_assert_eq!(resized.len(), target_size.pixels() as usize * BYTES_PER_PIXEL);
        }

        #[test]
        fn downscale_keeps_a_flat_colour(
            (source, target_size) in shrink(),
            pixel in any::<[u8; 3]>(),
            alpha in 1u8..=255,
        ) {
            let bytes = filled(source, [pixel[0], pixel[1], pixel[2], alpha]);
            let resized = downscale_bgra(&bytes, source, target_size).expect("valid sizes");
            for output in pixels(&resized) {
                prop_assert!(near(output[ALPHA], alpha), "alpha {} vs {}", output[ALPHA], alpha);
                if alpha >= 16 {
                    for channel in 0..3 {
                        prop_assert!(
                            near(output[channel], pixel[channel]),
                            "channel {} {} vs {}",
                            channel,
                            output[channel],
                            pixel[channel]
                        );
                    }
                }
            }
        }

        #[test]
        fn downscale_never_lets_transparent_pixels_tint_the_result(
            (source, target_size) in shrink(),
            colour in any::<[u8; 3]>(),
            hidden in any::<[u8; 3]>(),
            mask in any::<u64>(),
        ) {
            let bytes: Vec<u8> = (0..source.pixels())
                .flat_map(|index| {
                    if mask.rotate_left(index as u32) & 1 == 1 {
                        [colour[0], colour[1], colour[2], 255]
                    } else {
                        [hidden[0], hidden[1], hidden[2], 0]
                    }
                })
                .collect();
            let resized = downscale_bgra(&bytes, source, target_size).expect("valid sizes");
            for output in pixels(&resized).filter(|output| output[ALPHA] >= 16) {
                for channel in 0..3 {
                    prop_assert!(
                        near(output[channel], colour[channel]),
                        "channel {} {} vs {}",
                        channel,
                        output[channel],
                        colour[channel]
                    );
                }
            }
        }

        #[test]
        fn downscale_of_a_clear_image_stays_clear(
            (source, target_size) in shrink(),
            hidden in any::<[u8; 3]>(),
        ) {
            let bytes = filled(source, [hidden[0], hidden[1], hidden[2], 0]);
            let resized = downscale_bgra(&bytes, source, target_size).expect("valid sizes");
            prop_assert!(resized.iter().all(|&byte| byte == 0));
        }
    }
}
