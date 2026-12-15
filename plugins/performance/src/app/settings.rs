use std::time::{Duration, Instant};

use qol_sync::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::apps::{self, AppRow};
use crate::host_change::{self, ChangeState};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(default)]
struct OfferConfig {
    offer_faster_paths: bool,
}

impl Default for OfferConfig {
    fn default() -> Self {
        Self {
            offer_faster_paths: true,
        }
    }
}

pub(super) fn offers_enabled() -> bool {
    qol_runtime::plugin_config::load::<OfferConfig>().offer_faster_paths
}

const MAX_AGE: Duration = Duration::from_secs(30);
static LISTING: Mutex<Option<(Instant, Value)>> = Mutex::new(None);

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct AppListRow {
    id: String,
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    state_text: Option<String>,
    on: bool,
}

pub(super) fn known_apps() -> Vec<AppRow> {
    match apps::refresh(is_changed) {
        Ok(apps) => apps,
        Err(error) => {
            log::debug!("the running apps are not looked at: {error}");
            apps::remembered()
        }
    }
}

fn is_changed(app: &AppRow) -> bool {
    matches!(
        host_change::state(app),
        ChangeState::On | ChangeState::Drifted(_)
    )
}

pub(super) fn listing() -> Value {
    let mut listing = LISTING.lock();
    if let Some((_, rows)) = listing.as_ref().filter(|(at, _)| at.elapsed() < MAX_AGE) {
        return rows.clone();
    }
    let rows = app_rows(&known_apps(), host_change::state);
    *listing = Some((Instant::now(), rows.clone()));
    rows
}

pub(super) fn invalidate_listing() {
    LISTING.lock().take();
}

fn app_rows(known: &[AppRow], state_of: impl Fn(&AppRow) -> ChangeState) -> Value {
    let rows: Vec<AppListRow> = known
        .iter()
        .map(|app| app_row(app, &state_of(app)))
        .collect();
    json!({ "count": rows.len(), "items": rows })
}

fn app_row(app: &AppRow, state: &ChangeState) -> AppListRow {
    AppListRow {
        id: app.id.clone(),
        name: app.name.clone(),
        state_text: state_text(state),
        on: matches!(state, ChangeState::On | ChangeState::Drifted(_)),
    }
}

fn state_text(state: &ChangeState) -> Option<String> {
    match state {
        ChangeState::Off | ChangeState::On => None,
        ChangeState::Drifted(why) => Some(why.clone()),
        ChangeState::Unavailable(why) => Some(format!("Not available: {why}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_turned_on_or_drifted_app_shows_as_on() {
        let cases = [
            (ChangeState::Off, false),
            (ChangeState::On, true),
            (ChangeState::Drifted("the wrapper differs".into()), true),
            (ChangeState::Unavailable("dpkg is missing".into()), false),
        ];
        for (index, (state, on)) in cases.into_iter().enumerate() {
            let row = app_row(&AppRow::discord(), &state);

            assert_eq!(row.on, on, "case: {index}");
        }
    }

    #[test]
    fn only_problems_add_a_subtitle_to_the_app_name() {
        for state in [ChangeState::Off, ChangeState::On] {
            let payload = app_rows(&[AppRow::slack()], |_| state.clone());
            assert!(payload["items"][0].get("state_text").is_none());
        }
        let missing = ChangeState::Unavailable("Discord is not installed".into());
        let changed = ChangeState::Drifted("The launcher changed.".into());
        assert_eq!(
            state_text(&missing).as_deref(),
            Some("Not available: Discord is not installed")
        );
        assert_eq!(
            state_text(&changed).as_deref(),
            Some("The launcher changed.")
        );
    }

    #[test]
    fn the_query_lists_every_known_app_in_the_order_given() {
        let known = [AppRow::slack(), AppRow::discord()];

        let payload = app_rows(&known, |app| {
            if app.id == "slack" {
                ChangeState::On
            } else {
                ChangeState::Off
            }
        });

        let ids: Vec<&str> = payload["items"]
            .as_array()
            .expect("items is a list")
            .iter()
            .filter_map(|row| row["id"].as_str())
            .collect();
        assert_eq!(ids, ["slack", "discord"]);
        assert_eq!(payload["count"], 2);
        assert_eq!(payload["items"][0]["on"], true);
        assert_eq!(payload["items"][1]["on"], false);
        assert_eq!(payload["items"][0]["name"], "Slack");
    }

    #[test]
    fn no_known_app_is_an_empty_list() {
        let payload = app_rows(&[], |_| ChangeState::Off);

        assert_eq!(payload["count"], 0);
        assert_eq!(payload["items"], json!([]));
    }

    #[test]
    fn a_missing_config_leaves_the_offers_on() {
        assert!(OfferConfig::default().offer_faster_paths);
        let parsed: OfferConfig = serde_json::from_value(json!({})).expect("empty config");
        assert!(parsed.offer_faster_paths);
        let off: OfferConfig =
            serde_json::from_value(json!({ "offer_faster_paths": false })).expect("config");
        assert!(!off.offer_faster_paths);
    }
}
