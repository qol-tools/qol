use crate::discovery::WindowInfo;
use qol_image_scale::BgraImage;
use qol_windowing::snapshot::{self, Fit, SnapshotTarget};

pub fn capture_previews_cg(
    targets: &[(usize, u32)],
    max_w: usize,
    max_h: usize,
) -> Vec<(usize, Option<BgraImage>)> {
    let windows: Vec<_> = targets
        .iter()
        .map(|&(idx, wid)| (idx, SnapshotTarget::Window(wid)))
        .collect();
    snapshot::capture_scaled(&windows, max_w, max_h, Fit::Cover)
}

pub fn get_app_icons(windows: &[WindowInfo]) -> std::collections::HashMap<String, BgraImage> {
    let mut icons = std::collections::HashMap::new();
    for win in windows {
        if icons.contains_key(&win.app_name) {
            continue;
        }
        if let Some(ref icon) = win.icon {
            icons.insert(win.app_name.clone(), icon.clone());
        }
    }
    icons
}
