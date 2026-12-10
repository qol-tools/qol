use std::path::Path;

mod bgra;
mod platform;

pub use bgra::BgraImage;

pub fn icon_for_bundle_id(bundle_id: &str, size: usize) -> Option<BgraImage> {
    platform::icon_for_bundle_id(bundle_id, size)
}

pub fn icon_png_for_path(path: &Path, size: usize) -> Option<Vec<u8>> {
    platform::icon_png_for_path(path, size)
}

pub fn icon_png_for_bundle_id(bundle_id: &str, size: usize) -> Option<Vec<u8>> {
    platform::icon_png_for_bundle_id(bundle_id, size)
}

pub fn icon_for_pid(pid: i32, size: usize) -> Option<BgraImage> {
    platform::icon_for_pid(pid, size)
}

pub fn app_display_name(app_id: &str) -> Option<String> {
    platform::app_display_name(app_id)
}

pub fn parent_pid(pid: i32) -> Option<i32> {
    platform::parent_pid(pid)
}
