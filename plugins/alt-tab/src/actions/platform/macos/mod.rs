mod destroy_watch;

pub use destroy_watch::destroyed_windows;

use super::CloseOutcome;
use qol_windowing::platform::macos::ax::{self, AxElement};
use qol_windowing::platform::macos::cg::{self, WindowInfo};
use qol_windowing::{WindowId, WindowOps, WindowRect};

pub struct Platform;

impl WindowOps for Platform {
    fn enumerate_windows(&self) -> Result<Vec<WindowId>, String> {
        Ok(crate::discovery::native::discover_live_windows(true, &[])
            .into_iter()
            .map(|window| WindowId::from_u32(window.id))
            .collect())
    }

    fn window_geometry(&self, _window_id: &WindowId) -> Result<Option<WindowRect>, String> {
        Err("alt-tab: window geometry is not implemented on macOS".to_string())
    }

    fn move_resize(&self, _window_id: &WindowId, _rect: WindowRect) -> Result<(), String> {
        Err("alt-tab: window move/resize is not implemented on macOS".to_string())
    }

    fn focus_window(&self, window_id: &WindowId) -> Result<bool, String> {
        let id = cg_window_id(window_id)?;
        crate::actions::front::bring_to_front(id, "");
        Ok(true)
    }

    fn minimize_window(&self, window_id: &WindowId) -> Result<bool, String> {
        let id = cg_window_id(window_id)?;
        Ok(minimize_window_by_id(id))
    }

    fn restore_window(&self, window_id: &WindowId) -> Result<bool, String> {
        self.focus_window(window_id)
    }
}

fn cg_window_id(window_id: &WindowId) -> Result<u32, String> {
    window_id
        .as_u32()
        .ok_or_else(|| format!("alt-tab: not a CGWindow id: {}", window_id.as_str()))
}

pub fn close_window(window_id: u32) -> CloseOutcome {
    let Some(info) = cg::window_info(window_id) else {
        qol_runtime::probe!(
            "CLOSE_WINDOW",
            "wid={window_id} result=unsupported reason=missing"
        );
        return CloseOutcome::Unsupported;
    };
    let Some(window) = ax::find_window_on_any_space(info.pid, window_id, &info.title) else {
        qol_runtime::probe!(
            "CLOSE_WINDOW",
            "wid={window_id} pid={} layer={} result=unsupported reason=no_ax_window",
            info.pid,
            info.layer,
        );
        return CloseOutcome::Unsupported;
    };
    let awaits_destroy_event = match press_close_button(info.pid, &window, window_id) {
        ClosePress::Watched => true,
        ClosePress::Pressed => false,
        ClosePress::NoButton | ClosePress::Failed => {
            return close_fallback(window_id, &info);
        }
    };
    qol_runtime::probe!(
        "CLOSE_WINDOW",
        "wid={window_id} pid={} layer={} result=pressed awaits_destroy_event={awaits_destroy_event}",
        info.pid,
        info.layer,
    );
    CloseOutcome::Closed {
        quit_app: false,
        awaits_destroy_event,
    }
}

fn close_fallback(window_id: u32, info: &WindowInfo) -> CloseOutcome {
    let has_normal_window = pid_has_on_screen_normal_window(info.pid);
    if should_quit_on_close_fallback(info.layer, has_normal_window) {
        let terminated = ns_terminate_app(info.pid);
        qol_runtime::probe!(
            "CLOSE_WINDOW",
            "wid={window_id} pid={} layer={} result=quit_fallback terminated={terminated}",
            info.pid,
            info.layer,
        );
        if terminated {
            return CloseOutcome::Closed {
                quit_app: true,
                awaits_destroy_event: false,
            };
        }
    }

    qol_runtime::probe!(
        "CLOSE_WINDOW",
        "wid={window_id} pid={} layer={} result=unsupported reason=no_close_button has_normal={has_normal_window}",
        info.pid,
        info.layer,
    );
    CloseOutcome::Unsupported
}

pub fn quit_app(window_id: u32) {
    let Some(info) = cg::window_info(window_id) else {
        return;
    };
    let _ = ns_terminate_app(info.pid);
}

pub fn minimize_window_by_id(window_id: u32) -> bool {
    let Some(info) = cg::window_info(window_id) else {
        return false;
    };
    let Some(window) = ax::find_window(info.pid, window_id, &info.title) else {
        return false;
    };
    window.set_bool("AXMinimized", true);
    true
}

fn ns_terminate_app(pid: i32) -> bool {
    objc2::rc::autoreleasepool(|_| {
        use objc2_app_kit::NSRunningApplication;
        let Some(app) = NSRunningApplication::runningApplicationWithProcessIdentifier(pid) else {
            return false;
        };
        app.terminate()
    })
}

enum ClosePress {
    Watched,
    Pressed,
    NoButton,
    Failed,
}

fn press_close_button(pid: i32, window: &AxElement, window_id: u32) -> ClosePress {
    let Some(button) = window.child("AXCloseButton") else {
        return ClosePress::NoButton;
    };
    let watched = unsafe { destroy_watch::watch(pid, window.as_ptr(), window_id) };
    let pressed = button.perform("AXPress");
    match (watched, pressed) {
        (true, _) => ClosePress::Watched,
        (false, true) => ClosePress::Pressed,
        (false, false) => ClosePress::Failed,
    }
}

fn should_quit_on_close_fallback(layer: i32, has_on_screen_normal_window: bool) -> bool {
    layer != cg::LAYER_NORMAL && !has_on_screen_normal_window
}

fn pid_has_on_screen_normal_window(pid: i32) -> bool {
    let Some(windows) = cg::on_screen_windows() else {
        return true;
    };
    windows
        .iter()
        .any(|window| window.owner == pid && window.layer == cg::LAYER_NORMAL)
}

#[cfg(test)]
mod tests {
    use super::should_quit_on_close_fallback;
    use qol_windowing::platform::macos::cg::LAYER_NORMAL;

    #[test]
    fn close_fallback_only_quits_panel_only_processes() {
        let cases = [
            (
                "panel with no normal window",
                LAYER_NORMAL + 101,
                false,
                true,
            ),
            (
                "panel beside a normal window",
                LAYER_NORMAL + 101,
                true,
                false,
            ),
            ("normal window", LAYER_NORMAL, false, false),
        ];
        for (case, layer, has_normal_window, expected) in cases {
            assert_eq!(
                should_quit_on_close_fallback(layer, has_normal_window),
                expected,
                "case: {case}"
            );
        }
    }
}
