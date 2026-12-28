use gpui::SharedString;
use qol_gpui::source_grid::{GroupLayout, SourceGroup, SourceTile, TileRect};
use qol_runtime::no;
use qol_windowing::snapshot::SnapshotTarget;
use qol_windowing::{DisplaySnapshot, MonitorBounds};

pub(super) const GROUP_TITLE: &str = "Screens";
pub(super) const GROUP_EMPTY: &str = "screens connected";
pub(super) const PRIMARY_CAPTION: &str = "Primary";

#[derive(Debug, Clone, PartialEq)]
pub(super) struct MonitorRow {
    pub(super) connector: String,
    pub(super) bounds: MonitorBounds,
    pub(super) primary: bool,
    pub(super) refresh_hz: Option<u32>,
}

pub(super) fn rows(snapshots: &[DisplaySnapshot]) -> Vec<MonitorRow> {
    let mut rows: Vec<MonitorRow> = Vec::new();
    for snapshot in snapshots {
        let connector = snapshot.handle.connector();
        if connector.is_empty() || rows.iter().any(|row| row.connector == connector) {
            continue;
        }
        rows.push(MonitorRow {
            connector: connector.to_owned(),
            bounds: snapshot.bounds,
            primary: snapshot.primary,
            refresh_hz: snapshot
                .mode
                .as_ref()
                .map(|mode| mode.refresh_hz)
                .filter(|hz| *hz > 0),
        });
    }
    rows.sort_by(|left, right| {
        left.bounds
            .x
            .total_cmp(&right.bounds.x)
            .then(left.bounds.y.total_cmp(&right.bounds.y))
    });
    rows
}

pub(super) fn index_of(rows: &[MonitorRow], connector: &str) -> Option<usize> {
    rows.iter().position(|row| row.connector == connector)
}

pub(super) fn first_selected(rows: &[MonitorRow], preselect: Option<&str>) -> usize {
    preselect
        .and_then(|connector| index_of(rows, connector))
        .or_else(|| rows.iter().position(|row| row.primary))
        .unwrap_or(0)
}

pub(super) fn detail(row: &MonitorRow) -> String {
    let size = format!(
        "{}×{}",
        row.bounds.width.round() as i64,
        row.bounds.height.round() as i64
    );
    match row.refresh_hz {
        Some(hz) => format!("{} · {size} · {hz} Hz", row.connector),
        None => format!("{} · {size}", row.connector),
    }
}

pub(super) fn bounds_of<'a>(rows: &'a [MonitorRow], connector: &str) -> Option<&'a MonitorBounds> {
    rows.iter()
        .find(|row| row.connector == connector)
        .map(|row| &row.bounds)
}

pub(super) fn tile(row: &MonitorRow) -> SourceTile {
    SourceTile {
        id: SharedString::from(row.connector.clone()),
        label: SharedString::from(row.connector.clone()),
        caption: row.primary.then(|| SharedString::from(PRIMARY_CAPTION)),
        detail: SharedString::from(detail(row)),
        bounds: Some(TileRect {
            x: row.bounds.x,
            y: row.bounds.y,
            width: row.bounds.width,
            height: row.bounds.height,
        }),
        icon: None,
        preview: None,
    }
}

pub(super) fn group(rows: &[MonitorRow]) -> SourceGroup {
    SourceGroup {
        title: GROUP_TITLE.into(),
        layout: GroupLayout::Arranged,
        tiles: rows.iter().map(tile).collect(),
        empty: no(GROUP_EMPTY),
    }
}

pub(super) fn snapshot_target(row: &MonitorRow) -> SnapshotTarget {
    SnapshotTarget::Area {
        x: row.bounds.x.round() as i32,
        y: row.bounds.y.round() as i32,
        width: row.bounds.width.round().max(1.0) as u32,
        height: row.bounds.height.round().max(1.0) as u32,
    }
}

pub(super) fn preview_targets(rows: &[MonitorRow]) -> Vec<(String, SnapshotTarget)> {
    rows.iter()
        .map(|row| (row.connector.clone(), snapshot_target(row)))
        .collect()
}

#[cfg(test)]
mod tests {
    use qol_windowing::{DisplayHandle, DisplayMode, DisplaySnapshot, MonitorBounds};

    use super::*;

    fn snapshot(
        connector: &str,
        x: f32,
        primary: bool,
        refresh_hz: Option<u32>,
    ) -> DisplaySnapshot {
        DisplaySnapshot {
            handle: DisplayHandle::new(format!("id-{connector}"), connector.into(), None, false),
            bounds: MonitorBounds {
                x,
                y: 0.0,
                width: 2560.0,
                height: 1440.0,
            },
            primary,
            mode: refresh_hz.map(|refresh_hz| DisplayMode {
                token: 1,
                width: 2560,
                height: 1440,
                refresh_hz,
            }),
        }
    }

    fn connectors(rows: &[MonitorRow]) -> Vec<&str> {
        rows.iter().map(|row| row.connector.as_str()).collect()
    }

