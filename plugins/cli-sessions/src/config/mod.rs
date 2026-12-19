use serde::{Deserialize, Serialize};

use crate::PLUGIN_ID;

pub use qol_gpui::placement::Corner;

const CONFIG_CONTRACT: &str = qol_config::plugin_config_contract!();
pub(crate) type ConfigInspection = qol_config::PluginConfigInspection<CliSessionsConfig>;

pub fn contract() -> &'static str {
    CONFIG_CONTRACT
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
#[serde(default)]
pub struct CliSessionsConfig {
    pub corner: Option<String>,
    pub service_commands: Vec<String>,
    pub switchboard_harness: Option<String>,
    pub switchboard_model: Option<String>,
    pub switchboard_pi_model: Option<String>,
    pub switchboard_agy_model: Option<String>,
    pub switchboard_effort: Option<String>,
    pub switchboard_pi_effort: Option<String>,
    pub switchboard_agy_effort: Option<String>,
    pub title_bar: bool,
}

impl CliSessionsConfig {
    pub fn corner(&self) -> Corner {
        parse_corner(self.corner.as_deref().unwrap_or_default())
    }

    pub fn switchboard_harness(&self) -> Option<&str> {
        non_blank(self.switchboard_harness.as_deref())
            .filter(|value| !value.eq_ignore_ascii_case("auto"))
    }

    pub fn switchboard_model(&self) -> &str {
        non_blank(self.switchboard_model.as_deref())
            .unwrap_or(qol_sessions_engine::switchboard::DEFAULT_MODEL)
    }

    pub fn switchboard_pi_model(&self) -> Option<&str> {
        non_blank(self.switchboard_pi_model.as_deref())
    }

    pub fn switchboard_agy_model(&self) -> Option<&str> {
        non_blank(self.switchboard_agy_model.as_deref())
    }

    pub fn switchboard_effort(&self) -> &str {
        non_blank(self.switchboard_effort.as_deref())
            .unwrap_or(qol_sessions_engine::switchboard::DEFAULT_EFFORT)
    }

    pub fn switchboard_pi_effort(&self) -> &str {
        non_blank(self.switchboard_pi_effort.as_deref())
            .unwrap_or(qol_sessions_engine::switchboard::DEFAULT_EFFORT)
    }

    pub fn switchboard_agy_effort(&self) -> &str {
        non_blank(self.switchboard_agy_effort.as_deref())
            .unwrap_or(qol_sessions_engine::switchboard::DEFAULT_EFFORT)
    }

    pub fn switchboard_profile(&self) -> qol_sessions_engine::switchboard::Profile {
        let harness = self.switchboard_harness().map(str::to_owned);
        let (model, effort) = match harness.as_deref() {
            Some("pi") => (
                self.switchboard_pi_model()
                    .map(str::to_owned)
                    .unwrap_or_else(|| {
                        qol_sessions_engine::switchboard::default_model_for_harness(Some("pi"))
                    }),
                self.switchboard_pi_effort().to_owned(),
            ),
            Some("agy") => (
                self.switchboard_agy_model()
                    .map(str::to_owned)
                    .unwrap_or_else(|| {
                        qol_sessions_engine::switchboard::default_model_for_harness(Some("agy"))
                    }),
                self.switchboard_agy_effort().to_owned(),
            ),
            _ => (
                self.switchboard_model().to_owned(),
                self.switchboard_effort().to_owned(),
            ),
        };
        qol_sessions_engine::switchboard::Profile {
            harness,
            model,
            effort,
        }
    }
}

pub fn parse_corner(value: &str) -> Corner {
    match value.trim().to_ascii_lowercase().replace('_', "-").as_str() {
        "top-left" => Corner::TopLeft,
        "bottom-left" => Corner::BottomLeft,
        "bottom-right" => Corner::BottomRight,
        _ => Corner::TopRight,
    }
}

fn non_blank(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| !value.is_empty())
}

pub fn load() -> CliSessionsConfig {
    qol_config::load_plugin_config_from_env_with_contract(PLUGIN_ID, CONFIG_CONTRACT)
}

pub(crate) fn inspect() -> Result<ConfigInspection, qol_config::PluginConfigInspectionError> {
    qol_config::inspect_plugin_config_from_env_with_contract(PLUGIN_ID, CONFIG_CONTRACT)
}

