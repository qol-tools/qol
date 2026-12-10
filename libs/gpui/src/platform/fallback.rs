pub fn is_modifier_held() -> bool {
    false
}

pub fn is_shift_held() -> bool {
    false
}

pub fn is_escape_held() -> bool {
    false
}

pub fn reduce_motion() -> bool {
    false
}

pub fn set_accessory_policy() {}

pub fn ghost_window_kind() -> gpui::WindowKind {
    gpui::WindowKind::PopUp
}

pub fn framed_key_panel_window_kind() -> gpui::WindowKind {
    gpui::WindowKind::Normal
}

pub fn ghost_window_decorations(_transparent: bool) -> gpui::WindowDecorations {
    gpui::WindowDecorations::Client
}

pub fn adjust_ghost_bounds(bounds: gpui::Bounds<gpui::Pixels>) -> gpui::Bounds<gpui::Pixels> {
    bounds
}

pub fn should_poll_focus() -> bool {
    false
}

pub fn has_process_focus() -> bool {
    true
}

pub fn square_window_corners(_window: &mut gpui::Window, _framed: bool) {}

pub fn start_window_move(window: &mut gpui::Window) {
    window.start_window_move();
}

pub fn settings_surface_taskbar_identity() -> super::SettingsSurfaceTaskbarIdentity {
    super::SettingsSurfaceTaskbarIdentity {
        app_id: qol_conventions::SETTINGS_SURFACE_APP_ID,
        display_name: qol_conventions::SETTINGS_SURFACE_DISPLAY_NAME,
        icon: super::TaskbarIconSource::HostProcess,
    }
}

pub fn apply_settings_surface_identity(_window: &mut gpui::Window) {}

pub(crate) fn native_scale_for(_window: &gpui::Window) -> f32 {
    1.0
}

pub(crate) fn native_readback_position(_title: &str) -> Option<(i32, i32)> {
    None
}

pub(crate) fn readback_matches(
    _readback: Option<(i32, i32)>,
    _native: crate::window::NativeDesktopBounds,
) -> bool {
    true
}

pub(crate) const GLYPH_STEPS_PER_PIXEL: f32 = 4.0;

pub(crate) const RESIZE_BY_WINDOW_MANAGER: bool = false;

pub(crate) const DRAWS_RESIZE_ZONES: bool = false;

pub(crate) fn display_scale_factor(_display: gpui::DisplayId) -> f32 {
    1.0
}

pub(crate) fn monitor_scale(_monitor: &gpui::Bounds<gpui::Pixels>) -> f32 {
    1.0
}

pub(crate) fn holding_scale(
    _window: &gpui::Window,
    monitor: &crate::monitor::ActiveMonitor,
) -> f32 {
    monitor.scale()
}

pub(crate) fn monitor_holding(
    window: &gpui::Window,
    _point: gpui::Point<gpui::Pixels>,
    cx: &gpui::App,
) -> Option<gpui::Bounds<gpui::Pixels>> {
    window.display(cx).map(|display| display.bounds())
}
