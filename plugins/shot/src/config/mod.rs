use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

const CONFIG_CONTRACT: &str = qol_config::plugin_config_contract!();

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Config {
    #[serde(default)]
    pub audio: AudioConfig,
    #[serde(default)]
    pub video: VideoConfig,
    #[serde(default)]
    pub capture: CaptureConfig,
    #[serde(default)]
    pub shortcuts: ShortcutsConfig,
    #[serde(default)]
    pub editor_keys: BTreeMap<String, Vec<String>>,
    #[serde(default = "default_true")]
    pub title_bar: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            audio: AudioConfig::default(),
            video: VideoConfig::default(),
            capture: CaptureConfig::default(),
            shortcuts: ShortcutsConfig::default(),
            editor_keys: BTreeMap::new(),
            title_bar: default_true(),
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct ShortcutsConfig {
    #[serde(default)]
    pub copy_command: CopyCommand,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CopyCommand {
    #[default]
    #[serde(alias = "platform_default")]
    CopyImage,
    CopyPath,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CaptureConfig {
    #[serde(default = "default_true")]
    pub include_window_frame: bool,
    #[serde(default = "default_true")]
    pub pin_border: bool,
    #[serde(default)]
    pub open_folder_after_save: bool,
}

impl Default for CaptureConfig {
    fn default() -> Self {
        Self {
            include_window_frame: true,
            pin_border: true,
            open_folder_after_save: false,
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct AudioConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_audio_inputs")]
    pub inputs: Vec<String>,
    #[serde(default = "default_string_default")]
    pub mic_device: String,
    #[serde(default = "default_string_default")]
    pub system_device: String,
    #[serde(default)]
    pub apps: Vec<String>,
    #[serde(default)]
    pub on_screen_app: bool,
}

impl Default for AudioConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            inputs: default_audio_inputs(),
            mic_device: default_string_default(),
            system_device: default_string_default(),
            apps: Vec::new(),
            on_screen_app: false,
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct VideoConfig {
    #[serde(default = "default_crf")]
    pub crf: i32,
    #[serde(default = "default_preset")]
    pub preset: String,
    #[serde(default = "default_framerate")]
    pub framerate: u32,
    #[serde(default = "default_format")]
    pub format: String,
}

impl Default for VideoConfig {
    fn default() -> Self {
        Self {
            crf: default_crf(),
            preset: default_preset(),
            framerate: default_framerate(),
            format: default_format(),
        }
    }
}

fn default_true() -> bool {
    true
}

fn default_audio_inputs() -> Vec<String> {
    vec!["mic".to_string()]
}

fn default_string_default() -> String {
    "default".to_string()
}

fn default_crf() -> i32 {
    18
}

fn default_preset() -> String {
    "veryfast".to_string()
}

fn default_framerate() -> u32 {
    60
}

fn default_format() -> String {
    "mov".to_string()
}

#[cfg(test)]
fn contract_defaults() -> Config {
    qol_config::typed_defaults_from_contract(CONFIG_CONTRACT).expect("contract defaults must parse")
}

pub(crate) fn contract() -> &'static str {
    CONFIG_CONTRACT
}

pub fn load() -> Config {
    qol_config::load_plugin_config_from_env_with_contract(crate::PLUGIN_ID, CONFIG_CONTRACT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contract_defaults_match_runtime_fallbacks() {
        qol_config::validate_contract_defaults_match_type::<Config>(CONFIG_CONTRACT).unwrap();

        let defaults = contract_defaults();
        assert_eq!(defaults.audio.inputs, default_audio_inputs());
        assert_eq!(defaults.audio.enabled, default_true());
        assert_eq!(defaults.audio.mic_device, default_string_default());
        assert_eq!(defaults.audio.system_device, default_string_default());
        assert!(defaults.audio.apps.is_empty());
        assert!(!defaults.audio.on_screen_app);
        assert_eq!(defaults.video.crf, default_crf());
        assert_eq!(defaults.video.preset, default_preset());
        assert_eq!(defaults.video.framerate, default_framerate());
        assert_eq!(defaults.video.format, default_format());
        assert!(!defaults.capture.open_folder_after_save);
        assert_eq!(defaults.shortcuts.copy_command, CopyCommand::CopyImage);
        assert!(defaults.title_bar);
        assert!(Config::default().title_bar);
    }
}
