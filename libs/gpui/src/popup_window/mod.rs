mod platform;

pub(crate) use platform::prepare_monitor_outline;

pub(crate) trait NativeOutline {
    fn show(&mut self, bounds: crate::MonitorBounds) -> anyhow::Result<()>;
    fn hide(&mut self) -> anyhow::Result<()>;
}

pub use platform::show_normal_window_by_title;

use std::cell::RefCell;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use qol_sync::{Mutex, MutexGuard};

use crate::runtime_config::load_gpui_runtime_config;

const COMPOSITOR_SAMPLE_INTERVAL: Duration = Duration::from_millis(16);
const COMPOSITOR_CLEAR_SAMPLES: usize = 3;
const COMPOSITOR_MAX_WAIT: Duration = Duration::from_millis(750);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PointerOnWindow {
    pub inside: bool,
    pub pressed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputEvent {
    Pointer(PointerOnWindow),
    Escape,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HiddenWindowsBarrier {
    pub cleared: bool,
    pub visible: usize,
    pub clear_samples: usize,
    pub elapsed: Duration,
}

pub async fn wait_for_hidden_windows(
    cx: &mut gpui::AsyncApp,
    title_prefix: &str,
) -> HiddenWindowsBarrier {
    let started = Instant::now();
    let mut clear_samples = 0;

    loop {
        let visible = cx
            .update(|_| visible_windows_by_title_prefix(title_prefix))
            .unwrap_or(usize::MAX);
        if visible == 0 {
            clear_samples += 1;
        }
        if visible != 0 {
            clear_samples = 0;
        }
        let elapsed = started.elapsed();
        if clear_samples >= COMPOSITOR_CLEAR_SAMPLES {
            return HiddenWindowsBarrier {
                cleared: true,
                visible,
                clear_samples,
                elapsed,
            };
        }
        if elapsed >= COMPOSITOR_MAX_WAIT {
            return HiddenWindowsBarrier {
                cleared: false,
                visible,
                clear_samples,
                elapsed,
            };
        }
        cx.background_executor()
            .timer(COMPOSITOR_SAMPLE_INTERVAL)
            .await;
    }
}

pub use platform::{
    capture_focus_return, compositor_active, configure_framed_key_panel,
    configure_keepalive_window, configure_overlay_window, configure_pinned_window,
    configure_popup_window, disable_window_shadow, dump_ghost_windows, focus_window_by_title,
    grab_escape, grab_keyboard, hide_for_capture, hide_invisible, hide_unmapped,
    hide_window_by_title, hide_windows_by_title_prefix, hold_input, input_held, join_all_spaces,
    make_override_redirect, park_window_by_title, pinned_window_kind, pointer_on_window_by_title,
    pointer_over_window_by_title, prepare_window_reveal_by_title, present_topmost,
    register_native_display, release_focus_by_title, release_input, release_keyboard,
    reposition_window_by_title, restore_composite, set_focus_return, set_input_region_by_title,
    set_override_redirect_by_title, set_unmap_hide, set_window_type_dock_by_title,
    show_toast_window_by_title, show_window_by_title, show_window_interactive_by_title,
    show_window_passive_by_title, sync_window_layout, sync_window_layout_by_title,
    visible_windows_by_title_prefix, wait_until_behind, watch_input, window_backing_scale,
    window_bounds_primary_anchored, window_geometry_session, window_holds_input_focus,
    window_position_by_title, window_presentation_is_normal_by_title,
    window_refuses_activation_by_title, work_area_within, EscapeGrab, InputWatch,
    WindowGeometrySession,
};

const ENV_GHOST_OPACITY: &str = "QOL_TRAY_GHOST_OPACITY";
const ENV_GHOST_COLOR: &str = "QOL_TRAY_GHOST_COLOR";

static PRESENTATION_LOCK: Mutex<()> = Mutex::new(());

static FRAMED_WINDOWS_JOIN_DOCK: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

pub fn keep_framed_windows_in_dock() {
    FRAMED_WINDOWS_JOIN_DOCK.store(true, std::sync::atomic::Ordering::Relaxed);
}

pub fn framed_windows_join_dock() -> bool {
    FRAMED_WINDOWS_JOIN_DOCK.load(std::sync::atomic::Ordering::Relaxed)
}

pub(crate) fn presentation_guard() -> MutexGuard<'static, ()> {
    PRESENTATION_LOCK.lock()
}

pub(crate) fn reassert_if_current(
    gen: &AtomicU64,
    commit_gen: u64,
    show: impl FnOnce() -> bool,
) -> Option<bool> {
    let _presentation = presentation_guard();
    if gen.load(Ordering::SeqCst) != commit_gen {
        return None;
    }
    Some(show())
}

const FOCUS_REASSERT_DELAYS_MS: &[u64] = &[0, 30, 30, 30, 30, 30, 30, 30, 30, 60, 300];
const FOCUS_HELD_STREAK_STOP: u32 = 4;
const FOCUS_SETTLE_WINDOW: Duration = Duration::from_millis(180);

pub fn reassert_focus_until_held(
    title: &str,
    gen: &'static std::sync::atomic::AtomicU64,
    commit_gen: u64,
) {
    reassert_focus_until_held_with(
        Arc::new(Mutex::new(title.to_string())),
        gen,
        commit_gen,
        show_window_by_title,
    );
}

pub(crate) fn read_title(title: &Mutex<String>) -> String {
    title.lock().clone()
}

pub(crate) fn reassert_focus_until_held_with(
    title: Arc<Mutex<String>>,
    gen: &'static std::sync::atomic::AtomicU64,
    commit_gen: u64,
    show: fn(&str) -> bool,
) {
    if !crate::platform::should_poll_focus() {
        return;
    }
    let assert_shared = title.clone();
    let mut held_streak = 0u32;
    let started = Instant::now();
    crate::platform::spawn_reassert_driver(
        gen,
        commit_gen,
        FOCUS_REASSERT_DELAYS_MS,
        move || {
            let poll_title = read_title(&title);
            if crate::focus_priority::must_yield() {
                qol_runtime::probe!("FOCUS_REASSERT", "title={poll_title} step=yielded");
                return crate::platform::ReassertStep::Stop;
            }
            let focused = window_holds_input_focus(&poll_title) == Some(true);
            let visible = focused || visible_windows_by_title_prefix(&poll_title) != 0;
            let step = focus_reassert_step(&mut held_streak, focused, visible, started.elapsed());
            if focused {
                if step == crate::platform::ReassertStep::Stop {
                    qol_runtime::probe!("FOCUS_REASSERT", "title={poll_title} step=held");
                    return step;
                }
                qol_runtime::probe!(
                    "FOCUS_REASSERT",
                    "title={poll_title} step=holding streak={held_streak}"
                );
                return step;
            }
            if step == crate::platform::ReassertStep::Stop {
                qol_runtime::probe!("FOCUS_REASSERT", "title={poll_title} step=hidden");
            }
            step
        },
        move || {
            let assert_title = read_title(&assert_shared);
            let Some(shown) = reassert_if_current(gen, commit_gen, || show(&assert_title)) else {
                qol_runtime::probe!("FOCUS_REASSERT", "title={assert_title} step=dismissed");
                return;
            };
            #[cfg(not(debug_assertions))]
            let _ = shown;
            platform::reassert_focus_while_current(assert_title.clone(), gen, commit_gen);
            qol_runtime::probe!(
                "FOCUS_REASSERT",
                "title={assert_title} step=reassert shown={shown}"
            );
        },
    );
}

fn focus_reassert_step(
    held_streak: &mut u32,
    focused: bool,
    visible: bool,
    elapsed: Duration,
) -> crate::platform::ReassertStep {
    if focused {
        *held_streak = held_streak.saturating_add(1);
        if *held_streak >= FOCUS_HELD_STREAK_STOP && elapsed >= FOCUS_SETTLE_WINDOW {
            return crate::platform::ReassertStep::Stop;
        }
        return crate::platform::ReassertStep::Settled;
    }
    *held_streak = 0;
    if !visible {
        return crate::platform::ReassertStep::Stop;
    }
    crate::platform::ReassertStep::Reassert
}

pub fn set_ghost_debug(opacity: Option<f32>, color_hex: Option<&str>) {
    let runtime = load_gpui_runtime_config();
    let opacity = ghost_opacity_env().or(runtime.ghost_opacity).or(opacity);
    let runtime_color = runtime.ghost_debug_color;
    let env_color = ghost_color_env();
    let color_hex = env_color
        .as_deref()
        .or(runtime_color.as_deref())
        .or(color_hex);
    platform::set_ghost_debug(opacity, color_hex);
}

fn ghost_opacity_env() -> Option<f32> {
    std::env::var(ENV_GHOST_OPACITY)
        .ok()
        .and_then(|raw| raw.trim().parse::<f32>().ok())
}

fn ghost_color_env() -> Option<String> {
    std::env::var(ENV_GHOST_COLOR).ok()
}

thread_local! {
    static CHANGE_REASON: RefCell<String> = const { RefCell::new(String::new()) };
}

pub(crate) fn change_reason() -> String {
    CHANGE_REASON.with(|cell| {
        let reason = cell.borrow();
        if reason.is_empty() {
            "?".to_string()
        } else {
            reason.clone()
        }
    })
}

pub struct ReasonScope(String);

pub fn reason_scope(reason: impl Into<String>) -> ReasonScope {
    let reason = reason.into();
    ReasonScope(CHANGE_REASON.with(|cell| std::mem::replace(&mut *cell.borrow_mut(), reason)))
}

impl Drop for ReasonScope {
    fn drop(&mut self) {
        CHANGE_REASON.with(|cell| *cell.borrow_mut() = std::mem::take(&mut self.0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_live_focus_generation_still_reasserts() {
        static LIVE_GENERATION: AtomicU64 = AtomicU64::new(7);
        let mut shown = false;

        let outcome = reassert_if_current(&LIVE_GENERATION, 7, || {
            shown = true;
            true
        });

        assert_eq!(outcome, Some(true));
        assert!(shown);
    }

    #[test]
    fn focus_reassert_delays_cover_the_settling_window_densely() {
        let mut elapsed = 0;
        let actual: Vec<u64> = FOCUS_REASSERT_DELAYS_MS
            .iter()
            .map(|delay| {
                elapsed += delay;
                elapsed
            })
            .collect();
        assert_eq!(actual, [0, 30, 60, 90, 120, 150, 180, 210, 240, 300, 600]);
    }

    #[test]
    fn focus_reassert_does_not_settle_before_the_wm_window() {
        let mut held_streak = 0;
        for elapsed_ms in [0, 30, 60, 90, 120, 150] {
            assert_eq!(
                focus_reassert_step(
                    &mut held_streak,
                    true,
                    true,
                    Duration::from_millis(elapsed_ms),
                ),
                crate::platform::ReassertStep::Settled
            );
        }
        assert_eq!(
            focus_reassert_step(&mut held_streak, true, true, Duration::from_millis(180),),
            crate::platform::ReassertStep::Stop
        );
    }

    #[test]
    fn focus_reassert_requires_a_new_held_streak_after_a_steal() {
        let mut held_streak = 3;
        assert_eq!(
            focus_reassert_step(&mut held_streak, false, true, Duration::from_millis(120),),
            crate::platform::ReassertStep::Reassert
        );
        for elapsed_ms in [150, 180, 210] {
            assert_eq!(
                focus_reassert_step(
                    &mut held_streak,
                    true,
                    true,
                    Duration::from_millis(elapsed_ms),
                ),
                crate::platform::ReassertStep::Settled
            );
        }
        assert_eq!(
            focus_reassert_step(&mut held_streak, true, true, Duration::from_millis(240),),
            crate::platform::ReassertStep::Stop
        );
    }
}
