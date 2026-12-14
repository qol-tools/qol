mod keys;
mod pictures;
mod view;
mod wheel;

use std::time::Instant;

use gpui::{px, size, App, Context, Window};
use qol_conventions::image_viewer::{MonitorArea, OpenRequest};
use qol_gpui::monitor::{ActiveMonitor, MonitorTracker};
use qol_gpui::surface::{OpenedSurface, Surface, SurfaceDismisser, SurfaceKind, WindowMemory};
use qol_gpui::window::MonitorKey;

use crate::album::Album;
use crate::config::ViewerConfig;
use view::ViewerView;

const APP_NAME: &str = "Image Viewer";
const MEMORY_KEY: &str = "image-viewer";
const DEFAULT_SIZE: (f32, f32) = (1280.0, 800.0);
const MIN_SIZE: (f32, f32) = (480.0, 320.0);
const AREA_SHARE: f32 = 0.9;

pub(crate) struct Viewer {
    tracker: MonitorTracker,
    config: ViewerConfig,
    opened: Option<OpenedSurface<ViewerView>>,
    opened_with_title_bar: bool,
}

impl Viewer {
    pub(crate) fn new(tracker: MonitorTracker, config: ViewerConfig) -> Self {
        Self {
            tracker,
            opened_with_title_bar: config.title_bar,
            config,
            opened: None,
        }
    }

    pub(crate) fn tracker(&self) -> MonitorTracker {
        self.tracker.clone()
    }

    pub(crate) fn set_config(&mut self, config: ViewerConfig, cx: &mut App) {
        if let Some(opened) = self.opened.as_ref() {
            let shown = config.clone();
            opened.update_view(cx, move |view, _window, cx| view.set_config(&shown, cx));
        }
        self.config = config;
    }

    pub(crate) fn open(&mut self, request: OpenRequest, received: Instant, cx: &mut App) {
        let monitor = self.monitor_for(request.monitor);
        let album = Album::new(request.path, request.images);
        if self.opened_with_title_bar != self.config.title_bar {
            self.close_window(cx);
        }
        if self.reuse_window(&album, received, monitor.as_ref(), cx) {
            return;
        }
        self.opened = None;
        self.create_window(album, received, monitor, cx);
    }

    fn close_window(&mut self, cx: &mut App) {
        if let Some(opened) = self.opened.take() {
            opened.update_view(cx, |_view, window, _cx| window.remove_window());
        }
    }

    fn monitor_for(&self, area: Option<MonitorArea>) -> Option<ActiveMonitor> {
        area.and_then(|area| {
            let key = MonitorKey {
                x: area.x,
                y: area.y,
                width: area.width,
                height: area.height,
            };
            self.tracker
                .monitor_for_key(key)
                .or_else(|| ActiveMonitor::from_key(key))
        })
        .or_else(|| self.tracker.snapshot_monitor())
    }

    fn reuse_window(
        &mut self,
        album: &Album,
        received: Instant,
        monitor: Option<&ActiveMonitor>,
        cx: &mut App,
    ) -> bool {
        let Some(opened) = self.opened.as_mut() else {
            return false;
        };
        let album = album.clone();
        let updated = opened
            .update_view(cx, move |view, window, cx| {
                view.show_album(album, received, window, cx)
            })
            .is_some();
        if !updated || !opened.present_on(monitor, cx) {
            return false;
        }
        cx.activate(true);
        qol_runtime::probe!("IMAGE_VIEWER_OPEN", "stage=presented reused=true");
        true
    }

    fn create_window(
        &mut self,
        album: Album,
        received: Instant,
        monitor: Option<ActiveMonitor>,
        cx: &mut App,
    ) {
        let (width, height) = window_size(monitor.as_ref().map(monitor_area));
        let surface = Surface::new(SurfaceKind::Panel)
            .app_id(crate::PLUGIN_ID)
            .title(window_title(&album.file_name()))
            .title_bar(self.config.title_bar)
            .retain_on_dismiss()
            .remember(WindowMemory::size_and_place(MEMORY_KEY))
            .size(size(px(width), px(height)))
            .min_size(size(px(MIN_SIZE.0), px(MIN_SIZE.1)));
        let config = self.config.clone();
        let build = move |dismisser: SurfaceDismisser,
                          _window: &mut Window,
                          cx: &mut Context<ViewerView>| {
            ViewerView::new(album, &config, received, dismisser, cx)
        };
        let opened = match monitor.as_ref() {
            Some(monitor) => surface.show_focused_on(monitor, cx, build),
            None => surface.show_focused(&self.tracker, cx, build),
        };
        match opened {
            Ok(opened) => {
                cx.activate(true);
                self.opened = Some(opened);
                self.opened_with_title_bar = self.config.title_bar;
                qol_runtime::probe!("IMAGE_VIEWER_OPEN", "stage=presented reused=false");
            }
            Err(error) => log::warn!("the image viewer window could not open: {error:#}"),
        }
    }
}

fn monitor_area(monitor: &ActiveMonitor) -> (f32, f32) {
    let area = monitor.logical_windowed_area().size;
    (f32::from(area.width), f32::from(area.height))
}

fn window_size(area: Option<(f32, f32)>) -> (f32, f32) {
    let Some(area) = area else {
        return DEFAULT_SIZE;
    };
    (
        fitted(DEFAULT_SIZE.0, area.0, MIN_SIZE.0),
        fitted(DEFAULT_SIZE.1, area.1, MIN_SIZE.1),
    )
}

fn fitted(wanted: f32, area: f32, least: f32) -> f32 {
    wanted.min(area * AREA_SHARE).max(least)
}

fn window_title(file_name: &str) -> String {
    format!("{file_name} - {APP_NAME}")
}

#[cfg(test)]
mod tests {
    use super::{window_size, window_title};

    #[test]
    fn the_title_names_the_file_then_the_app() {
        assert_eq!(window_title("cat.png"), "cat.png - Image Viewer");
    }

    #[test]
    fn a_roomy_monitor_gets_the_default_size() {
        assert_eq!(window_size(Some((2560.0, 1440.0))), (1280.0, 800.0));
        assert_eq!(window_size(None), (1280.0, 800.0));
    }

    #[test]
    fn a_small_monitor_gets_ninety_percent_of_its_area() {
        let (width, height) = window_size(Some((1000.0, 600.0)));
        assert!((width - 900.0).abs() < 0.01);
        assert!((height - 540.0).abs() < 0.01);
    }

    #[test]
    fn a_tiny_area_never_goes_under_the_minimum() {
        assert_eq!(window_size(Some((300.0, 200.0))), (480.0, 320.0));
    }
}
