use gpui::SharedString;
use qol_gpui::source_grid::SourceGroup;
use qol_windowing::snapshot::SnapshotTarget;

use super::monitors::{self, MonitorRow};
use super::open_windows::{self, WindowRow};
use crate::capture_path::{Source, SourceTypes};

pub(super) const SCREEN_HEADING: &str = "Share a screen";
pub(super) const WINDOW_HEADING: &str = "Share a window";
pub(super) const BOTH_HEADING: &str = "Share a screen or window";

pub(super) fn heading(types: SourceTypes) -> &'static str {
    match types {
        SourceTypes::Monitors => SCREEN_HEADING,
        SourceTypes::Windows => WINDOW_HEADING,
        SourceTypes::Both => BOTH_HEADING,
    }
}

pub(super) fn groups(
    types: SourceTypes,
    monitor_rows: &[MonitorRow],
    window_rows: &[WindowRow],
) -> Vec<SourceGroup> {
    let mut groups = Vec::new();
    if types.wants_monitors() {
        groups.push(monitors::group(monitor_rows));
    }
    if types.wants_windows() {
        groups.push(open_windows::group(window_rows));
    }
    groups
}

pub(super) fn first_selected(
    monitor_rows: &[MonitorRow],
    window_rows: &[WindowRow],
    preselect: Option<&str>,
) -> Option<SharedString> {
    if !monitor_rows.is_empty() {
        let index = monitors::first_selected(monitor_rows, preselect);
        return Some(SharedString::from(monitor_rows[index].connector.clone()));
    }
    window_rows
        .first()
        .map(|row| SharedString::from(open_windows::id_of(row.xid)))
}

pub(super) fn source_of(
    monitor_rows: &[MonitorRow],
    window_rows: &[WindowRow],
    id: &str,
) -> Option<Source> {
    if let Some(xid) = open_windows::find(window_rows, id) {
        return Some(Source::Window(xid));
    }
    monitors::index_of(monitor_rows, id).map(|_| Source::Monitor(id.to_string()))
}

pub(super) fn preview_targets(
    monitor_rows: &[MonitorRow],
    window_rows: &[WindowRow],
) -> Vec<(String, SnapshotTarget)> {
    let mut targets = monitors::preview_targets(monitor_rows);
    targets.extend(open_windows::preview_targets(window_rows));
    targets
}

#[cfg(test)]
mod tests {
    use qol_gpui::source_grid::GroupLayout;
    use qol_windowing::snapshot::SnapshotTarget;
    use qol_windowing::{DisplayHandle, DisplaySnapshot, MonitorBounds};

    use super::{
        first_selected, groups, heading, preview_targets, source_of, BOTH_HEADING, SCREEN_HEADING,
        WINDOW_HEADING,
    };
    use crate::capture_path::{Source, SourceTypes};
    use crate::ui::picker::monitors::{self, MonitorRow};
    use crate::ui::picker::open_windows::{self, WindowRow};
    use qol_windowing::clients::Client;

    fn monitor_rows() -> Vec<MonitorRow> {
        let snapshot = |connector: &str, x: f32, primary: bool| DisplaySnapshot {
            handle: DisplayHandle::new(format!("id-{connector}"), connector.into(), None, false),
            bounds: MonitorBounds {
                x,
                y: 0.0,
                width: 1920.0,
                height: 1080.0,
            },
            primary,
            mode: None,
        };
        monitors::rows(&[snapshot("DP-0", 0.0, false), snapshot("DP-2", 1920.0, true)])
    }

    fn window_rows() -> Vec<WindowRow> {
        let client = |window: u32, title: &str| Client {
            window,
            pid: None,
            title: title.into(),
            class: "app".into(),
            x: 0,
            y: 0,
            width: 800,
            height: 600,
            minimized: false,
        };
        open_windows::rows(&[client(30, "Chat"), client(10, "Notes")], 1)
    }

