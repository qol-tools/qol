use std::time::{Duration, Instant};

use qol_log::incident::Flow;

use super::browse::Listed;
use crate::activity::{self, Phases, Window};

const FLOW: &str = "explorer-open";
const TAG: &str = "EXPLORER_OPEN";
const APP_READY: &str = "app-ready";
const WINDOW_OPENED: &str = "window-opened";
const LISTED: &str = "listed";
const DRAWN: &str = "drawn";
const REVEALED: &str = "revealed";
const REVEAL_BUDGET: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    Cold,
    KeptReady,
}

pub struct Timing {
    began: Instant,
    origin: Origin,
    flow: Flow,
    window: Option<Window>,
    app_ready: Option<u64>,
    window_opened: Option<u64>,
    listed: Option<u64>,
    drawn: Option<u64>,
    revealed: bool,
}

impl Timing {
    pub fn begin(began: Instant, origin: Origin) -> Self {
        let flow = qol_log::incident::start(FLOW);
        flow.expect(REVEALED, REVEAL_BUDGET);
        qol_runtime::probe!(
            TAG,
            "phase=start pid={} kept_ready={}",
            std::process::id(),
            origin == Origin::KeptReady
        );
        Self {
            began,
            origin,
            flow,
            window: None,
            app_ready: None,
            window_opened: None,
            listed: None,
            drawn: None,
            revealed: false,
        }
    }

    pub fn elapsed_ms(&self) -> u64 {
        ms_between(self.began, Instant::now())
    }

    pub(super) fn in_window(&mut self, window: Window) {
        self.window = Some(window);
    }

    pub(super) fn app_ready(&mut self) {
        if self.app_ready.is_none() {
            self.app_ready = Some(self.step(APP_READY, Instant::now(), ""));
        }
    }

    pub(super) fn window_opened(&mut self) {
        if self.window_opened.is_none() {
            self.window_opened = Some(self.step(WINDOW_OPENED, Instant::now(), ""));
        }
    }

    pub(super) fn listed(&mut self, listed: Listed) {
        if self.listed.is_some() {
            return;
        }
        let detail = format!(" entries={} failed={}", listed.entries, listed.failed);
        self.listed = Some(self.step(LISTED, listed.at, &detail));
    }

    pub(super) fn drawn(&mut self, visible: bool) -> bool {
        if self.revealed {
            return true;
        }
        if self.drawn.is_none() {
            self.drawn = Some(self.step(DRAWN, Instant::now(), ""));
        }
        if !visible {
            return false;
        }
        let shown_ms = self.step(REVEALED, Instant::now(), "");
        self.revealed = true;
        let phases = Phases {
            app_ready_ms: self.app_ready,
            window_ms: self.window_opened,
            listed_ms: self.listed,
            drawn_ms: self.drawn,
            shown_ms,
            kept_ready: self.origin == Origin::KeptReady,
        };
        if let Some(window) = self.window {
            activity::opened(window, phases);
        }
        log::info!("window shown {shown_ms} ms after {}", self.began_by());
        true
    }

    fn began_by(&self) -> &'static str {
        match self.origin {
            Origin::Cold => "Explorer started",
            Origin::KeptReady => "it was asked for, kept ready",
        }
    }

    fn step(&self, name: &'static str, at: Instant, detail: &str) -> u64 {
        let ms = ms_between(self.began, at);
        self.flow.reached(name);
        qol_runtime::probe!(
            TAG,
            "phase={name} ms={ms} window={}{detail}",
            self.window.map_or(0, Window::number)
        );
        ms
    }
}

impl Drop for Timing {
    fn drop(&mut self) {
        if !self.revealed {
            self.flow.cancel();
        }
    }
}

fn ms_between(began: Instant, at: Instant) -> u64 {
    u64::try_from(at.saturating_duration_since(began).as_millis()).unwrap_or(u64::MAX)
}
