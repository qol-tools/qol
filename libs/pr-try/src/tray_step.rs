use crate::{RestartsTray, State, Try};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TrayStep {
    Stays,
    Starts,
    ComesBack,
}

pub fn update_try(state: &State) -> Option<Try> {
    Some(Try {
        number: state.pull_request?,
        keep_tray: state.tray.is_none(),
    })
}

pub(crate) fn refusal(request: Try, state: &State, build_runs: bool) -> Option<RestartsTray> {
    (request.keep_tray && build_runs && state.tray.is_some()).then(|| RestartsTray::Running {
        tried: request.number,
        running: state.pull_request.unwrap_or(request.number),
    })
}

pub(crate) fn step(
    request: Try,
    carries_tray: bool,
    state: &State,
) -> Result<TrayStep, RestartsTray> {
    match (carries_tray, state.tray.is_some()) {
        (true, _) if request.keep_tray => Err(RestartsTray::Carries(request.number)),
        (true, _) => Ok(TrayStep::Starts),
        (false, true) => Ok(TrayStep::ComesBack),
        (false, false) => Ok(TrayStep::Stays),
    }
}
