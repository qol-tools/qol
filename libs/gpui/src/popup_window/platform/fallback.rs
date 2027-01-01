use super::PopupPresentation;

pub struct Platform;

impl PopupPresentation for Platform {
    fn present_topmost(_title: &str) {}

    fn restore_composite(_title: &str) {}
}

pub struct InputWatch;

impl InputWatch {
    pub async fn next(&mut self) -> Option<crate::popup_window::InputEvent> {
        None
    }
}

pub fn watch_input(_title: &str) -> Option<InputWatch> {
    None
}

#[derive(Clone)]
pub struct WindowGeometrySession;

impl WindowGeometrySession {
    pub fn set_bounds(&self, _x: i32, _y: i32, _width: u32, _height: u32) {}

    pub fn set_position(&self, _x: i32, _y: i32) {}

    pub fn reposition(&self, _x: i32, _y: i32) -> bool {
        false
    }

    pub fn client_origin(&self) -> Option<(i32, i32)> {
        None
    }

    pub fn pointer_root(&self) -> Option<(i32, i32)> {
        None
    }

    pub fn bounds(&self) -> Option<(i32, i32, u32, u32)> {
        None
    }

    pub fn pointer_on(&self) -> Option<crate::popup_window::PointerOnWindow> {
        None
    }

    pub fn pressed(&self) -> Option<bool> {
        None
    }

    pub fn set_input_region(&self, _x: i16, _y: i16, _width: u16, _height: u16) -> bool {
        false
    }

    pub fn anchor_content(&self, _right: bool, _bottom: bool) {}
}

pub fn window_geometry_session(_title: &str) -> Option<WindowGeometrySession> {
    None
}

pub fn window_bounds_primary_anchored(window: &mut gpui::Window) -> gpui::Bounds<gpui::Pixels> {
    window.bounds()
}

pub struct EscapeGrab;

impl EscapeGrab {
    pub fn take_pressed(&self) -> bool {
        false
    }
}

pub fn grab_escape() -> Option<EscapeGrab> {
    None
}

pub fn work_area_within(
    _monitor: gpui::Bounds<gpui::Pixels>,
) -> Option<gpui::Bounds<gpui::Pixels>> {
    None
}

pub fn window_position_by_title(_title: &str) -> Option<(i32, i32)> {
    None
}

pub fn pointer_on_window_by_title(_title: &str) -> Option<crate::popup_window::PointerOnWindow> {
    None
}

pub fn pointer_over_window_by_title(
    _title: &str,
    _pressed: Option<qol_platform::PressedButton>,
) -> bool {
    false
}

pub fn set_input_region_by_title(
    _title: &str,
    _x: i16,
    _y: i16,
    _width: u16,
    _height: u16,
) -> bool {
    false
}

pub fn make_override_redirect(_title: &str) -> bool {
    false
}

pub fn set_override_redirect_by_title(_title: &str) -> bool {
    false
}

pub fn focus_window_by_title(_title: &str) -> bool {
    false
}

pub fn release_focus_by_title(_title: &str) {}

pub fn sync_window_layout(
    title: &str,
    window: &mut gpui::Window,
    _origin: gpui::Point<gpui::Pixels>,
    size: gpui::Size<gpui::Pixels>,
    _scale: Option<f32>,
) -> bool {
    let backing = window_backing_scale(title);
    crate::window::resize_or_sync_scale(window, size, backing);
    sync_window_layout_by_title(title, _origin, size)
}

pub fn sync_window_layout_by_title(
    _title: &str,
    _origin: gpui::Point<gpui::Pixels>,
    _size: gpui::Size<gpui::Pixels>,
) -> bool {
    true
}

pub fn capture_focus_return() {}

pub fn set_focus_return(_window_id: u32) {}

pub fn hide_invisible(title: &str) -> bool {
    hide_window_by_title(title)
}

pub fn hide_unmapped(title: &str) -> bool {
    hide_invisible(title)
}

pub fn park_window_by_title(_title: &str) -> bool {
    false
}

pub fn compositor_active() -> bool {
    false
}

pub fn prepare_window_reveal_by_title(_title: &str) -> bool {
    false
}

pub fn configure_keepalive_window(_title: &str) -> bool {
    false
}

pub fn hide_windows_by_title_prefix(_prefix: &str) -> usize {
    0
}

pub fn visible_windows_by_title_prefix(_prefix: &str) -> usize {
    0
}

pub fn hide_for_capture(_title: &str, _window: &mut gpui::Window) -> bool {
    false
}

pub fn reposition_window_by_title(_title: &str, _gpui_x: f64, _gpui_y: f64) -> bool {
    false
}

pub fn hide_window_by_title(_title: &str) -> bool {
    false
}

pub fn show_window_by_title(_title: &str) -> bool {
    false
}

pub fn show_window_passive_by_title(_title: &str) -> bool {
    false
}

pub fn show_window_interactive_by_title(_title: &str) -> bool {
    false
}

pub fn show_toast_window_by_title(_title: &str) -> bool {
    false
}

pub fn show_normal_window_by_title(_title: &str) -> bool {
    false
}

pub fn window_presentation_is_normal_by_title(_title: &str) -> bool {
    true
}

pub fn window_refuses_activation_by_title(_title: &str) -> bool {
    false
}

pub fn configure_framed_key_panel(_title: &str) -> bool {
    false
}

pub fn disable_window_shadow(_title: &str) -> bool {
    false
}

pub fn join_all_spaces(_title: &str) -> bool {
    false
}

pub fn configure_popup_window(_title: &str) -> bool {
    false
}

pub fn set_window_type_dock_by_title(_title: &str) -> bool {
    false
}

pub fn configure_overlay_window(_title: &str, _resizable: bool, _decorated: bool) -> bool {
    false
}

pub fn configure_pinned_window(_title: &str) -> bool {
    false
}

pub fn pinned_window_kind() -> gpui::WindowKind {
    gpui::WindowKind::Normal
}

pub fn set_ghost_debug(_opacity: Option<f32>, _color_hex: Option<&str>) {}

pub fn set_unmap_hide(_enabled: bool) {}

pub fn window_backing_scale(_title: &str) -> Option<f32> {
    None
}

pub fn dump_ghost_windows(_context: &str) {}

pub fn window_holds_input_focus(_title: &str) -> Option<bool> {
    None
}

pub fn wait_until_behind(_title: &str) {}

pub fn reassert_focus_while_current(
    _title: String,
    _gen: &'static std::sync::atomic::AtomicU64,
    _commit_gen: u64,
) {
}

pub fn register_native_display(_window: &gpui::Window) {}

pub fn grab_keyboard(_window: &gpui::Window) -> bool {
    false
}

pub fn release_keyboard(_window: &gpui::Window) {}

pub fn hold_input(_title: &str) -> bool {
    false
}

pub fn release_input(_title: &str) {}

pub fn input_held() -> bool {
    false
}
