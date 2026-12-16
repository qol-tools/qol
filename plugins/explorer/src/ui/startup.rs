use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use qol_log::incident::Flow;

const FLOW: &str = "explorer-open";
const TAG: &str = "EXPLORER_OPEN";
const APP_READY: &str = "app-ready";
const WINDOW_OPENED: &str = "window-opened";
const LISTED: &str = "listed";
const DRAWN: &str = "drawn";
const REVEALED: &str = "revealed";
const REVEAL_BUDGET: Duration = Duration::from_secs(5);

struct Opening {
    began: Instant,
    flow: Flow,
    listed: AtomicBool,
    drawn: AtomicBool,
    revealed: AtomicBool,
}

static OPENING: OnceLock<Opening> = OnceLock::new();

pub(super) fn begin() {
    let opening = OPENING.get_or_init(|| Opening {
        began: Instant::now(),
        flow: qol_log::incident::start(FLOW),
        listed: AtomicBool::new(false),
        drawn: AtomicBool::new(false),
        revealed: AtomicBool::new(false),
    });
    opening.flow.expect(REVEALED, REVEAL_BUDGET);
    qol_runtime::probe!(TAG, "phase=start pid={}", std::process::id());
}

pub(super) fn app_ready() {
    step(APP_READY, "");
}

pub(super) fn window_opened() {
    step(WINDOW_OPENED, "");
}

pub(super) fn window_failed(error: &anyhow::Error) {
    let Some(opening) = OPENING.get() else {
        return;
    };
    opening.flow.cancel();
    log::error!(
        "the Explorer window did not open after {} ms: {error:#}",
        opening.began.elapsed().as_millis()
    );
}

pub(super) fn listed(entries: usize, failed: bool) {
    let Some(opening) = OPENING.get() else {
        return;
    };
    if !opening.listed.swap(true, Ordering::Relaxed) {
        step(LISTED, &format!(" entries={entries} failed={failed}"));
    }
}

pub(super) fn drawn(visible: bool) {
    let Some(opening) = OPENING.get() else {
        return;
    };
    if opening.revealed.load(Ordering::Relaxed) {
        return;
    }
    if !opening.drawn.swap(true, Ordering::Relaxed) {
        step(DRAWN, "");
    }
    if visible && !opening.revealed.swap(true, Ordering::Relaxed) {
        step(REVEALED, "");
        log::info!(
            "window shown {} ms after Explorer started",
            opening.began.elapsed().as_millis()
        );
    }
}

fn step(name: &'static str, detail: &str) {
    let Some(opening) = OPENING.get() else {
        return;
    };
    opening.flow.reached(name);
    qol_runtime::probe!(
        TAG,
        "phase={name} ms={}{detail}",
        opening.began.elapsed().as_millis()
    );
}
