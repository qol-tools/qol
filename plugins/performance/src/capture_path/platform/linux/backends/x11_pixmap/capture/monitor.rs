use super::CaptureError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Area {
    pub(crate) x: i32,
    pub(crate) y: i32,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Monitor {
    pub(crate) name: String,
    pub(crate) area: Area,
}

pub(super) fn find(monitors: &[Monitor], connector: &str) -> Result<Area, CaptureError> {
    let shown = monitors
        .iter()
        .filter(|monitor| monitor.area.width > 0 && monitor.area.height > 0);
    if let Some(monitor) = shown.clone().find(|monitor| monitor.name == connector) {
        return Ok(monitor.area);
    }
    Err(CaptureError::MonitorNotFound {
        connector: connector.to_string(),
        connected: shown.map(|monitor| monitor.name.clone()).collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn monitor(name: &str, x: i32, y: i32, width: u32, height: u32) -> Monitor {
        Monitor {
            name: name.to_string(),
            area: Area {
                x,
                y,
                width,
                height,
            },
        }
    }

    fn area(x: i32, y: i32, width: u32, height: u32) -> Area {
        Area {
            x,
            y,
            width,
            height,
        }
    }

    fn missing(connector: &str, connected: &[&str]) -> Result<Area, CaptureError> {
        Err(CaptureError::MonitorNotFound {
            connector: connector.to_string(),
            connected: connected.iter().map(|name| name.to_string()).collect(),
        })
    }

    #[test]
    fn a_monitor_is_found_by_its_exact_connector_name() {
        let monitors = [
            monitor("HDMI-0", 0, 213, 1920, 1080),
            monitor("DP-2", 1920, 0, 2560, 1440),
            monitor("DP-4", -1080, 0, 1080, 1920),
            monitor("DP-9", 0, 0, 0, 0),
            monitor("DP-2", 9000, 0, 800, 600),
            monitor("eDP-1 ü", 0, 0, 1366, 768),
        ];
        let cases = [
            ("DP-2", Ok(area(1920, 0, 2560, 1440))),
            ("HDMI-0", Ok(area(0, 213, 1920, 1080))),
            ("DP-4", Ok(area(-1080, 0, 1080, 1920))),
            ("eDP-1 ü", Ok(area(0, 0, 1366, 768))),
            (
                "dp-2",
                missing("dp-2", &["HDMI-0", "DP-2", "DP-4", "DP-2", "eDP-1 ü"]),
            ),
            (
                "DP-9",
                missing("DP-9", &["HDMI-0", "DP-2", "DP-4", "DP-2", "eDP-1 ü"]),
            ),
            (
                "DP-2 ",
                missing("DP-2 ", &["HDMI-0", "DP-2", "DP-4", "DP-2", "eDP-1 ü"]),
            ),
            (
                "",
                missing("", &["HDMI-0", "DP-2", "DP-4", "DP-2", "eDP-1 ü"]),
            ),
        ];
        for (connector, expected) in cases {
            assert_eq!(
                find(&monitors, connector),
                expected,
                "connector: {connector:?}"
            );
        }
    }

    #[test]
    fn no_monitor_means_nothing_is_connected() {
        assert_eq!(find(&[], "DP-1"), missing("DP-1", &[]));
        assert_eq!(
            find(&[monitor("DP-1", 0, 0, 1920, 0)], "DP-1"),
            missing("DP-1", &[])
        );
    }
}