    #[test]
    fn monitors_are_listed_left_to_right_once_each() {
        let cases: [(Vec<DisplaySnapshot>, Vec<&str>); 5] = [
            (Vec::new(), vec![]),
            (
                vec![
                    snapshot("HDMI-0", 2560.0, false, None),
                    snapshot("DP-2", 0.0, true, None),
                    snapshot("DP-0", -1920.0, false, None),
                ],
                vec!["DP-0", "DP-2", "HDMI-0"],
            ),
            (
                vec![
                    snapshot("DP-2", 0.0, true, None),
                    snapshot("DP-2", 2560.0, false, None),
                ],
                vec!["DP-2"],
            ),
            (
                vec![
                    snapshot("", 0.0, true, None),
                    snapshot("eDP-1", 0.0, false, None),
                ],
                vec!["eDP-1"],
            ),
            (
                vec![
                    snapshot("DP-1", f32::NAN, false, None),
                    snapshot("DP-3", 0.0, false, None),
                ],
                vec!["DP-3", "DP-1"],
            ),
        ];
        for (snapshots, expected) in cases {
            assert_eq!(
                connectors(&rows(&snapshots)),
                expected,
                "snapshots: {snapshots:?}"
            );
        }
    }

    #[test]
    fn the_preselected_monitor_wins_then_the_primary_then_the_first() {
        let listed = rows(&[
            snapshot("DP-0", 0.0, false, None),
            snapshot("DP-2", 2560.0, true, None),
            snapshot("HDMI-0", 5120.0, false, None),
        ]);
        let cases = [
            (Some("HDMI-0"), 2),
            (Some("DP-0"), 0),
            (Some("DP-9"), 1),
            (Some(""), 1),
            (None, 1),
        ];
        for (preselect, selected) in cases {
            assert_eq!(
                first_selected(&listed, preselect),
                selected,
                "preselect: {preselect:?}"
            );
        }
        let without_primary = rows(&[snapshot("DP-0", 0.0, false, None)]);
        assert_eq!(first_selected(&without_primary, Some("DP-9")), 0);
        assert_eq!(first_selected(&[], None), 0);
    }

    #[test]
    fn a_tile_names_the_connector_its_mode_and_whether_it_is_primary() {
        let cases = [
            (
                snapshot("DP-2", 0.0, true, Some(165)),
                Some("Primary"),
                "DP-2 · 2560×1440 · 165 Hz",
            ),
            (
                snapshot("DP-2", 0.0, false, Some(0)),
                None,
                "DP-2 · 2560×1440",
            ),
            (
                snapshot("HDMI-0", 0.0, false, None),
                None,
                "HDMI-0 · 2560×1440",
            ),
        ];
        for (snapshot, caption, expected_detail) in cases {
            let row = &rows(std::slice::from_ref(&snapshot))[0];
            let built = tile(row);
            assert_eq!(built.id.to_string(), row.connector, "row: {row:?}");
            assert_eq!(built.label.to_string(), row.connector, "row: {row:?}");
            assert_eq!(
                built.caption.map(|caption| caption.to_string()),
                caption.map(String::from),
                "row: {row:?}"
            );
            assert_eq!(built.detail.to_string(), expected_detail, "row: {row:?}");
            assert_eq!(
                built.bounds,
                Some(TileRect {
                    x: row.bounds.x,
                    y: row.bounds.y,
                    width: 2560.0,
                    height: 1440.0,
                }),
                "row: {row:?}"
            );
            assert!(
                built.preview.is_none() && built.icon.is_none(),
                "row: {row:?}"
            );
        }
    }

    #[test]
    fn the_group_is_one_arranged_screens_group_in_row_order() {
        let listed = rows(&[
            snapshot("HDMI-0", 2560.0, false, None),
            snapshot("DP-2", 0.0, true, Some(165)),
        ]);
        let group = group(&listed);
        assert_eq!(group.title.to_string(), GROUP_TITLE);
        assert_eq!(group.layout, GroupLayout::Arranged);
        let ids: Vec<String> = group.tiles.iter().map(|tile| tile.id.to_string()).collect();
        assert_eq!(ids, vec!["DP-2", "HDMI-0"]);
        assert!(super::group(&[]).tiles.is_empty());
    }

    #[test]
    fn each_monitor_is_snapshotted_as_its_own_area_keyed_by_connector() {
        let listed = rows(&[
            snapshot("DP-0", -1920.0, false, None),
            snapshot("DP-2", 0.0, true, None),
        ]);
        assert_eq!(
            preview_targets(&listed),
            vec![
                (
                    "DP-0".to_string(),
                    SnapshotTarget::Area {
                        x: -1920,
                        y: 0,
                        width: 2560,
                        height: 1440
                    }
                ),
                (
                    "DP-2".to_string(),
                    SnapshotTarget::Area {
                        x: 0,
                        y: 0,
                        width: 2560,
                        height: 1440
                    }
                ),
            ]
        );
    }

    #[test]
    fn bounds_are_found_by_connector_only() {
        let listed = rows(&[snapshot("DP-2", 10.0, true, None)]);
        assert_eq!(
            bounds_of(&listed, "DP-2").map(|bounds| bounds.x),
            Some(10.0)
        );
        assert!(bounds_of(&listed, "DP-9").is_none());
        assert!(bounds_of(&listed, "").is_none());
    }
}
