use std::path::PathBuf;
use std::sync::Arc;

use qol_host_defaults::xdg::{desktops_from, XdgDirs};
use qol_platform::{LinuxDisplayBackend, Os};

use crate::capture_path::{
    Cursor, DisplayChanges, Frames, PathError, PickTrace, Picker, Portal, Provider, Refusal,
    Report, Session, Share, ShareEnded, Shims,
};

use backends::x11_pixmap::capture::CursorMode;
use backends::x11_pixmap::pipewire::{self, StreamError};
use backends::x11_pixmap::{portal, route};

mod backends;
mod probe;

const CURRENT_DESKTOP: &str = "XDG_CURRENT_DESKTOP";

impl From<StreamError> for PathError {
    fn from(error: StreamError) -> Self {
        PathError::Fault(error.to_string())
    }
}

pub(crate) fn report() -> Report {
    decide(session(), &other_backends(), route::claimed())
}

trait RouteSteps {
    fn apply(&self) -> Result<(), PathError>;
    fn verify(&self) -> Result<(), PathError>;
    fn restore(&self) -> Result<(), PathError>;
}

struct PortalRoute;

impl RouteSteps for PortalRoute {
    fn apply(&self) -> Result<(), PathError> {
        route::apply()
    }

    fn verify(&self) -> Result<(), PathError> {
        route::verify()
    }

    fn restore(&self) -> Result<(), PathError> {
        route::restore()
    }
}

pub(crate) fn claim(shims: &dyn Shims) -> Result<(), PathError> {
    if let Some(refusal) = refusal() {
        return Err(PathError::Refused(refusal));
    }
    claim_steps(shims, &PortalRoute)
}

fn claim_steps(shims: &dyn Shims, route: &dyn RouteSteps) -> Result<(), PathError> {
    match route.apply() {
        Ok(()) => {}
        Err(PathError::Refused(Refusal::Owned)) => {
            return Err(PathError::Refused(Refusal::Owned));
        }
        Err(error) => return Err(undo_claim(shims, route, error)),
    }
    route
        .verify()
        .and_then(|()| shims.install_shims())
        .map_err(|error| undo_claim(shims, route, error))
}

pub(crate) fn release(shims: &dyn Shims) -> Result<(), PathError> {
    route::own()?;
    let removed = shims.remove_shims();
    let restored = if keeps_route(shims.running_on_path()) {
        Ok(())
    } else {
        route::restore()
    };
    match (removed, restored) {
        (Err(shims), Err(route)) => Err(PathError::Route(format!("{shims}. {route}"))),
        (result, Ok(())) | (Ok(()), result) => result,
    }
}

pub(crate) fn refusal() -> Option<Refusal> {
    let session = session();
    let backends = other_backends();
    let report = decide(session, &backends, route::claimed());
    refuse(session, &backends, &report, route::refusal)
}

fn undo_claim(shims: &dyn Shims, route: &dyn RouteSteps, error: PathError) -> PathError {
    if let Err(shim_error) = shims.remove_shims() {
        log::warn!("the start shims could not be removed after a failed claim: {shim_error}");
    }
    if let Err(route_error) = route.restore() {
        log::warn!("the portal route could not be taken away after a failed claim: {route_error}");
    }
    error
}

fn keeps_route(running: Result<Vec<u32>, PathError>) -> bool {
    match running {
        Ok(pids) if pids.is_empty() => false,
        Ok(pids) => {
            log::info!(
                "the portal route stays while {} app(s) started on the path still run",
                pids.len()
            );
            true
        }
        Err(error) => {
            log::warn!(
                "whether an app started on the path still runs is unknown, so the portal route \
                 is taken away: {error}"
            );
            false
        }
    }
}

fn refuse(
    session: Session,
    backends: &Result<Vec<String>, String>,
    report: &Report,
    route: impl FnOnce() -> Option<Refusal>,
) -> Option<Refusal> {
    if session != Session::X11 {
        return Some(Refusal::NotX11(session));
    }
    match backends {
        Err(reason) => return Some(Refusal::Unreadable(reason.clone())),
        Ok(found) if !found.is_empty() => return Some(Refusal::OtherBackend(found.clone())),
        Ok(_) => {}
    }
    if let Some(reason) = unsupported(report) {
        return Some(Refusal::Unsupported(reason));
    }
    route()
}