#[cfg(test)]
fn contract_defaults() -> CliSessionsConfig {
    qol_config::typed_defaults_from_contract(CONFIG_CONTRACT).expect("contract defaults must parse")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contract_defaults_match_runtime_type() {
        qol_config::validate_contract_defaults_match_type::<CliSessionsConfig>(CONFIG_CONTRACT)
            .unwrap();

        let defaults = contract_defaults();
        assert_eq!(defaults.corner.as_deref(), Some("top-right"));
        assert!(
            defaults.service_commands.is_empty(),
            "service_commands defaults to an empty editable list"
        );
        assert_eq!(defaults.switchboard_harness(), None);
        assert_eq!(defaults.switchboard_model(), "claude-sonnet-5-5");
        assert_eq!(defaults.switchboard_pi_model(), None);
        assert_eq!(defaults.switchboard_agy_model(), None);
        assert_eq!(defaults.switchboard_effort(), "medium");
        assert_eq!(defaults.switchboard_pi_effort(), "medium");
        assert_eq!(defaults.switchboard_agy_effort(), "medium");
    }

    #[test]
    fn blank_switchboard_fields_fall_back_to_the_profile_defaults() {
        let config = CliSessionsConfig {
            switchboard_harness: Some("auto".to_owned()),
            switchboard_model: Some("  ".to_owned()),
            switchboard_pi_model: Some(" ".to_owned()),
            switchboard_effort: Some(String::new()),
            ..CliSessionsConfig::default()
        };
        assert_eq!(config.switchboard_harness(), None);
        assert_eq!(config.switchboard_model(), "claude-sonnet-5-5");
        assert_eq!(config.switchboard_pi_model(), None);
        assert_eq!(config.switchboard_effort(), "medium");

        let pi_config = CliSessionsConfig {
            switchboard_harness: Some("pi".to_owned()),
            switchboard_model: Some("claude-sonnet-5-5".to_owned()),
            switchboard_pi_model: Some("deepseek-v4-flash".to_owned()),
            ..CliSessionsConfig::default()
        };
        assert_eq!(pi_config.switchboard_harness(), Some("pi"));
        assert_eq!(pi_config.switchboard_profile().model, "deepseek-v4-flash");

        let pi_default = CliSessionsConfig {
            switchboard_harness: Some("pi".to_owned()),
            switchboard_model: Some("claude-sonnet-5-5".to_owned()),
            switchboard_pi_model: None,
            ..CliSessionsConfig::default()
        };
        assert_ne!(
            pi_default.switchboard_profile().model,
            qol_sessions_engine::switchboard::DEFAULT_MODEL
        );

        let agy_config = CliSessionsConfig {
            switchboard_harness: Some("agy".to_owned()),
            switchboard_agy_model: Some("gemini-4-neon-high".to_owned()),
            switchboard_agy_effort: Some("high".to_owned()),
            ..CliSessionsConfig::default()
        };
        assert_eq!(agy_config.switchboard_harness(), Some("agy"));
        assert_eq!(agy_config.switchboard_profile().model, "gemini-4-neon-high");
        assert_eq!(agy_config.switchboard_profile().effort, "high");

        let config = CliSessionsConfig {
            switchboard_harness: Some("claude".to_owned()),
            switchboard_model: Some("claude-opus-5-5".to_owned()),
            switchboard_effort: Some("high".to_owned()),
            ..CliSessionsConfig::default()
        };
        assert_eq!(config.switchboard_harness(), Some("claude"));
        assert_eq!(config.switchboard_model(), "claude-opus-5-5");
        assert_eq!(config.switchboard_effort(), "high");
    }

    #[test]
    fn a_stored_model_and_effort_stay_in_force_while_the_harness_is_auto_or_unset() {
        for harness in [None, Some("auto"), Some(" ")] {
            let config = CliSessionsConfig {
                switchboard_harness: harness.map(str::to_owned),
                switchboard_model: Some("claude-opus-5-5".to_owned()),
                switchboard_effort: Some("high".to_owned()),
                ..CliSessionsConfig::default()
            };
            let profile = config.switchboard_profile();
            assert_eq!(profile.harness, None, "{harness:?}");
            assert_eq!(profile.model, "claude-opus-5-5", "{harness:?}");
            assert_eq!(profile.effort, "high", "{harness:?}");
        }
        let unset = CliSessionsConfig::default().switchboard_profile();
        assert_eq!(unset.model, qol_sessions_engine::switchboard::DEFAULT_MODEL);
        assert_eq!(
            unset.effort,
            qol_sessions_engine::switchboard::DEFAULT_EFFORT
        );
    }
}
