use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::apps::{AppRow, Evidence, APPS};
use crate::host_change::ChangeState;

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

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct AppListRow {
    id: &'static str,
    name: &'static str,
    state_text: String,
    can_turn_on: bool,
    can_turn_off: bool,
}

pub(super) fn app_rows(state_of: impl Fn(&AppRow) -> ChangeState) -> Value {
    let rows: Vec<AppListRow> = APPS
        .iter()
        .map(|app| app_row(app, &state_of(app)))
        .collect();
    json!({ "count": rows.len(), "items": rows })
}

fn app_row(app: &AppRow, state: &ChangeState) -> AppListRow {
    AppListRow {
        id: app.id,
        name: app.name,
        state_text: state_text(app, state),
        can_turn_on: matches!(state, ChangeState::Off),
        can_turn_off: matches!(state, ChangeState::On | ChangeState::Drifted(_)),
    }
}

fn state_text(app: &AppRow, state: &ChangeState) -> String {
    match state {
        ChangeState::Off => match app.evidence {
            Evidence::Verified => "Off. Starts the usual way.".into(),
            Evidence::Unverified => {
                "Off. Starts the usual way. qol has not tested this app yet.".into()
            }
        },
        ChangeState::On => match app.evidence {
            Evidence::Verified => "On. Every start takes the faster path.".into(),
            Evidence::Unverified => {
                "On. Every start takes the faster path. qol has not tested this app yet.".into()
            }
        },
        ChangeState::Drifted(why) => {
            format!("Something changed it since qol turned it on: {why}. Turn it off and on again.")
        }
        ChangeState::Unavailable(why) => format!("Not available: {why}"),
    }
}

#[cfg(test)]
mod tests {
    use crate::apps;

    use super::*;

    fn discord() -> &'static AppRow {
        apps::row("discord").expect("the app table has Discord")
    }

    #[test]
    fn only_the_states_that_can_move_enable_their_button() {
        let cases = [
            (ChangeState::Off, true, false),
            (ChangeState::On, false, true),
            (
                ChangeState::Drifted("the wrapper differs".into()),
                false,
                true,
            ),
            (
                ChangeState::Unavailable("dpkg is missing".into()),
                false,
                false,
            ),
        ];
        for (index, (state, can_turn_on, can_turn_off)) in cases.into_iter().enumerate() {
            let row = app_row(discord(), &state);

            assert_eq!(row.can_turn_on, can_turn_on, "case: {index}");
            assert_eq!(row.can_turn_off, can_turn_off, "case: {index}");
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
            let row = app_row(discord(), &state);

            assert!(row.state_text.contains(words), "text: {}", row.state_text);
            assert!(
                !row.state_text.contains('\u{2014}'),
                "text: {}",
                row.state_text
            );
        }
    }

    #[test]
    fn an_app_qol_has_not_tested_says_so() {
        let untested = apps::APPS
            .iter()
            .find(|app| matches!(app.evidence, Evidence::Unverified))
            .expect("the table has an untested app");

        assert!(app_row(untested, &ChangeState::Off)
            .state_text
            .contains("not tested"));
        assert!(!app_row(discord(), &ChangeState::Off)
            .state_text
            .contains("not tested"));
    }

    #[test]
    fn the_query_lists_every_app_in_table_order() {
        let payload = app_rows(|_| ChangeState::Off);

        let ids: Vec<&str> = payload["items"]
            .as_array()
            .expect("items is a list")
            .iter()
            .filter_map(|row| row["id"].as_str())
            .collect();
        assert_eq!(ids, APPS.iter().map(|app| app.id).collect::<Vec<_>>());
        assert_eq!(payload["count"], APPS.len());
        assert_eq!(payload["items"][0]["can_turn_on"], true);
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
