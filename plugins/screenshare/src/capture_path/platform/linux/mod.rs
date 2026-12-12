use std::path::PathBuf;
use std::sync::Arc;

use qol_host_defaults::xdg::{desktops_from, XdgDirs};
use qol_platform::{LinuxDisplayBackend, Os};

use crate::capture_path::{
    Cursor, Frames, PathError, Picker, Provider, Report, Session, Share, Shims,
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

pub(crate) fn claim(shims: &dyn Shims) -> Result<(), PathError> {
    route::apply()?;
    route::verify()?;
    shims.install_shims()
}

pub(crate) fn release(shims: &dyn Shims) -> Result<(), PathError> {
    shims.remove_shims()?;
    route::restore()
}

pub(crate) fn serve(picker: Arc<dyn Picker>) -> Result<(), PathError> {
    portal::serve(picker)
}

pub(crate) fn stream(share: &Share, on_node: &mut dyn FnMut(u32)) -> Result<(), PathError> {
    let cursor = match share.cursor {
        Cursor::Hidden => CursorMode::Hidden,
        Cursor::Embedded => CursorMode::Embedded,
    };
    pipewire::publish(&share.monitor, cursor, on_node).map_err(PathError::from)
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
