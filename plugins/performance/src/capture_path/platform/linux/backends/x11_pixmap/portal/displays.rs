use qol_windowing::{DisplayEnumerator, DisplaySnapshot, Platform};

use super::session::{Displays, Monitor, Screen};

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
    use qol_windowing::{DisplayHandle, DisplaySnapshot, MonitorBounds};

    use super::{screen_of, Monitor, Screen};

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
