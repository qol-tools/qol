use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};

use crate::PLUGIN_ID;

const CONFIG_CONTRACT: &str = qol_config::plugin_config_contract!();

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Config {
    pub cursor_per_mouse: bool,
    pub cursor_clicks_focus: bool,
    pub cursor_main_mouse: String,
}

pub(crate) fn load() -> Config {
    qol_config::load_plugin_config_from_env_with_contract(PLUGIN_ID, CONFIG_CONTRACT)
}

pub(crate) fn save(config: Config) -> Result<()> {
    let value = serde_json::to_value(&config)?;
    let saved = qol_runtime::PlatformStateClient::from_env().set_plugin_config(PLUGIN_ID, &value);
    ensure!(
        saved || load() == config,
        "qol-tray did not save the choice, try again"
    );
    Ok(())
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
            }
        );
    }
}
