use std::time::{Duration, Instant};

use qol_log::incident::{Flow, Miss};

use super::space::CaptureKind;

pub(crate) const SCREENSHOT: &str = "screenshot";
pub(crate) const RECORDING: &str = "recording";
pub(crate) const UI_THREAD: &str = "ui-thread";
const RENDER: &str = "render";

pub(crate) const SELECTOR_DRAWN: &str = "selector-drawn";
pub(crate) const AREA_CHOSEN: &str = "area-chosen";
pub(crate) const PREVIEW_DRAWN: &str = "preview-drawn";
pub(crate) const FILE_SAVED: &str = "file-saved";
const BEAT: &str = "beat";
const FRAME_SHOWN: &str = "frame-shown";

const SELECTOR_BUDGET: Duration = Duration::from_secs(3);
const PREVIEW_BUDGET: Duration = Duration::from_secs(2);
const SAVE_GRACE: Duration = Duration::from_secs(30);
const BEAT_BUDGET: Duration = Duration::from_secs(5);
pub(crate) const BEAT_INTERVAL: Duration = Duration::from_secs(1);
const RENDER_RAISE_EVERY: Duration = Duration::from_secs(10 * 60);

pub(crate) fn start(kind: CaptureKind, selects: bool) -> Flow {
    let flow = qol_log::incident::start_with_heal(name(kind), restart);
    if selects {
        flow.expect(SELECTOR_DRAWN, SELECTOR_BUDGET);
    }
    flow
}

pub(crate) fn area_chosen(flow: Flow) {
    flow.reached(SELECTOR_DRAWN);
    flow.reached(AREA_CHOSEN);
}

pub(crate) fn selector_drawn(kind: CaptureKind) {
    qol_log::incident::reached(name(kind), SELECTOR_DRAWN);
}

pub(crate) fn preview_presented(flow: Flow) {
    flow.expect(PREVIEW_DRAWN, PREVIEW_BUDGET);
}

pub(crate) fn preview_drawn() {
    qol_log::incident::reached(SCREENSHOT, PREVIEW_DRAWN);
}

pub(crate) fn file_saved() {
    qol_log::incident::reached(SCREENSHOT, FILE_SAVED);
}

pub(crate) fn start_ui_heartbeat() -> Flow {
    let flow = qol_log::incident::start_with_heal(UI_THREAD, restart);
    beat(flow);
    flow
}

pub(crate) fn beat(flow: Flow) {
    flow.expect(BEAT, BEAT_BUDGET);
}

pub(crate) struct UnpresentedFrames {
    seen: u64,
    raised_at: Option<Instant>,
}

impl UnpresentedFrames {
    pub(crate) fn new() -> Self {
        Self {
            seen: gpui::unpresented_frames(),
            raised_at: None,
        }
    }

    pub(crate) fn check(&mut self) {
        let now = Instant::now();
        if !raise_due(self.raised_at, now) {
            return;
        }
        let frames = gpui::unpresented_frames();
        if let Some(what) = unpresented_since(self.seen, frames) {
            self.raised_at = Some(now);
            qol_log::incident::raise(RENDER, FRAME_SHOWN, what, restart);
        }
        self.seen = frames;
    }
}

fn raise_due(raised_at: Option<Instant>, now: Instant) -> bool {
    raised_at.is_none_or(|raised_at| now.duration_since(raised_at) >= RENDER_RAISE_EVERY)
}

fn unpresented_since(seen: u64, now: u64) -> Option<String> {
    let frames = now.checked_sub(seen).filter(|frames| *frames > 0)?;
    Some(format!(
        "{frames} frames were not shown because a window's swapchain stayed out of date after it was rebuilt"
    ))
}

fn name(kind: CaptureKind) -> &'static str {
    match kind {
        CaptureKind::Screenshot => SCREENSHOT,
        CaptureKind::Recording => RECORDING,
    }
}

fn restart(miss: &Miss) {
    if qol_log::incident::has_reached(SCREENSHOT, AREA_CHOSEN) {
        qol_log::incident::wait_reached(SCREENSHOT, FILE_SAVED, SAVE_GRACE);
    }
    crate::capture::recording::stop_recording_for_daemon_exit();
    qol_runtime::probe!(
        "SHOT_HEAL",
        "action=restart flow={} step={}",
        miss.flow,
        miss.step
    );
    qol_log::incident::restart_process();
}

#[cfg(test)]
mod tests {
    use super::{raise_due, unpresented_since, RENDER_RAISE_EVERY};
    use std::time::{Duration, Instant};

    #[test]
    fn a_render_incident_is_raised_once_per_raise_period() {
        let raised_at = Instant::now();
        let cases = [
            (None, Duration::ZERO, true),
            (Some(raised_at), Duration::ZERO, false),
            (Some(raised_at), Duration::from_secs(1), false),
            (
                Some(raised_at),
                RENDER_RAISE_EVERY - Duration::from_millis(1),
                false,
            ),
            (Some(raised_at), RENDER_RAISE_EVERY, true),
        ];
        for (raised, after, expected) in cases {
            assert_eq!(
                raise_due(raised, raised_at + after),
                expected,
                "{raised:?} {after:?}"
            );
        }
    }

    #[test]
    fn only_new_unpresented_frames_are_an_incident() {
        let cases = [
            (0, 0, None),
            (7, 7, None),
            (7, 6, None),
            (0, 1, Some(1)),
            (7, 170, Some(163)),
        ];
        for (seen, now, frames) in cases {
            let what = unpresented_since(seen, now);
            assert_eq!(what.is_some(), frames.is_some(), "{seen} {now}");
            if let (Some(what), Some(frames)) = (what, frames) {
                assert!(what.starts_with(&format!("{frames} frames ")), "{what}");
            }
        }
    }
}
