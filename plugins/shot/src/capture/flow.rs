use std::time::Duration;

use qol_log::incident::{Flow, Miss};

use super::space::CaptureKind;

pub(crate) const SCREENSHOT: &str = "screenshot";
pub(crate) const RECORDING: &str = "recording";
pub(crate) const UI_THREAD: &str = "ui-thread";

pub(crate) const SELECTOR_DRAWN: &str = "selector-drawn";
pub(crate) const PREVIEW_DRAWN: &str = "preview-drawn";
pub(crate) const FILE_SAVED: &str = "file-saved";
const BEAT: &str = "beat";

const SELECTOR_BUDGET: Duration = Duration::from_secs(3);
const PREVIEW_BUDGET: Duration = Duration::from_secs(2);
const FILE_BUDGET: Duration = Duration::from_secs(5);
const BEAT_BUDGET: Duration = Duration::from_secs(5);
pub(crate) const BEAT_INTERVAL: Duration = Duration::from_secs(1);

pub(crate) fn start(kind: CaptureKind, selects: bool) -> Flow {
    let flow = qol_log::incident::start_with_heal(name(kind), restart);
    if selects {
        flow.expect(SELECTOR_DRAWN, SELECTOR_BUDGET);
    }
    flow
}

pub(crate) fn area_chosen(flow: Flow) {
    flow.reached(SELECTOR_DRAWN);
    if flow.name() == SCREENSHOT {
        flow.expect(PREVIEW_DRAWN, PREVIEW_BUDGET);
        flow.expect(FILE_SAVED, FILE_BUDGET);
    }
}

pub(crate) fn selector_drawn(kind: CaptureKind) {
    qol_log::incident::reached(name(kind), SELECTOR_DRAWN);
}

pub(crate) fn preview_drawn() {
    qol_log::incident::reached(SCREENSHOT, PREVIEW_DRAWN);
}

pub(crate) fn preview_unavailable(flow: Flow) {
    flow.reached(PREVIEW_DRAWN);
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

fn name(kind: CaptureKind) -> &'static str {
    match kind {
        CaptureKind::Screenshot => SCREENSHOT,
        CaptureKind::Recording => RECORDING,
    }
}

fn restart(miss: &Miss) {
    if miss.step == PREVIEW_DRAWN {
        qol_log::incident::wait_reached(SCREENSHOT, FILE_SAVED, FILE_BUDGET);
    }
    qol_runtime::probe!(
        "SHOT_HEAL",
        "action=restart flow={} step={}",
        miss.flow,
        miss.step
    );
    qol_log::incident::restart_process();
}
