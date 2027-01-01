use gpui::SharedString;
use qol_gpui::source_grid::{GroupLayout, SourceGroup, SourceTile};
use qol_runtime::no;
use qol_windowing::clients::Client;
use qol_windowing::snapshot::SnapshotTarget;

use crate::PLUGIN_ID;

pub(super) const GROUP_TITLE: &str = "Open windows";
pub(super) const GROUP_EMPTY: &str = "open windows";
const ID_PREFIX: &str = "window:";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct WindowRow {
    pub(super) xid: u32,
    pub(super) title: String,
    pub(super) app: String,
    pub(super) width: u32,
    pub(super) height: u32,
}

pub(super) fn rows(clients: &[Client], own_pid: u32) -> Vec<WindowRow> {
    let mut rows: Vec<WindowRow> = Vec::new();
    for client in clients {
        let ours = client.pid == Some(own_pid) || client.class == PLUGIN_ID;
        let shareable = !client.minimized && client.width > 0 && client.height > 0;
        if ours || !shareable || rows.iter().any(|row| row.xid == client.window) {
            continue;
        }
        rows.push(WindowRow {
            xid: client.window,
            title: client
                .title
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" "),
            app: app_name(client),
            width: client.width,
            height: client.height,
        });
    }
    rows
}

fn app_name(client: &Client) -> String {
    let class = client.class.trim();
    if !class.is_empty() && class != client.title.trim() {
        return display_name(class);
    }
    client
        .pid
        .and_then(|pid| qol_process::process_image_path(pid).ok())
        .and_then(|path| path.file_stem()?.to_str().map(display_name))
        .unwrap_or_else(|| display_name(class))
}

