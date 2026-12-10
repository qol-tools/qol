#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BgraImage {
    pub data: Vec<u8>,
    pub width: usize,
    pub height: usize,
}

impl BgraImage {
    pub fn from_premultiplied(mut data: Vec<u8>, width: usize, height: usize) -> Self {
        for pixel in data.as_chunks_mut::<4>().0 {
            unpremultiply(pixel);
        }
        Self {
            data,
            width,
            height,
        }
    }

    pub fn to_rgba(&self) -> Vec<u8> {
        self.data
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|&[blue, green, red, alpha]| [red, green, blue, alpha])
            .collect()
    }
}

fn unpremultiply(pixel: &mut [u8; 4]) {
    let alpha = u32::from(pixel[3]);
    if alpha == 0 || alpha == u32::from(u8::MAX) {
        return;
    }
    for channel in &mut pixel[..3] {
        let straight = (u32::from(*channel) * 255 + alpha / 2) / alpha;
        *channel = straight.min(255) as u8;
    }
}

#[cfg(test)]
mod tests {
    use super::BgraImage;

    #[test]
    fn premultiplied_pixels_become_straight() {
        let cases: [(&str, [u8; 4], [u8; 4]); 7] = [
            ("opaque stays", [10, 20, 30, 255], [10, 20, 30, 255]),
            ("transparent stays", [0, 0, 0, 0], [0, 0, 0, 0]),
            ("half alpha doubles", [64, 32, 0, 128], [128, 64, 0, 128]),
            (
                "full channel at half alpha",
                [128, 128, 128, 128],
                [255, 255, 255, 128],
            ),
            ("rounds to nearest", [1, 2, 3, 3], [85, 170, 255, 3]),
            ("clamps an overshoot", [200, 9, 0, 100], [255, 23, 0, 100]),
            ("lowest alpha", [1, 0, 1, 1], [255, 0, 255, 1]),
        ];
        for (name, premultiplied, straight) in cases {
            let image = BgraImage::from_premultiplied(premultiplied.to_vec(), 1, 1);
            assert_eq!(image.data, straight, "{name}");
        }
    }

    #[test]
    fn every_pixel_of_a_buffer_is_converted() {
        let image = BgraImage::from_premultiplied(vec![50, 50, 50, 128, 7, 8, 9, 255], 2, 1);
        assert_eq!(image.data, vec![100, 100, 100, 128, 7, 8, 9, 255]);
        assert_eq!((image.width, image.height), (2, 1));
    }

    #[test]
    fn to_rgba_swaps_red_and_blue_and_keeps_alpha() {
        let cases: [(&str, Vec<u8>, Vec<u8>); 3] = [
            ("empty", vec![], vec![]),
            ("one pixel", vec![1, 2, 3, 4], vec![3, 2, 1, 4]),
            (
                "two pixels",
                vec![10, 20, 30, 0, 40, 50, 60, 255],
                vec![30, 20, 10, 0, 60, 50, 40, 255],
            ),
        ];
        for (name, bgra, rgba) in cases {
            let image = BgraImage {
                width: bgra.len() / 4,
                height: 1,
                data: bgra,
            };
            assert_eq!(image.to_rgba(), rgba, "{name}");
        }
    }
}
