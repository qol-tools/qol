use std::path::Path;

use qol_image_scale::BgraImage;

use super::AppIconPlatform;

pub(super) struct Platform;

impl AppIconPlatform for Platform {
    fn icon_for_bundle_id(&self, _bundle_id: &str, _size: usize) -> Option<BgraImage> {
        None
    }

    fn icon_png_for_path(&self, _path: &Path, _size: usize) -> Option<Vec<u8>> {
        None
    }

    fn icon_png_for_bundle_id(&self, _bundle_id: &str, _size: usize) -> Option<Vec<u8>> {
        None
    }

    fn icon_for_pid(&self, _pid: i32, _size: usize) -> Option<BgraImage> {
        None
    }

    fn app_display_name(&self, app_id: &str) -> Option<String> {
        (!app_id.is_empty()).then(|| app_id.to_string())
    }

    fn parent_pid(&self, _pid: i32) -> Option<i32> {
        None
    }
}
