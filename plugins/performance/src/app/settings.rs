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

static LISTING: Mutex<Option<Value>> = Mutex::new(None);

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct AppListRow {
    id: String,
    name: String,
    state_text: String,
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
    if let Some(rows) = LISTING.lock().clone() {
        return rows;
    }
    refresh_listing(&known_apps())
}

pub(super) fn refresh_listing(known: &[AppRow]) -> Value {
    let rows = app_rows(known, host_change::state);
    *LISTING.lock() = Some(rows.clone());
    rows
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

fn state_text(state: &ChangeState) -> String {
    match state {
        ChangeState::Off => "Off. Uses the app’s usual screen capture.".into(),
        ChangeState::On => "On. Uses GPU screen capture at startup.".into(),
        ChangeState::Drifted(why) => {
            format!("Something changed it since qol turned it on: {why}. Turn it off and on again.")
        }
        ChangeState::Unavailable(why) => format!("Not available: {why}"),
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
    fn a_row_says_in_words_where_its_state_stands() {
        let cases = [
            (ChangeState::Off, "Off."),
            (ChangeState::On, "On."),
            (
                ChangeState::Drifted("the wrapper differs".into()),
                "the wrapper differs",
            ),
            (
                ChangeState::Unavailable("Discord is not installed".into()),
                "Not available: Discord is not installed",
            ),
        ];
        for (state, words) in cases {
            let row = app_row(&AppRow::discord(), &state);

            assert!(row.state_text.contains(words), "text: {}", row.state_text);
            assert!(
                !row.state_text.contains('\u{2014}'),
                "text: {}",
                row.state_text
            );
        }
    }

    #[test]
    fn no_row_claims_an_app_is_untested() {
        for state in [ChangeState::Off, ChangeState::On] {
            assert!(!app_row(&AppRow::slack(), &state)
                .state_text
                .contains("tested"));
        }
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
