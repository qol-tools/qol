use std::collections::BTreeMap;

use anyhow::Result;
use qol_runtime::protocol::NotificationLevel;
use serde::{Deserialize, Serialize};

use crate::PLUGIN_ID;

const CONFIG_CONTRACT: &str = qol_config::plugin_config_contract!();

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Config {
    pub cursor_per_mouse: bool,
    pub cursor_clicks_focus: bool,
    pub cursor_main_mouse: String,
    pub cursor_dots: BTreeMap<String, DotChoice>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct DotChoice {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u16>,
}

pub(crate) fn load() -> Config {
    qol_config::load_plugin_config_from_env_with_contract(PLUGIN_ID, CONFIG_CONTRACT)
}

pub(crate) fn save(config: &Config) -> Result<()> {
    let id = qol_config::plugin_id_from_env(PLUGIN_ID);
    qol_plugin_api::host_exec::save_plugin_config_keys(&id, &serde_json::to_value(config)?)?;
    Ok(())
}

pub(crate) fn tell_unsaved(error: &anyhow::Error) {
    log::warn!("could not save a cursor choice: {error:#}");
    qol_runtime::PlatformStateClient::from_env().send_notification(
        "Your cursor choice was not saved",
        "It lasts until Input restarts. Choose it again to save it.",
        NotificationLevel::Warn,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mice_share_one_cursor_until_the_user_asks() {
        let defaults: Config = qol_config::typed_defaults_from_contract(CONFIG_CONTRACT).unwrap();
        assert_eq!(
            defaults,
            Config {
                cursor_per_mouse: false,
                cursor_clicks_focus: true,
                cursor_main_mouse: String::new(),
                cursor_dots: BTreeMap::new(),
            }
        );
    }
}