    fn titles(types: SourceTypes) -> Vec<String> {
        groups(types, &monitor_rows(), &window_rows())
            .iter()
            .map(|group| group.title.to_string())
            .collect()
    }

    #[test]
    fn the_heading_names_what_is_offered() {
        let cases = [
            (SourceTypes::Monitors, SCREEN_HEADING, "Share a screen"),
            (SourceTypes::Windows, WINDOW_HEADING, "Share a window"),
            (SourceTypes::Both, BOTH_HEADING, "Share a screen or window"),
        ];
        for (types, constant, text) in cases {
            assert_eq!(heading(types), constant, "types: {types:?}");
            assert_eq!(heading(types), text, "types: {types:?}");
        }
    }

    #[test]
    fn groups_follow_the_requested_types_screens_before_windows() {
        let cases = [
            (SourceTypes::Monitors, vec!["Screens"]),
            (SourceTypes::Windows, vec![open_windows::GROUP_TITLE]),
            (
                SourceTypes::Both,
                vec!["Screens", open_windows::GROUP_TITLE],
            ),
        ];
        for (types, expected) in cases {
            assert_eq!(titles(types), expected, "types: {types:?}");
        }
        let both = groups(SourceTypes::Both, &monitor_rows(), &window_rows());
        assert_eq!(both[0].layout, GroupLayout::Arranged);
        assert_eq!(both[1].layout, GroupLayout::Grid);
        let windows: Vec<String> = both[1]
            .tiles
            .iter()
            .map(|tile| tile.id.to_string())
            .collect();
        assert_eq!(windows, vec!["window:30", "window:10"]);
    }

    type FirstCase<'a> = (
        &'a [MonitorRow],
        &'a [WindowRow],
        Option<&'a str>,
        Option<&'a str>,
    );

    #[test]
    fn the_first_selection_prefers_a_monitor_then_a_window_then_nothing() {
        let monitors = monitor_rows();
        let windows = window_rows();
        let cases: [FirstCase; 6] = [
            (monitors.as_slice(), windows.as_slice(), None, Some("DP-2")),
            (
                monitors.as_slice(),
                windows.as_slice(),
                Some("DP-0"),
                Some("DP-0"),
            ),
            (
                monitors.as_slice(),
                windows.as_slice(),
                Some("window:10"),
                Some("DP-2"),
            ),
            (&[], windows.as_slice(), Some("DP-0"), Some("window:30")),
            (monitors.as_slice(), &[], None, Some("DP-2")),
            (&[], &[], Some("DP-0"), None),
        ];
        for (monitor_rows, window_rows, preselect, expected) in cases {
            assert_eq!(
                first_selected(monitor_rows, window_rows, preselect)
                    .map(|id| id.to_string())
                    .as_deref(),
                expected,
                "preselect: {preselect:?}"
            );
        }
    }

    #[test]
    fn a_chosen_tile_becomes_a_typed_source_or_nothing() {
        let monitors = monitor_rows();
        let windows = window_rows();
        let cases = [
            ("DP-0", Some(Source::Monitor("DP-0".into()))),
            ("window:10", Some(Source::Window(10))),
            ("window:99", None),
            ("DP-9", None),
            ("window:DP-0", None),
            ("", None),
        ];
        for (id, expected) in cases {
            assert_eq!(source_of(&monitors, &windows, id), expected, "id: {id:?}");
        }
        assert_eq!(source_of(&[], &windows, "DP-0"), None);
        assert_eq!(source_of(&monitors, &[], "window:10"), None);
    }

    #[test]
    fn previews_cover_monitors_then_windows_keyed_by_tile_id() {
        let targets = preview_targets(&monitor_rows(), &window_rows());
        let keys: Vec<&str> = targets.iter().map(|(id, _)| id.as_str()).collect();

        assert_eq!(keys, vec!["DP-0", "DP-2", "window:30", "window:10"]);
        assert_eq!(targets[2].1, SnapshotTarget::Window(30));
        assert!(preview_targets(&[], &[]).is_empty());
    }
}
