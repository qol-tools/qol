mod platform;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Diagnosis {
    pub(crate) summary: String,
    pub(crate) remedy: Option<String>,
}

pub(crate) fn diagnosis() -> Diagnosis {
    platform::diagnosis()
}

pub fn spawn_startup_report() {
    platform::spawn_startup_report();
}

pub fn recheck_after_monitor_change() {
    platform::recheck_after_monitor_change();
}

pub fn release_on_exit() {
    platform::release_on_exit();
}
