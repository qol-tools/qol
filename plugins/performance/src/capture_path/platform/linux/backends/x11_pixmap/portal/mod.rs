use std::sync::Arc;
use std::thread;

use crate::capture_path::{DisplayChanges, PathError, Picker, Portal, ShareEnded};

use callers::Callers;
use displays::X11Displays;
use interface::ScreenCast;
use session::{ChildLauncher, Supervisor};

mod callers;
mod displays;
mod interface;
mod options;
mod session;

#[cfg(test)]
mod tests;

pub(crate) const BUS_NAME: &str = "org.freedesktop.impl.portal.desktop.qol";
const OBJECT_PATH: &str = "/org/freedesktop/portal/desktop";
const FRONTEND: &str = "org.freedesktop.portal.Desktop";

struct Serving {
    supervisor: Arc<Supervisor>,
    connection: zbus::blocking::Connection,
}

impl Drop for Serving {
    fn drop(&mut self) {
        if let Err(error) = self.connection.release_name(BUS_NAME) {
            log::warn!("could not release {BUS_NAME}: {error}");
        }
        self.supervisor.close_all();
        self.supervisor.detach();
    }
}

pub(crate) fn serve(
    picker: Arc<dyn Picker>,
    changes: Box<dyn DisplayChanges>,
    ended: ShareEnded,
) -> Result<Portal, PathError> {
    let supervisor = Supervisor::new(
        picker,
        Arc::new(ChildLauncher),
        Arc::new(X11Displays),
        ended,
    );
    let screen_cast = ScreenCast::new(supervisor.clone(), Callers::owner_of(FRONTEND));
    let connection = zbus::blocking::connection::Builder::session()
        .and_then(|builder| builder.serve_at(OBJECT_PATH, screen_cast))
        .and_then(|builder| {
            builder
                .allow_name_replacements(false)
                .replace_existing_names(false)
                .name(BUS_NAME)
        })
        .and_then(|builder| builder.build())
        .map_err(|error| {
            if matches!(error, zbus::Error::NameTaken) {
                return PathError::Refused(crate::capture_path::Refusal::Owned);
            }
            PathError::Fault(format!("{BUS_NAME} is not served: {error}"))
        })?;
    supervisor.attach(connection.clone());
    watch_displays(supervisor.clone(), changes);
    log::info!("serving the ScreenCast portal as {BUS_NAME}");
    Ok(Portal {
        _serving: Box::new(Serving {
            supervisor,
            connection,
        }),
    })
}

fn watch_displays(supervisor: Arc<Supervisor>, mut changes: Box<dyn DisplayChanges>) {
    let supervisor = Arc::downgrade(&supervisor);
    let spawned = thread::Builder::new()
        .name("qol-performance-displays".into())
        .spawn(move || {
            while changes.next_change() {
                let Some(supervisor) = supervisor.upgrade() else {
                    return;
                };
                supervisor.displays_changed();
            }
            log::warn!("monitor changes are no longer reported, so a share outlives its monitor");
        });
    if let Err(error) = spawned {
        log::error!("cannot watch monitor changes: {error}");
    }
}
