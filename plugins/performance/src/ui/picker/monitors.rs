use qol_gpui::theme::{HEIGHT_BAND, HEIGHT_HINT_BAR, LINE, LIST_ENTRY_HEIGHTS, SPACE_TIGHT};
use qol_windowing::{DisplaySnapshot, MonitorBounds};

pub(super) const ROW_HEIGHT: f32 = LIST_ENTRY_HEIGHTS[2];
pub(super) const ROWS_SHOWN_AT_MOST: usize = 6;
const CHROME_HEIGHT: f32 = HEIGHT_BAND + HEIGHT_HINT_BAR + 2.0 * SPACE_TIGHT + 2.0 * LINE;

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
        "{}x{}",
        row.bounds.width.round() as i64,
        row.bounds.height.round() as i64
    );
    match row.refresh_hz {
        Some(hz) => format!("{size} · {hz} Hz"),
        None => size,
    }
}

pub(super) fn tags(row: &MonitorRow, last_shared: bool) -> Vec<&'static str> {
    let mut tags = Vec::new();
    if last_shared {
        tags.push("last shared");
    }
    if row.primary {
        tags.push("primary");
    }
    tags
}

pub(super) fn window_height(count: usize) -> f32 {
    CHROME_HEIGHT + count.clamp(1, ROWS_SHOWN_AT_MOST) as f32 * ROW_HEIGHT
}

pub(super) fn rows_that_fit(window_height: f32) -> usize {
    (((window_height - CHROME_HEIGHT) / ROW_HEIGHT)
        .floor()
        .max(1.0)) as usize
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
    fn a_row_names_its_size_its_rate_and_why_it_stands_out() {
        let cases = [
            (
                snapshot("DP-2", 0.0, true, Some(165)),
                true,
                "2560x1440 · 165 Hz",
                vec!["last shared", "primary"],
            ),
            (
                snapshot("DP-2", 0.0, false, Some(0)),
                false,
                "2560x1440",
                vec![],
            ),
            (
                snapshot("DP-2", 0.0, false, None),
                true,
                "2560x1440",
                vec!["last shared"],
            ),
        ];
        for (snapshot, last_shared, expected_detail, expected_tags) in cases {
            let row = &rows(std::slice::from_ref(&snapshot))[0];
            assert_eq!(detail(row), expected_detail, "row: {row:?}");
            assert_eq!(tags(row, last_shared), expected_tags, "row: {row:?}");
        }
    }

    #[test]
    fn the_window_fits_its_rows_up_to_a_limit_and_shows_as_many_as_fit() {
        for count in 0..=ROWS_SHOWN_AT_MOST + 3 {
            let shown = count.clamp(1, ROWS_SHOWN_AT_MOST);
            let height = window_height(count);
            assert_eq!(rows_that_fit(height), shown, "count: {count}");
            assert_eq!(
                rows_that_fit(height - 1.0),
                shown.saturating_sub(1).max(1),
                "count: {count}"
            );
        }
        assert_eq!(rows_that_fit(0.0), 1);
    }
}
