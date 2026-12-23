#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Launch {
    Dispatcher,
    Resident,
    Cli,
}

pub const RESIDENT_COMMAND: &str = "resident";

pub fn launch(args: &[String], daemon_spawn: bool, dispatched: bool) -> Launch {
    match args {
        [] if daemon_spawn => Launch::Dispatcher,
        [command] if command == RESIDENT_COMMAND && dispatched => Launch::Resident,
        _ => Launch::Cli,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CliOpen {
    InProcess,
    AskDispatcher,
}

pub fn cli_open(dispatched: bool, keep_ready: bool) -> CliOpen {
    if dispatched || !keep_ready {
        return CliOpen::InProcess;
    }
    CliOpen::AskDispatcher
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resident {
    Absent,
    Starting,
    Ready,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    Forward,
    Cold,
    ColdWhileStarting,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OpenPlan {
    pub route: Route,
    pub start: bool,
}

pub fn plan_open(keep_ready: bool, resident: Resident) -> OpenPlan {
    let (route, start) = match (keep_ready, resident) {
        (false, _) => (Route::Cold, false),
        (true, Resident::Ready) => (Route::Forward, false),
        (true, Resident::Starting) => (Route::ColdWhileStarting, false),
        (true, Resident::Absent) => (Route::ColdWhileStarting, true),
    };
    OpenPlan { route, start }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reload {
    Start,
    Forward,
    Retire,
    Nothing,
}

pub fn plan_reload(keep_ready: bool, resident: Resident) -> Reload {
    match (keep_ready, resident) {
        (true, Resident::Absent) => Reload::Start,
        (true, Resident::Starting | Resident::Ready) => Reload::Forward,
        (false, Resident::Absent) => Reload::Nothing,
        (false, Resident::Starting | Resident::Ready) => Reload::Retire,
    }
}

pub fn restart_after_exit(keep_ready: bool, was_ready: bool) -> bool {
    keep_ready && was_ready
}
