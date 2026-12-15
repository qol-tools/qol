use serde::{Deserialize, Serialize};
use std::io;
use std::path::Path;

use super::AppRow;

pub(super) const FILE: &str = "apps.json";

#[derive(Debug, Default, Serialize, Deserialize)]
struct Stored {
    apps: Vec<StoredApp>,
}

#[derive(Debug, Serialize, Deserialize)]
struct StoredApp {
    id: String,
    name: String,
    command: String,
    process: String,
}

pub(super) fn load(path: &Path) -> io::Result<Vec<AppRow>> {
    match std::fs::read_to_string(path) {
        Ok(text) => parse(&text),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

fn parse(text: &str) -> io::Result<Vec<AppRow>> {
    let stored: Stored = serde_json::from_str(text)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    stored
        .apps
        .into_iter()
        .map(|app| {
            if [&app.id, &app.name, &app.command, &app.process]
                .iter()
                .any(|field| field.is_empty())
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "empty app field",
                ));
            }
            Ok(AppRow::detected(app.id, app.name, app.command, app.process))
        })
        .collect()
}

pub(super) fn prefer_launchers(mut rows: Vec<AppRow>, launchers: Vec<AppRow>) -> Vec<AppRow> {
    for app in launchers {
        if let Some(row) = rows.iter_mut().find(|row| row.id == app.id) {
            *row = app;
        } else {
            rows.push(app);
        }
    }
    rows
}

pub(super) fn render(apps: &[AppRow]) -> String {
    let stored = Stored {
        apps: apps
            .iter()
            .map(|app| StoredApp {
                id: app.id.clone(),
                name: app.name.clone(),
                command: app.command.clone(),
                process: app.process.clone(),
            })
            .collect(),
    };
    serde_json::to_string_pretty(&stored).unwrap_or_default()
}

pub(super) fn merge(
    stored: Vec<AppRow>,
    seen: Vec<AppRow>,
    listed: impl Fn(&AppRow) -> bool,
) -> Vec<AppRow> {
    let mut merged: Vec<AppRow> = Vec::new();
    for app in seen {
        if !merged.iter().any(|other| other.id == app.id) {
            merged.push(app);
        }
    }
    for app in stored {
        if merged.iter().any(|other| other.id == app.id) {
            continue;
        }
        if listed(&app) {
            merged.push(app);
        }
    }
    merged.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.id.cmp(&b.id))
    });
    merged
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(apps: &[AppRow]) -> Vec<&str> {
        apps.iter().map(|app| app.id.as_str()).collect()
    }

    #[test]
    fn what_was_written_reads_back_as_the_same_apps() {
        let apps = vec![AppRow::discord(), AppRow::slack()];

        assert_eq!(parse(&render(&apps)).unwrap(), apps);
    }

    #[test]
    fn invalid_data_cannot_be_mistaken_for_an_empty_store() {
        let cases = [
            "",
            "not json",
            "[]",
            "{}",
            r#"{"apps": 3}"#,
            r#"{"apps": [{"id": "a"}]}"#,
        ];
        for text in cases {
            assert!(parse(text).is_err(), "text: {text:?}");
        }
    }

    #[test]
    fn partial_data_is_rejected_before_it_can_be_rewritten() {
        let text = r#"{"apps": [
            {"id": "", "name": "A", "command": "/a", "process": "a"},
            {"id": "b", "name": "B", "command": "/b", "process": "b"},
            {"id": "c", "name": "C", "command": "", "process": "c"}
        ]}"#;

        assert!(parse(text).is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn only_a_missing_inventory_starts_empty() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE);
        assert!(load(&path).unwrap().is_empty());
        std::fs::write(&path, "broken").unwrap();
        assert_eq!(load(&path).unwrap_err().kind(), io::ErrorKind::InvalidData);
        assert_eq!(std::fs::read_to_string(path).unwrap(), "broken");
    }

    #[test]
    fn an_app_seen_again_replaces_what_was_remembered_under_its_id() {
        let moved = AppRow::detected("discord", "Discord", "/opt/discord/discord", "Discord");

        let merged = merge(vec![AppRow::discord()], vec![moved.clone()], |_| false);

        assert_eq!(merged, vec![moved]);
    }

    #[test]
    fn a_remembered_app_stays_while_it_is_listed_and_drops_out_when_it_is_not() {
        let stored = vec![AppRow::discord(), AppRow::slack()];

        let kept = merge(stored.clone(), Vec::new(), |_| true);
        let dropped = merge(stored.clone(), Vec::new(), |_| false);
        let one = merge(stored, Vec::new(), |app| app.id == "slack");

        assert_eq!(ids(&kept), ["discord", "slack"]);
        assert!(dropped.is_empty());
        assert_eq!(ids(&one), ["slack"]);
    }

    #[test]
    fn a_newly_seen_app_joins_the_remembered_ones_in_name_order() {
        let zed = AppRow::detected("zed", "zed editor", "/usr/bin/zed", "zed");

        let merged = merge(vec![AppRow::slack()], vec![zed, AppRow::discord()], |_| {
            true
        });

        assert_eq!(ids(&merged), ["discord", "slack", "zed"]);
    }

    #[test]
    fn two_sightings_of_one_id_make_one_row() {
        let again = AppRow::detected("discord", "Discord", "/usr/bin/other", "Discord");

        let merged = merge(Vec::new(), vec![AppRow::discord(), again], |_| true);

        assert_eq!(merged, vec![AppRow::discord()]);
    }
}
