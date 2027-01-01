#[cfg(not(any(target_os = "linux", target_os = "macos")))]
#[cfg_attr(windows, allow(dead_code))]
mod fallback;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
mod windows;

use super::NativeOutline;

pub(super) trait PopupPresentation {
    fn prepare_monitor_outline() -> anyhow::Result<Option<Box<dyn NativeOutline>>> {
        Ok(None)
    }

    fn present_topmost(title: &str);
    fn restore_composite(title: &str);
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
use fallback as imp;
#[cfg(target_os = "linux")]
use linux as imp;
#[cfg(target_os = "macos")]
use macos as imp;
#[cfg(target_os = "windows")]
use windows as imp;

use imp::Platform as ActivePlatform;

pub use imp::{
    capture_focus_return, compositor_active, configure_framed_key_panel,
    configure_keepalive_window, configure_overlay_window, configure_pinned_window,
    configure_popup_window, disable_window_shadow, dump_ghost_windows, focus_window_by_title,
    grab_escape, hide_for_capture, hide_invisible, hide_unmapped, hide_window_by_title,
    hide_windows_by_title_prefix, join_all_spaces, make_override_redirect, park_window_by_title,
    pinned_window_kind, pointer_on_window_by_title, pointer_over_window_by_title,
    prepare_window_reveal_by_title, reassert_focus_while_current, release_focus_by_title,
    reposition_window_by_title, set_focus_return, set_ghost_debug, set_input_region_by_title,
    set_override_redirect_by_title, set_unmap_hide, set_window_type_dock_by_title,
    show_normal_window_by_title, show_toast_window_by_title, show_window_by_title,
    show_window_interactive_by_title, show_window_passive_by_title, sync_window_layout,
    sync_window_layout_by_title, visible_windows_by_title_prefix, wait_until_behind,
    window_backing_scale, window_bounds_primary_anchored, window_geometry_session,
    window_holds_input_focus, window_position_by_title, window_presentation_is_normal_by_title,
    window_refuses_activation_by_title, work_area_within, EscapeGrab, WindowGeometrySession,
};
pub use imp::{
    grab_keyboard, hold_input, input_held, register_native_display, release_input,
    release_keyboard, watch_input, InputWatch,
};

pub fn present_topmost(title: &str) {
    <ActivePlatform as PopupPresentation>::present_topmost(title);
}

pub fn restore_composite(title: &str) {
    <ActivePlatform as PopupPresentation>::restore_composite(title);
}

pub(crate) fn prepare_monitor_outline() -> anyhow::Result<Option<Box<dyn NativeOutline>>> {
    ActivePlatform::prepare_monitor_outline()
}
