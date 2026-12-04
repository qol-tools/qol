mod heal;
mod login_config;
mod model;
mod nvidia_settings;
mod probe;

use super::super::Diagnosis;
use model::{classify, Probe, Verdict};
use qol_host_fixes::heal::Trigger;
use qol_runtime::protocol::RuntimeEventKind;
use std::time::Duration;

const COMPOSITOR_SETTLE_ATTEMPTS: u32 = 12;
const COMPOSITOR_SETTLE_STEP: Duration = Duration::from_secs(5);

pub(crate) fn diagnosis() -> Diagnosis {
    match classify(&probe::probe()) {
        Verdict::NotApplicable(reason) => Diagnosis {
            summary: reason.to_string(),
            remedy: None,
        },
        Verdict::Healthy(summary) => Diagnosis {
            summary,
            remedy: None,
        },
        Verdict::Capped(finding) => Diagnosis {
            summary: finding.summary(),
            remedy: Some(finding.remedy_text()),
        },
    }
}

pub(crate) fn spawn_startup_report() {
    std::thread::spawn(|| {
        heal::recover_after_unclean_exit();
        heal::run(settled_probe(), Trigger::Startup);
    });
}

pub(crate) fn recheck_after_monitor_change() {
    std::thread::spawn(|| {
        heal::run(
            probe::probe(),
            Trigger::Event(RuntimeEventKind::MonitorsChanged),
        );
    });
}

pub(crate) fn release_on_exit() {
    heal::release_on_exit();
}

fn settled_probe() -> Probe {
    let mut probe = probe::probe();
    if !probe::nvidia_x11_session() {
        return probe;
    }
    for _ in 1..COMPOSITOR_SETTLE_ATTEMPTS {
        if compositor_on_nvidia_gl(&probe) {
            break;
        }
        std::thread::sleep(COMPOSITOR_SETTLE_STEP);
        probe = probe::probe();
    }
    probe
}

fn compositor_on_nvidia_gl(probe: &Probe) -> bool {
    probe
        .compositor
        .as_ref()
        .is_some_and(|compositor| compositor.nvidia_gl)
}