fn capitalize(word: &str) -> String {
    let mut chars = word.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

fn display_name(id: &str) -> String {
    if let Some(name) = id.strip_prefix("qol-") {
        return name
            .split('-')
            .map(capitalize)
            .collect::<Vec<_>>()
            .join(" ");
    }
    if let Some(name) = qol_app_icon::app_display_name(id).filter(|name| name != id) {
        return capitalize(&name);
    }
    if id.starts_with("steam_app_") {
        return String::new();
    }
    capitalize(id)
}

fn label(app: &str, title: &str) -> String {
    if app.is_empty() {
        return title.to_owned();
    }
    if title.is_empty() || app.eq_ignore_ascii_case(title) {
        return app.to_owned();
    }
    for separator in [" - ", " — ", " – ", " · ", " | "] {
        if let Some((rest, suffix)) = title.rsplit_once(separator) {
            if app.eq_ignore_ascii_case(suffix) {
                return format!("{app} · {rest}");
            }
        }
        if let Some((prefix, rest)) = title.split_once(separator) {
            if app.eq_ignore_ascii_case(prefix) {
                return format!("{app} · {rest}");
            }
        }
    }
    format!("{app} · {title}")
}

pub(super) fn id_of(xid: u32) -> String {
    format!("{ID_PREFIX}{xid}")
}

pub(super) fn xid_of(id: &str) -> Option<u32> {
    id.strip_prefix(ID_PREFIX)?.parse().ok()
}

pub(super) fn find(rows: &[WindowRow], id: &str) -> Option<u32> {
    let xid = xid_of(id)?;
    rows.iter().any(|row| row.xid == xid).then_some(xid)
}

pub(super) fn detail(row: &WindowRow) -> String {
    let size = format!("{}×{}", row.width, row.height);
    if row.app.is_empty() {
        size
    } else {
        format!("{} · {size}", row.app)
    }
}

pub(super) fn tile(row: &WindowRow) -> SourceTile {
    SourceTile {
        id: SharedString::from(id_of(row.xid)),
        label: SharedString::from(label(&row.app, &row.title)),
        caption: None,
        detail: SharedString::from(detail(row)),
        bounds: None,
        icon: None,
        preview: None,
    }
}

pub(super) fn group(rows: &[WindowRow]) -> SourceGroup {
    SourceGroup {
        title: GROUP_TITLE.into(),
        layout: GroupLayout::Grid,
        tiles: rows.iter().map(tile).collect(),
        empty: no(GROUP_EMPTY),
    }
}

pub(super) fn preview_targets(rows: &[WindowRow]) -> Vec<(String, SnapshotTarget)> {
    rows.iter()
        .map(|row| (id_of(row.xid), SnapshotTarget::Window(row.xid)))
        .collect()
}

#[cfg(test)]
mod tests {
    use qol_windowing::clients::Client;
    use qol_windowing::snapshot::SnapshotTarget;

    use super::{
        detail, find, group, id_of, preview_targets, rows, tile, xid_of, WindowRow, GROUP_TITLE,
    };
    use crate::PLUGIN_ID;
    use qol_gpui::source_grid::GroupLayout;

    fn client(window: u32, pid: Option<u32>, title: &str, class: &str) -> Client {
        Client {
            window,
            pid,
            title: title.into(),
            class: class.into(),
            x: 10,
            y: 20,
            width: 1280,
            height: 720,
            minimized: false,
        }
    }

    fn xids(rows: &[WindowRow]) -> Vec<u32> {
        rows.iter().map(|row| row.xid).collect()
    }

    #[test]
    fn the_picker_and_this_plugin_never_offer_themselves() {
        let mut minimized = client(5, Some(900), "Hidden", "Firefox");
        minimized.minimized = true;
        let mut flat = client(6, Some(900), "Flat", "Firefox");
        flat.height = 0;
        let mut narrow = client(7, Some(900), "Narrow", "Firefox");
        narrow.width = 0;
        let listed = [
            client(1, Some(900), "Discord", "discord"),
            client(2, Some(4242), "Share a screen", PLUGIN_ID),
            client(3, Some(4242), "Frame", "other"),
            client(4, None, "Plain", PLUGIN_ID),
            minimized,
            flat,
            narrow,
            client(1, Some(900), "Discord again", "discord"),
            client(8, None, "No pid", "Firefox"),
        ];

        assert_eq!(xids(&rows(&listed, 4242)), vec![1, 8]);
        assert!(rows(&[], 4242).is_empty());
    }

    #[test]
    fn ids_round_trip_and_only_listed_windows_are_found() {
        let listed = rows(&[client(77, None, "A", "a")], 1);

        assert_eq!(id_of(77), "window:77");
        assert_eq!(xid_of("window:77"), Some(77));
        assert_eq!(find(&listed, "window:77"), Some(77));
        let cases = [
            "window:78",
            "window:",
            "window:-1",
            "window:4294967296",
            "DP-1",
            "",
        ];
        for id in cases {
            assert_eq!(find(&listed, id), None, "id: {id:?}");
        }
    }

    #[test]
    fn labels_lead_with_the_app_and_keep_the_title_once() {
        for (app, title, expected) in [
            (
                "Discord",
                "General | Discord Drive - Discord",
                "Discord · General | Discord Drive",
            ),
            (
                "Kitty",
                "Continue Screen Share",
                "Kitty · Continue Screen Share",
            ),
            ("Explorer", "Videos - Explorer", "Explorer · Videos"),
            ("Signal", "signal", "Signal"),
            ("Editor", "Editor — Notes", "Editor · Notes"),
            ("", "World of Warcraft", "World of Warcraft"),
            ("Mail", "", "Mail"),
        ] {
            assert_eq!(super::label(app, title), expected);
        }
    }

    #[test]
    fn window_tiles_use_a_readable_app_name_even_before_a_long_file_name() {
        let cases = [
            (
                client(9, None, "cat.png - Image Viewer", "qol-image-viewer"),
                "Image Viewer · cat.png",
                "Image Viewer · 1280×720",
            ),
            (
                client(9, None, "  Inbox\r\n  Drafts ", "qol-mail"),
                "Mail · Inbox Drafts",
                "Mail · 1280×720",
            ),
            (
                client(9, None, " \n ", "qol-mail"),
                "Mail",
                "Mail · 1280×720",
            ),
            (client(9, None, "Untitled", ""), "Untitled", "1280×720"),
        ];
        for (listed, label, expected) in cases {
            let rows = rows(std::slice::from_ref(&listed), 1);
            let built = tile(&rows[0]);
            assert_eq!(built.id.to_string(), "window:9", "client: {listed:?}");
            assert_eq!(built.label.to_string(), label, "client: {listed:?}");
            assert!(built.caption.is_none(), "client: {listed:?}");
            assert_eq!(built.detail.to_string(), expected, "client: {listed:?}");
            assert_eq!(detail(&rows[0]), expected, "client: {listed:?}");
            assert!(built.bounds.is_none(), "client: {listed:?}");
            assert!(
                built.preview.is_none() && built.icon.is_none(),
                "client: {listed:?}"
            );
        }
    }

    #[test]
    fn the_group_is_one_grid_in_listed_order() {
        let listed = rows(
            &[
                client(30, None, "C", "c"),
                client(10, None, "A", "a"),
                client(20, None, "B", "b"),
            ],
            1,
        );
        let built = group(&listed);

        assert_eq!(built.title.to_string(), GROUP_TITLE);
        assert_eq!(built.layout, GroupLayout::Grid);
        let ids: Vec<String> = built.tiles.iter().map(|tile| tile.id.to_string()).collect();
        assert_eq!(ids, vec!["window:30", "window:10", "window:20"]);
        assert!(group(&[]).tiles.is_empty());
    }

    #[test]
    fn each_window_is_snapshotted_as_itself_keyed_by_its_tile_id() {
        let listed = rows(&[client(30, None, "C", "c"), client(10, None, "A", "a")], 1);

        assert_eq!(
            preview_targets(&listed),
            vec![
                ("window:30".to_string(), SnapshotTarget::Window(30)),
                ("window:10".to_string(), SnapshotTarget::Window(10)),
            ]
        );
    }
}