fn unsupported(report: &Report) -> Option<String> {
    match (&report.provider, &report.frames) {
        (Provider::None | Provider::Qol, Frames::Memory | Frames::OnCard) => None,
        (_, Frames::Unknown(reason)) => Some(reason.clone()),
        (provider, frames) => Some(format!(
            "the report says {provider:?} provides frames that arrive as {frames:?}"
        )),
    }
}

pub(crate) fn serve(
    picker: Arc<dyn Picker>,
    changes: Box<dyn DisplayChanges>,
    ended: ShareEnded,
) -> Result<Portal, PathError> {
    portal::serve(picker, changes, ended)
}

pub(crate) fn stream(
    share: &Share,
    trace: Option<PickTrace>,
    on_node: &mut dyn FnMut(u32),
) -> Result<(), PathError> {
    let cursor = match share.cursor {
        Cursor::Hidden => CursorMode::Hidden,
        Cursor::Embedded => CursorMode::Embedded,
    };
    pipewire::publish(&share.source, cursor, trace, on_node).map_err(PathError::from)
}

pub(crate) fn support() -> Result<&'static str, String> {
    Ok(Os::Linux.label())
}

pub(crate) fn session() -> Session {
    match qol_platform::linux_display_backend() {
        LinuxDisplayBackend::X11 => Session::X11,
        LinuxDisplayBackend::Wayland => Session::Wayland,
        LinuxDisplayBackend::Unknown => Session::Unknown,
    }
}

pub(crate) fn frontend_version() -> Result<String, String> {
    probe::frontend_version()
}

pub(crate) fn other_backends() -> Result<Vec<String>, String> {
    let dirs = xdg_dirs()?;
    probe::other_backends(
        &probe::portal_dirs(&dirs),
        &current_desktops(),
        portal::BUS_NAME,
    )
}

pub(crate) fn leftovers() -> Result<Vec<PathBuf>, String> {
    xdg_dirs().map(|dirs| probe::leftovers(&dirs))
}

fn xdg_dirs() -> Result<XdgDirs, String> {
    XdgDirs::from_env().ok_or_else(|| "the home folder is not set".to_string())
}

fn current_desktops() -> Vec<String> {
    std::env::var(CURRENT_DESKTOP)
        .map(|raw| desktops_from(&raw))
        .unwrap_or_default()
}

fn decide(
    session: Session,
    other_backends: &Result<Vec<String>, String>,
    claimed: Result<bool, PathError>,
) -> Report {
    match session {
        Session::Wayland => Report {
            provider: Provider::Host,
            frames: Frames::UnknownUntilStream,
        },
        Session::Unknown => Report {
            provider: Provider::None,
            frames: Frames::Unknown("the session type could not be read".into()),
        },
        Session::X11 => decide_x11(other_backends, claimed),
    }
}

