use super::super::Diagnosis;

pub(crate) fn diagnosis() -> Diagnosis {
    Diagnosis {
        summary: "compositor frame sync is an X11 desktop concern; nothing to check here".into(),
        remedy: None,
    }
}

pub(crate) fn spawn_startup_report() {}

pub(crate) fn recheck_after_monitor_change() {}

pub(crate) fn release_on_exit() {}
