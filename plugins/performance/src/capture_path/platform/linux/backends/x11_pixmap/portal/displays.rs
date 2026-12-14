use qol_windowing::clients::{self, Client};
use qol_windowing::{DisplayEnumerator, DisplaySnapshot, Platform};

use super::session::{Displays, Monitor, Pane, Screen};

pub(super) struct X11Displays;

impl Displays for X11Displays {
    fn screens(&self) -> Option<Vec<Screen>> {
        match Platform.snapshot() {
            Ok(snapshots) => Some(snapshots.iter().map(screen_of).collect()),
            Err(error) => {
                log::warn!("the monitors cannot be read: {error}");
                None
            }
        }
    }

    fn pane(&self, xid: u32) -> Option<Pane> {
        pane_of(&clients::list(), xid)
    }
}

fn pane_of(list: &[Client], xid: u32) -> Option<Pane> {
    let client = list.iter().find(|client| client.window == xid)?;
    let width = i32::try_from(client.width)
        .ok()
        .filter(|width| *width > 0)?;
    let height = i32::try_from(client.height)
        .ok()
        .filter(|height| *height > 0)?;
    Some(Pane {
        xid,
        area: Monitor {
            x: client.x,
            y: client.y,
            width,
            height,
        },
    })
}

fn screen_of(snapshot: &DisplaySnapshot) -> Screen {
    let bounds = snapshot.bounds;
    Screen {
        connector: snapshot.handle.connector().to_owned(),
        monitor: Monitor {
            x: bounds.x.round() as i32,
            y: bounds.y.round() as i32,
            width: bounds.width.round() as i32,
            height: bounds.height.round() as i32,
        },
    }
}

#[cfg(test)]
mod tests {
    use qol_windowing::clients::Client;
    use qol_windowing::{DisplayHandle, DisplaySnapshot, MonitorBounds};

    use super::{pane_of, screen_of, Monitor, Pane, Screen};

    fn client(window: u32, x: i32, y: i32, width: u32, height: u32) -> Client {
        Client {
            window,
            pid: None,
            title: "title".into(),
            class: "class".into(),
            x,
            y,
            width,
            height,
            minimized: false,
        }
    }

    #[test]
    fn a_window_id_finds_the_window_geometry_or_nothing() {
        let list = [
            client(10, 0, 0, 800, 600),
            client(20, -40, 90, 1280, 720),
            client(30, 5, 5, 0, 400),
            client(40, 5, 5, 400, 0),
            client(50, 0, 0, u32::MAX, 400),
        ];
        let expected_twenty = Pane {
            xid: 20,
            area: Monitor {
                x: -40,
                y: 90,
                width: 1280,
                height: 720,
            },
        };
        assert_eq!(pane_of(&list, 20), Some(expected_twenty));
        for xid in [30, 40, 50, 60, 0] {
            assert_eq!(pane_of(&list, xid), None, "xid {xid}");
        }
        assert_eq!(pane_of(&[], 10), None);
    }

    #[test]
    fn a_snapshot_becomes_the_screen_its_connector_names() {
        let cases = [
            ((0.0, 0.0, 2560.0, 1440.0), (0, 0, 2560, 1440)),
            ((2560.0, -120.0, 1920.0, 1080.0), (2560, -120, 1920, 1080)),
            ((1919.6, 0.4, 1280.5, 1023.5), (1920, 0, 1281, 1024)),
        ];
        for ((x, y, width, height), (left, top, wide, high)) in cases {
            let snapshot = DisplaySnapshot {
                handle: DisplayHandle::new("id".into(), "DP-2".into(), None, false),
                bounds: MonitorBounds {
                    x,
                    y,
                    width,
                    height,
                },
                primary: false,
                mode: None,
            };
            assert_eq!(
                screen_of(&snapshot),
                Screen {
                    connector: "DP-2".into(),
                    monitor: Monitor {
                        x: left,
                        y: top,
                        width: wide,
                        height: high,
                    },
                },
                "bounds: {:?}",
                snapshot.bounds
            );
        }
    }
}
