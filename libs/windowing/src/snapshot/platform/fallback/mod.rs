use qol_image_scale::BgraImage;

use crate::snapshot::{Fit, SnapshotTarget};

pub(crate) fn capture_scaled(
    targets: &[(usize, SnapshotTarget)],
    _max_width: usize,
    _max_height: usize,
    _fit: Fit,
) -> Vec<(usize, Option<BgraImage>)> {
    targets.iter().map(|&(idx, _)| (idx, None)).collect()
}
