#[cfg(test)]
mod tests;

use qol_gpui::Key;
use serde::{Deserialize, Serialize};

use crate::PLUGIN_ID;

const CONFIG_CONTRACT: &str = qol_config::plugin_config_contract!();

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) struct ViewerConfig {
    #[serde(default)]
    pub(crate) keys: KeysConfig,
    #[serde(default)]
    pub(crate) wheel: WheelConfig,
    #[serde(default = "shows_title_bar")]
    pub(crate) title_bar: bool,
}

impl Default for ViewerConfig {
    fn default() -> Self {
        Self {
            keys: KeysConfig::default(),
            wheel: WheelConfig::default(),
            title_bar: shows_title_bar(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) struct KeysConfig {
    #[serde(default = "previous_keys")]
    pub(crate) previous: Vec<String>,
    #[serde(default = "next_keys")]
    pub(crate) next: Vec<String>,
    #[serde(default = "zoom_in_keys")]
    pub(crate) zoom_in: Vec<String>,
    #[serde(default = "zoom_out_keys")]
    pub(crate) zoom_out: Vec<String>,
    #[serde(default = "fit_keys")]
    pub(crate) fit: Vec<String>,
    #[serde(default = "close_keys")]
    pub(crate) close: Vec<String>,
}

impl Default for KeysConfig {
    fn default() -> Self {
        Self {
            previous: previous_keys(),
            next: next_keys(),
            zoom_in: zoom_in_keys(),
            zoom_out: zoom_out_keys(),
            fit: fit_keys(),
            close: close_keys(),
        }
    }
}

impl KeysConfig {
    pub(crate) fn lists(&self) -> [&[String]; 6] {
        [
            self.previous.as_slice(),
            self.next.as_slice(),
            self.zoom_in.as_slice(),
            self.zoom_out.as_slice(),
            self.fit.as_slice(),
            self.close.as_slice(),
        ]
    }

    pub(crate) fn unreadable(&self) -> Vec<String> {
        self.lists()
            .into_iter()
            .flatten()
            .filter(|spec| Key::parse(spec).is_none())
            .cloned()
            .collect()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) struct WheelConfig {
    #[serde(default = "plain_wheel")]
    pub(crate) plain: WheelAction,
    #[serde(default = "ctrl_wheel")]
    pub(crate) ctrl: WheelAction,
    #[serde(default = "shift_wheel")]
    pub(crate) shift: WheelAction,
}

impl Default for WheelConfig {
    fn default() -> Self {
        Self {
            plain: plain_wheel(),
            ctrl: ctrl_wheel(),
            shift: shift_wheel(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum WheelAction {
    Scroll,
    ScrollSideways,
    Zoom,
    Step,
    Nothing,
}

fn words(keys: &[&str]) -> Vec<String> {
    keys.iter().map(|key| (*key).to_string()).collect()
}

fn previous_keys() -> Vec<String> {
    words(&["Left", "PageUp"])
}

fn next_keys() -> Vec<String> {
    words(&["Right", "PageDown"])
}

fn zoom_in_keys() -> Vec<String> {
    words(&["Plus", "="])
}

fn zoom_out_keys() -> Vec<String> {
    words(&["-"])
}

fn fit_keys() -> Vec<String> {
    words(&["0"])
}

fn close_keys() -> Vec<String> {
    words(&["Escape"])
}

fn plain_wheel() -> WheelAction {
    WheelAction::Scroll
}

fn ctrl_wheel() -> WheelAction {
    WheelAction::Zoom
}

fn shift_wheel() -> WheelAction {
    WheelAction::ScrollSideways
}

fn shows_title_bar() -> bool {
    true
}

pub(crate) fn contract() -> &'static str {
    CONFIG_CONTRACT
}

pub(crate) fn load() -> ViewerConfig {
    qol_config::load_plugin_config_from_env_with_contract(PLUGIN_ID, CONFIG_CONTRACT)
}

pub(crate) fn inspect(
) -> Result<qol_config::PluginConfigInspection<ViewerConfig>, qol_config::PluginConfigInspectionError>
{
    qol_config::inspect_plugin_config_from_env_with_contract(PLUGIN_ID, CONFIG_CONTRACT)
}
