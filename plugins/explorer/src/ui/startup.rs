use std::sync::OnceLock;
use std::time::{Duration, Instant};

use qol_log::incident::Flow;

use crate::activity::{self, Phases};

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
    app_ready: OnceLock<u64>,
    window_opened: OnceLock<u64>,
    listed: OnceLock<u64>,
    drawn: OnceLock<u64>,
    revealed: OnceLock<u64>,
}

impl Opening {
    fn elapsed_ms(&self) -> u64 {
        u64::try_from(self.began.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    fn step(&self, reached: &OnceLock<u64>, name: &'static str, detail: &str) -> Option<u64> {
        let ms = self.elapsed_ms();
        reached.set(ms).ok()?;
        self.flow.reached(name);
        qol_runtime::probe!(TAG, "phase={name} ms={ms}{detail}");
        Some(ms)
    }

    fn phases(&self, shown_ms: u64) -> Phases {
        Phases {
            app_ready_ms: self.app_ready.get().copied(),
            window_ms: self.window_opened.get().copied(),
            listed_ms: self.listed.get().copied(),
            drawn_ms: self.drawn.get().copied(),
            shown_ms,
        }
    }
}

static OPENING: OnceLock<Opening> = OnceLock::new();

pub(super) fn begin() {
    let opening = OPENING.get_or_init(|| Opening {
        began: Instant::now(),
        flow: qol_log::incident::start(FLOW),
        app_ready: OnceLock::new(),
        window_opened: OnceLock::new(),
        listed: OnceLock::new(),
        drawn: OnceLock::new(),
        revealed: OnceLock::new(),
    });
    opening.flow.expect(REVEALED, REVEAL_BUDGET);
    qol_runtime::probe!(TAG, "phase=start pid={}", std::process::id());
}

pub(super) fn app_ready() {
    if let Some(opening) = OPENING.get() {
        opening.step(&opening.app_ready, APP_READY, "");
    }
}

pub(super) fn window_opened() {
    if let Some(opening) = OPENING.get() {
        opening.step(&opening.window_opened, WINDOW_OPENED, "");
    }
}

pub(super) fn window_failed(error: &anyhow::Error) {
    let Some(opening) = OPENING.get() else {
        return;
    };
    opening.flow.cancel();
    log::error!(
        "the Explorer window did not open after {} ms: {error:#}",
        opening.elapsed_ms()
    );
}

pub(super) fn listed(entries: usize, failed: bool) {
    let Some(opening) = OPENING.get() else {
        return;
    };
    if opening.listed.get().is_some() {
        return;
    }
    opening.step(
        &opening.listed,
        LISTED,
        &format!(" entries={entries} failed={failed}"),
    );
}

pub(super) fn drawn(visible: bool) {
    let Some(opening) = OPENING.get() else {
        return;
    };
    if opening.revealed.get().is_some() {
        return;
    }
    opening.step(&opening.drawn, DRAWN, "");
    if !visible {
        return;
    }
    let Some(shown_ms) = opening.step(&opening.revealed, REVEALED, "") else {
        return;
    };
    activity::opened(opening.phases(shown_ms));
    log::info!("window shown {shown_ms} ms after Explorer started");
}
