use std::io;
use std::path::{Path, PathBuf};

use gpui::{AnyWindowHandle, AppContext, AsyncApp, Bounds, Pixels};
use qol_conventions::image_viewer::{MonitorArea, OpenRequest, VIEW_ACTION};
use qol_gpui::image::decode::is_viewable;
use qol_gpui::monitor::ActiveMonitor;
use qol_gpui::window::MonitorKey;
use qol_plugin_api::host_exec::{invoke_plugin_action, ACTION_INVOKE_TIMEOUT};

use crate::PLUGIN_ID;

enum Step {
    Done,
    Fallback,
}

pub(super) fn request<'a>(
    path: &Path,
    shown: impl IntoIterator<Item = &'a Path>,
) -> Option<OpenRequest> {
    open_request(path, shown, is_viewable)
}

pub(super) fn monitor_of(window: AnyWindowHandle, cx: &mut AsyncApp) -> Option<MonitorArea> {
    cx.update_window(window, |_, window, cx| ActiveMonitor::holding(window, cx))
        .ok()
        .flatten()
        .map(|monitor| monitor_area(&monitor.bounds()))
}

pub(super) fn open(target: &Path, request: &OpenRequest) -> io::Result<()> {
    match hand_off(request) {
        Step::Done => Ok(()),
        Step::Fallback => qol_apps::desktop_integration::open_with_default_app_checked(target),
    }
}

fn hand_off(request: &OpenRequest) -> Step {
    let input = match serde_json::to_value(request) {
        Ok(input) => input,
        Err(error) => {
            log::info!(
                "[{PLUGIN_ID}] image viewer hand-off outcome=fallback reason=request:{error}"
            );
            return Step::Fallback;
        }
    };
    let sent = invoke_plugin_action(
        qol_plugin_ids::image_viewer::ID,
        VIEW_ACTION,
        &input,
        ACTION_INVOKE_TIMEOUT,
    );
    match sent {
        Ok(_) => {
            log::info!(
                "[{PLUGIN_ID}] image viewer hand-off outcome=viewer images={}",
                request.images.len()
            );
            Step::Done
        }
        Err(error) if error.may_have_run() => {
            log::warn!("[{PLUGIN_ID}] image viewer hand-off outcome=unsure reason={error}");
            Step::Done
        }
        Err(error) => {
            log::info!("[{PLUGIN_ID}] image viewer hand-off outcome=fallback reason={error}");
            Step::Fallback
        }
    }
}

fn open_request<'a>(
    path: &Path,
    shown: impl IntoIterator<Item = &'a Path>,
    viewable: impl Fn(&Path) -> bool,
) -> Option<OpenRequest> {
    if !viewable(path) {
        return None;
    }
    let opened = utf8_absolute(path)?;
    let images = shown
        .into_iter()
        .filter(|candidate| viewable(*candidate))
        .filter_map(utf8_absolute)
        .collect();
    Some(OpenRequest::new(opened, images, None))
}

fn utf8_absolute(path: &Path) -> Option<PathBuf> {
    path.to_str()?;
    Some(std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf()))
}

fn monitor_area(bounds: &Bounds<Pixels>) -> MonitorArea {
    let key = MonitorKey::from_bounds(bounds);
    MonitorArea {
        x: key.x,
        y: key.y,
        width: key.width,
        height: key.height,
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use gpui::{point, px, size, Bounds};

    use super::{monitor_area, open_request};

    fn at(name: &str) -> PathBuf {
        std::env::temp_dir().join("qol-explorer-viewer").join(name)
    }

    fn picture(path: &Path) -> bool {
        path.extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| extension == "png" || extension == "jpg")
    }

    fn built(opened: &Path, shown: &[PathBuf]) -> Option<Vec<PathBuf>> {
        let shown = shown.iter().map(PathBuf::as_path);
        open_request(opened, shown, picture).map(|request| request.images)
    }

    #[test]
    fn the_images_keep_the_order_the_folder_shows_them_in() {
        let shown = [at("c.png"), at("a.jpg"), at("b.png")];
        assert_eq!(built(&at("a.jpg"), &shown), Some(shown.to_vec()));
    }

    #[test]
    fn files_that_are_not_images_are_left_out() {
        let shown = [at("a.png"), at("notes.txt"), at("b.jpg"), at("png")];
        assert_eq!(
            built(&at("a.png"), &shown),
            Some(vec![at("a.png"), at("b.jpg")])
        );
    }

    #[test]
    fn the_opened_image_is_in_the_request() {
        let shown = [at("a.png"), at("b.png"), at("c.png")];
        let request = open_request(&at("b.png"), shown.iter().map(PathBuf::as_path), picture)
            .expect("an image opens in the viewer");
        assert_eq!(request.path, at("b.png"));
        assert!(request.images.contains(&at("b.png")));
        assert_eq!(request.monitor, None);
    }

    #[test]
    fn a_file_that_is_not_an_image_is_not_sent_to_the_viewer() {
        let shown = [at("a.png"), at("notes.txt")];
        assert_eq!(built(&at("notes.txt"), &shown), None);
    }

    #[cfg(unix)]
    #[test]
    fn paths_that_are_not_utf8_are_left_out_or_not_sent() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;

        let odd = at("").join(OsStr::from_bytes(b"caf\xe9.png"));
        let shown = [at("a.png"), odd.clone(), at("b.png")];
        assert_eq!(
            built(&at("a.png"), &shown),
            Some(vec![at("a.png"), at("b.png")])
        );
        assert_eq!(built(&odd, &shown), None);
    }

    #[test]
    fn the_monitor_is_rounded_to_whole_pixels() {
        let bounds = Bounds::new(point(px(1919.6), px(-0.4)), size(px(2560.4), px(1440.5)));
        let area = monitor_area(&bounds);
        assert_eq!(
            (area.x, area.y, area.width, area.height),
            (1920, 0, 2560, 1441)
        );
    }
}