fn decide_x11(
    other_backends: &Result<Vec<String>, String>,
    claimed: Result<bool, PathError>,
) -> Report {
    match (other_backends, claimed) {
        (Err(reason), _) => Report {
            provider: Provider::None,
            frames: Frames::Unknown(reason.clone()),
        },
        (Ok(found), _) if !found.is_empty() => Report {
            provider: Provider::Other,
            frames: Frames::UnknownUntilStream,
        },
        (Ok(_), Ok(true)) => Report {
            provider: Provider::Qol,
            frames: Frames::OnCard,
        },
        (Ok(_), Ok(false)) => Report {
            provider: Provider::None,
            frames: Frames::Memory,
        },
        (Ok(_), Err(error)) => Report {
            provider: Provider::None,
            frames: Frames::Unknown(format!("whether qol claimed the path: {error}")),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(provider: Provider, frames: Frames) -> Report {
        Report { provider, frames }
    }

    #[test]
    fn claiming_is_refused_with_the_first_reason_that_applies() {
        let none: Result<Vec<String>, String> = Ok(Vec::new());
        let other: Result<Vec<String>, String> = Ok(vec!["cast.portal".into()]);
        let unread: Result<Vec<String>, String> = Err("portals unreadable".into());
        let free = answer(Provider::None, Frames::Memory);
        let ours = answer(Provider::Qol, Frames::OnCard);
        let unknown = answer(Provider::None, Frames::Unknown("no claim record".into()));
        let host = answer(Provider::Host, Frames::UnknownUntilStream);
        let busy = Some(Refusal::Owned);
        let cases = [
            (
                Session::Wayland,
                &none,
                &free,
                None,
                Some(Refusal::NotX11(Session::Wayland)),
                false,
            ),
            (
                Session::Unknown,
                &none,
                &free,
                None,
                Some(Refusal::NotX11(Session::Unknown)),
                false,
            ),
            (
                Session::X11,
                &unread,
                &free,
                None,
                Some(Refusal::Unreadable("portals unreadable".into())),
                false,
            ),
            (
                Session::X11,
                &other,
                &free,
                busy.clone(),
                Some(Refusal::OtherBackend(vec!["cast.portal".into()])),
                false,
            ),
            (
                Session::X11,
                &none,
                &unknown,
                busy.clone(),
                Some(Refusal::Unsupported("no claim record".into())),
                false,
            ),
            (
                Session::X11,
                &none,
                &host,
                None,
                Some(Refusal::Unsupported(
                    "the report says Host provides frames that arrive as UnknownUntilStream".into(),
                )),
                false,
            ),
            (Session::X11, &none, &free, busy.clone(), busy.clone(), true),
            (Session::X11, &none, &free, None, None, true),
            (Session::X11, &none, &ours, None, None, true),
        ];
        for (session, backends, report, route, expected, asks_route) in cases {
            let asked = std::cell::Cell::new(false);
            let refusal = refuse(session, backends, report, || {
                asked.set(true);
                route.clone()
            });
            assert_eq!(
                refusal, expected,
                "session: {session:?} backends: {backends:?} report: {report:?}"
            );
            assert_eq!(
                asked.get(),
                asks_route,
                "the route is asked only when nothing else refused: {session:?} {report:?}"
            );
        }
    }

    struct Steps {
        log: std::cell::RefCell<Vec<&'static str>>,
        apply: Result<(), PathError>,
        verify: Result<(), PathError>,
        install: Result<(), PathError>,
    }

    impl Steps {
        fn new(
            apply: Result<(), PathError>,
            verify: Result<(), PathError>,
            install: Result<(), PathError>,
        ) -> Self {
            Self {
                log: std::cell::RefCell::new(Vec::new()),
                apply,
                verify,
                install,
            }
        }

        fn step(
            &self,
            name: &'static str,
            result: &Result<(), PathError>,
        ) -> Result<(), PathError> {
            self.log.borrow_mut().push(name);
            result.clone()
        }
    }

    impl RouteSteps for Steps {
        fn apply(&self) -> Result<(), PathError> {
            self.step("apply", &self.apply)
        }

        fn verify(&self) -> Result<(), PathError> {
            self.step("verify", &self.verify)
        }

        fn restore(&self) -> Result<(), PathError> {
            self.step("restore", &Ok(()))
        }
    }

    impl Shims for Steps {
        fn install_shims(&self) -> Result<(), PathError> {
            self.step("install", &self.install)
        }

        fn remove_shims(&self) -> Result<(), PathError> {
            self.step("remove", &Ok(()))
        }

        fn running_on_path(&self) -> Result<Vec<u32>, PathError> {
            Ok(Vec::new())
        }
    }

    fn claimed_with(steps: &Steps) -> (Result<(), PathError>, Vec<&'static str>) {
        let result = claim_steps(steps, steps);
        (result, steps.log.borrow().clone())
    }

    #[test]
    fn a_claim_that_succeeds_keeps_the_route_and_the_shims() {
        let (result, log) = claimed_with(&Steps::new(Ok(()), Ok(()), Ok(())));

        assert_eq!(result, Ok(()));
        assert_eq!(log, ["apply", "verify", "install"]);
    }

    #[test]
    fn shims_that_cannot_be_installed_take_the_route_away() {
        let held = PathError::Shims("another qol-performance daemon holds the path".into());
        let (result, log) = claimed_with(&Steps::new(Ok(()), Ok(()), Err(held.clone())));

        assert_eq!(result, Err(held));
        assert_eq!(log, ["apply", "verify", "install", "remove", "restore"]);
    }

    #[test]
    fn a_claim_that_fails_partway_leaves_no_route() {
        let failed = PathError::Route("the frontend did not restart".into());
        let cases = [
            (
                Steps::new(Err(failed.clone()), Ok(()), Ok(())),
                vec!["apply", "remove", "restore"],
            ),
            (
                Steps::new(Ok(()), Err(failed.clone()), Ok(())),
                vec!["apply", "verify", "remove", "restore"],
            ),
        ];
        for (steps, expected) in cases {
            let (result, log) = claimed_with(&steps);

            assert_eq!(result, Err(failed.clone()), "log: {log:?}");
            assert_eq!(log, expected);
        }
    }

    #[test]
    fn a_route_another_process_owns_is_left_alone() {
        let owned = PathError::Refused(Refusal::Owned);
        let (result, log) = claimed_with(&Steps::new(Err(owned.clone()), Ok(()), Ok(())));

        assert_eq!(result, Err(owned));
        assert_eq!(log, ["apply"]);
    }

    #[test]
    fn the_route_stays_at_release_only_while_an_app_on_the_path_runs() {
        let cases = [
            (Ok(Vec::new()), false),
            (Ok(vec![42]), true),
            (Ok(vec![42, 43]), true),
            (Err(PathError::NotBuilt("the start shims")), false),
            (Err(PathError::Unsupported("unknown".into())), false),
        ];
        for (running, kept) in cases {
            assert_eq!(keeps_route(running.clone()), kept, "running: {running:?}");
        }
    }

    #[test]
    fn the_report_follows_the_session_the_backends_and_the_claim() {
        let none: Result<Vec<String>, String> = Ok(Vec::new());
        let other: Result<Vec<String>, String> = Ok(vec!["cast.portal".into()]);
        let unread: Result<Vec<String>, String> = Err("portals unreadable".into());
        let not_built =
            || -> Result<bool, PathError> { Err(PathError::NotBuilt("the portal route")) };
        let cases = [
            (
                Session::Wayland,
                &other,
                Ok(true),
                answer(Provider::Host, Frames::UnknownUntilStream),
            ),
            (
                Session::Wayland,
                &none,
                Ok(false),
                answer(Provider::Host, Frames::UnknownUntilStream),
            ),
            (
                Session::Unknown,
                &none,
                Ok(true),
                answer(
                    Provider::None,
                    Frames::Unknown("the session type could not be read".into()),
                ),
            ),
            (
                Session::X11,
                &other,
                Ok(true),
                answer(Provider::Other, Frames::UnknownUntilStream),
            ),
            (
                Session::X11,
                &other,
                not_built(),
                answer(Provider::Other, Frames::UnknownUntilStream),
            ),
            (
                Session::X11,
                &none,
                Ok(true),
                answer(Provider::Qol, Frames::OnCard),
            ),
            (
                Session::X11,
                &none,
                Ok(false),
                answer(Provider::None, Frames::Memory),
            ),
            (
                Session::X11,
                &none,
                not_built(),
                answer(
                    Provider::None,
                    Frames::Unknown(
                        "whether qol claimed the path: the portal route is not built yet".into(),
                    ),
                ),
            ),
            (
                Session::X11,
                &unread,
                Ok(true),
                answer(Provider::None, Frames::Unknown("portals unreadable".into())),
            ),
        ];
        for (session, backends, claimed, expected) in cases {
            assert_eq!(
                decide(session, backends, claimed.clone()),
                expected,
                "session: {session:?} backends: {backends:?} claimed: {claimed:?}"
            );
        }
    }
}
