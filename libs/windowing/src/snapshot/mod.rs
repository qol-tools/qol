mod platform;

use qol_image_scale::BgraImage;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapshotTarget {
    Window(u32),
    Area {
        x: i32,
        y: i32,
        width: u32,
        height: u32,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fit {
    Cover,
    Contain,
}

pub fn capture_scaled(
    targets: &[(usize, SnapshotTarget)],
    max_width: usize,
    max_height: usize,
    fit: Fit,
) -> Vec<(usize, Option<BgraImage>)> {
    platform::capture_scaled(targets, max_width, max_height, fit)
}
