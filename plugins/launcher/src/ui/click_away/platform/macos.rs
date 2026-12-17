use objc2_app_kit::NSApplication;
use objc2_foundation::MainThreadMarker;

pub(crate) struct HitTest {
    title: String,
}

impl HitTest {
    pub(crate) fn pointer_outside(&self) -> bool {
        window_is_shown(&self.title)
            && !qol_gpui::popup_window::pointer_over_window_by_title(&self.title)
    }
}

pub(crate) fn hit_test(window_title: &str) -> Option<HitTest> {
    Some(HitTest {
        title: window_title.to_string(),
    })
}

fn window_is_shown(title: &str) -> bool {
    let Some(mtm) = MainThreadMarker::new() else {
        return false;
    };
    NSApplication::sharedApplication(mtm)
        .windows()
        .iter()
        .any(|win| win.title().to_string() == title && win.isVisible() && win.alphaValue() > 0.0)
}
