pub const CARD_DESCRIPTION_MAX: usize = 36;

pub const PICTURE_NAMES: &[&str] = &[
    "hold-to-switch",
    "sticky",
    "cycle-once",
    "show-only",
    "icon-corner",
    "aa",
    "desktop-theme",
    "web-theme",
    "swatch",
    "qol-toasts",
    "system-bubbles",
    "both-notices",
    "no-bubbles",
    "launch-app",
    "open-url",
    "bundle-ref",
    "path-ref",
    "name-ref",
    "browser-bundle-ref",
    "browser-path-ref",
    "browser-name-ref",
    "letters",
    "next-window",
    "previous-window",
    "gear",
    "adapter-auto",
    "adapter-chip",
    "schedule-off",
    "schedule-daily",
    "mic-default",
    "usb-mic",
    "webcam",
    "headset",
    "speaker-default",
    "hdmi",
    "headphones",
    "preset",
    "format",
    "copy-image",
    "copy-path",
    "no-terminal",
    "terminal-session",
    "insert-only",
    "insert-submit",
    "prefer-local",
    "local-engine",
    "remote-engine",
    "no-model",
    "model",
    "family-auto",
    "fixed-size",
    "relative-size",
    "display-mode",
    "mouse",
    "trackpad",
    "keyboard",
    "switch",
    "run",
    "pointer-speed",
    "swap-buttons",
    "mouse-scroll",
    "tap-click",
    "touchpad",
    "touchpad-scroll",
    "system-settings",
    "folder",
    "search",
    "remove-app",
    "lock",
    "memory",
    "speed",
    "cursor-grow",
    "theme-toggle",
    "phone",
    "pair-phone",
    "layout",
    "screen-reload",
    "next-output",
    "mic-mute",
    "mic",
    "speaker",
    "app",
    "engine",
    "terminal",
];

pub const PICTURE_FAMILIES: &[(&str, &[&str])] = &[
    (
        "window",
        &[
            "left", "right", "bottom", "maximize", "minimize", "restore", "center",
        ],
    ),
    ("window-move", &["left", "right"]),
    ("window-glide", &["left", "right", "upward", "downward"]),
    (
        "light",
        &[
            "one",
            "auto",
            "toggle",
            "brighter",
            "dimmer",
            "warmer",
            "cooler",
            "color",
            "brightness",
            "temperature",
            "pair",
            "stop-pair",
            "reconnect",
        ],
    ),
    ("light-preset", &["1", "2", "3", "4", "5", "6", "7", "8"]),
    (
        "bluetooth",
        &[
            "device",
            "reconnect",
            "trusted",
            "power",
            "search",
            "stop-search",
        ],
    ),
    ("sessions", &["list", "next", "snapshot", "switchboard"]),
    ("clipboard", &["open", "clear"]),
    ("controller", &["pad", "fix", "reclaim"]),
    ("brightness", &["brighter", "dimmer", "preferred"]),
    ("record", &["area", "screen"]),
    ("screenshot", &["area", "screen", "preview"]),
    ("volume", &["louder", "quieter", "mute"]),
    ("listen", &["start", "stop", "toggle"]),
    ("motion", &["system", "on", "off"]),
    (
        "corner",
        &["top-left", "top-right", "bottom-left", "bottom-right"],
    ),
    ("level", &["1", "2", "3", "4", "5"]),
    (
        "view-size",
        &["compact", "list", "roomy", "icons", "big-icons"],
    ),
    ("sort", &["name", "size", "modified", "kind"]),
    ("wheel", &["scroll", "sideways", "zoom", "step", "nothing"]),
    ("night", &["toggle", "take-over", "leave-alone"]),
    (
        "model-family",
        &[
            "transducer",
            "nemo-transducer",
            "whisper",
            "sense-voice",
            "paraformer",
            "nemo-ctc",
            "moonshine",
        ],
    ),
];

const TILE_PICTURES: [&str; 3] = ["letters", "swatch", "aa"];
const NUMBERED_MAX: u32 = 99;
const MARK_NAME_MAX: usize = 32;

const SWATCH_ARGUMENTS: [&str; 6] = ["amber", "green", "cyan", "magenta", "blue", "violet"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioDirection {
    Input,
    Output,
}

pub fn is_picture_spec(spec: &str) -> bool {
    let (name, argument) = match spec.split_once(':') {
        Some((name, argument)) => (name, Some(argument)),
        None => (spec, None),
    };
    if let Some((_, choices)) = PICTURE_FAMILIES.iter().find(|(family, _)| *family == name) {
        return argument.is_some_and(|value| choices.contains(&value));
    }
    match name {
        "numbered" => argument.is_some_and(is_numbered),
        "mark" => argument.is_some_and(is_mark_name),
        name if !PICTURE_NAMES.contains(&name) => false,
        "icon-corner" => argument.is_some_and(|value| matches!(value, "left" | "right")),
        "aa" => argument.is_some_and(|value| bounded_integer(value, 8, 48)),
        "desktop-theme" => argument.is_some_and(|value| matches!(value, "bone" | "slate")),
        "web-theme" => argument.is_some_and(|value| matches!(value, "slate" | "midnight")),
        "swatch" => argument.is_some_and(is_swatch),
        "letters" => argument.is_some_and(|value| text_without_whitespace(value, 1, 3)),
        "preset" => argument.is_some_and(preset_pair),
        "format" => argument.is_some_and(|value| text_without_whitespace(value, 1, 5)),
        "terminal-session" => argument.is_some_and(|value| text_length(value, 1, 24)),
        "local-engine" => argument.is_some_and(|value| text_length(value, 1, 12)),
        "display-mode" => argument.is_some_and(display_mode_size),
        "switch" => argument.is_some_and(|value| matches!(value, "toggle" | "on" | "off")),
        _ => argument.is_none(),
    }
}

pub fn numbered_picture(place: usize, spec: &str) -> Option<String> {
    let numbered = format!("numbered:{place}:{spec}");
    is_picture_spec(&numbered).then_some(numbered)
}

fn is_numbered(argument: &str) -> bool {
    let Some((place, spec)) = argument.split_once(':') else {
        return false;
    };
    let name = spec.split(':').next().unwrap_or_default();
    bounded_integer(place, 2, NUMBERED_MAX)
        && name != "numbered"
        && !TILE_PICTURES.contains(&name)
        && is_picture_spec(spec)
}

fn is_mark_name(value: &str) -> bool {
    text_length(value, 1, MARK_NAME_MAX)
        && value
            .chars()
            .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-')
}

pub fn audio_device_picture(
    entry: &serde_json::Value,
    direction: AudioDirection,
) -> Option<&'static str> {
    match direction {
        AudioDirection::Input => {
            let form_factor = json_property(entry, "device.form_factor");
            if form_factor == Some("webcam") {
                return Some("webcam");
            }
            if form_factor == Some("headset") {
                return Some("headset");
            }
            if json_property(entry, "device.bus") == Some("usb") {
                return Some("usb-mic");
            }
            None
        }
        AudioDirection::Output => {
            let form_factor = json_property(entry, "device.form_factor");
            let active_port = json_string(entry, "active_port");
            if matches!(form_factor, Some("headset") | Some("headphone"))
                || active_port.is_some_and(|port| port.contains("headphone"))
            {
                return Some("headphones");
            }
            let profile = json_property(entry, "device.profile.name");
            let name = json_string(entry, "name");
            let contains_hdmi = |text: &str| text.to_lowercase().contains("hdmi");
            if profile.is_some_and(contains_hdmi)
                || active_port.is_some_and(contains_hdmi)
                || name.is_some_and(contains_hdmi)
            {
                return Some("hdmi");
            }
            None
        }
    }
}

fn json_string<'a>(value: &'a serde_json::Value, key: &str) -> Option<&'a str> {
    value.get(key)?.as_str()
}

fn json_property<'a>(entry: &'a serde_json::Value, name: &str) -> Option<&'a str> {
    entry.get("properties")?.get(name)?.as_str()
}

fn is_swatch(value: &str) -> bool {
    SWATCH_ARGUMENTS.contains(&value)
}

fn display_mode_size(value: &str) -> bool {
    let mut parts = value.split('x');
    let (Some(width), Some(height), None) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    bounded_integer(width, 1, 16384) && bounded_integer(height, 1, 16384)
}

fn bounded_integer(value: &str, min: u32, max: u32) -> bool {
    let Ok(number) = value.parse::<u32>() else {
        return false;
    };
    (min..=max).contains(&number)
}

fn preset_pair(value: &str) -> bool {
    let mut parts = value.split(',');
    let (Some(speed), Some(size), None) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    bounded_integer(speed, 0, 100) && bounded_integer(size, 0, 100)
}

fn text_length(value: &str, min: usize, max: usize) -> bool {
    (min..=max).contains(&value.chars().count())
}

fn text_without_whitespace(value: &str, min: usize, max: usize) -> bool {
    text_length(value, min, max) && !value.chars().any(char::is_whitespace)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn input_webcam_form_factor_draws_a_webcam() {
        let entry = json!({
            "name": "alsa_input.usb-camera",
            "active_port": null,
            "properties": {
                "device.form_factor": "webcam",
                "device.bus": "usb",
                "device.profile.name": "mono-fallback",
            },
        });
        assert_eq!(
            audio_device_picture(&entry, AudioDirection::Input),
            Some("webcam")
        );
    }

    #[test]
    fn input_headset_form_factor_draws_a_headset() {
        let entry = json!({
            "name": "alsa_input.usb-headset",
            "active_port": "headset-input",
            "properties": { "device.form_factor": "headset", "device.bus": "usb" },
        });
        assert_eq!(
            audio_device_picture(&entry, AudioDirection::Input),
            Some("headset")
        );
    }

    #[test]
    fn input_usb_bus_draws_a_usb_mic() {
        let entry = json!({
            "name": "alsa_input.usb-mic",
            "active_port": "mic",
            "properties": { "device.form_factor": "internal", "device.bus": "usb" },
        });
        assert_eq!(
            audio_device_picture(&entry, AudioDirection::Input),
            Some("usb-mic")
        );
    }

    #[test]
    fn input_without_a_matching_hint_draws_nothing() {
        let entry = json!({
            "name": "alsa_input.pci-0000_00_1f.3.analog-stereo",
            "active_port": "analog-input",
            "properties": { "device.form_factor": "internal", "device.bus": "pci" },
        });
        assert_eq!(audio_device_picture(&entry, AudioDirection::Input), None);
    }

    #[test]
    fn output_headset_form_factor_draws_headphones() {
        let entry = json!({
            "name": "alsa_output.usb-headset",
            "active_port": null,
            "properties": { "device.form_factor": "headset" },
        });
        assert_eq!(
            audio_device_picture(&entry, AudioDirection::Output),
            Some("headphones")
        );
    }

    #[test]
    fn output_headphone_active_port_draws_headphones() {
        let entry = json!({
            "name": "alsa_output.pci-0000_00_1f.3.analog-stereo",
            "active_port": "headphones-output",
            "properties": { "device.form_factor": "internal" },
        });
        assert_eq!(
            audio_device_picture(&entry, AudioDirection::Output),
            Some("headphones")
        );
    }

    #[test]
    fn output_hdmi_profile_draws_hdmi() {
        let entry = json!({
            "name": "alsa_output.pci-0000_00_1f.3",
            "active_port": "digital-output",
            "properties": { "device.profile.name": "hdmi-stereo" },
        });
        assert_eq!(
            audio_device_picture(&entry, AudioDirection::Output),
            Some("hdmi")
        );
    }

    #[test]
    fn output_hdmi_active_port_draws_hdmi() {
        let entry = json!({
            "name": "alsa_output.pci-0000_00_1f.3",
            "active_port": "hdmi-output-0",
            "properties": { "device.profile.name": "analog-stereo" },
        });
        assert_eq!(
            audio_device_picture(&entry, AudioDirection::Output),
            Some("hdmi")
        );
    }

    #[test]
    fn output_uppercase_hdmi_name_draws_hdmi() {
        let entry = json!({
            "name": "alsa_output.HDMI-0",
            "active_port": null,
            "properties": { "device.profile.name": "analog-stereo" },
        });
        assert_eq!(
            audio_device_picture(&entry, AudioDirection::Output),
            Some("hdmi")
        );
    }

    #[test]
    fn display_mode_specs_need_a_width_and_a_height() {
        for spec in ["display-mode:2560x1440", "display-mode:1x1"] {
            assert!(is_picture_spec(spec), "{spec}");
        }
        for spec in [
            "display-mode",
            "display-mode:",
            "display-mode:0x1440",
            "display-mode:2560",
            "display-mode:2560x",
            "display-mode:ax1440",
        ] {
            assert!(!is_picture_spec(spec), "{spec}");
        }
    }

    #[test]
    fn switch_specs_name_what_a_key_does() {
        for spec in ["switch:toggle", "switch:on", "switch:off"] {
            assert!(is_picture_spec(spec), "{spec}");
        }
        for spec in ["switch", "switch:", "switch:flip"] {
            assert!(!is_picture_spec(spec), "{spec}");
        }
    }

    #[test]
    fn families_take_only_their_own_words() {
        for (family, choices) in PICTURE_FAMILIES {
            assert!(!is_picture_spec(family), "{family}");
            assert!(!is_picture_spec(&format!("{family}:")), "{family}:");
            assert!(
                !is_picture_spec(&format!("{family}:other")),
                "{family}:other"
            );
            for choice in *choices {
                let spec = format!("{family}:{choice}");
                assert!(is_picture_spec(&spec), "{spec}");
            }
        }
    }

    #[test]
    fn a_repeated_picture_takes_a_number_and_a_tile_picture_does_not() {
        assert_eq!(
            numbered_picture(2, "light:one").as_deref(),
            Some("numbered:2:light:one")
        );
        for (place, spec) in [
            (1, "mouse"),
            (100, "mouse"),
            (2, "letters:AT"),
            (2, "swatch:amber"),
            (2, "aa:22"),
            (2, "numbered:3:mouse"),
            (2, "nothing-drawn"),
        ] {
            assert_eq!(numbered_picture(place, spec), None, "{place} {spec}");
        }
    }

    #[test]
    fn a_mark_is_named_in_small_letters_digits_and_dashes() {
        for spec in ["mark:sound", "mark:cli-sessions"] {
            assert!(is_picture_spec(spec), "{spec}");
        }
        for spec in ["mark", "mark:", "mark:Sound", "mark:a\"b", "mark:a b"] {
            assert!(!is_picture_spec(spec), "{spec}");
        }
    }

    #[test]
    fn output_without_a_matching_hint_draws_nothing() {
        let entry = json!({
            "name": "alsa_output.pci-0000_00_1f.3.analog-stereo",
            "active_port": "analog-output",
            "properties": { "device.form_factor": "speaker", "device.bus": "pci" },
        });
        assert_eq!(audio_device_picture(&entry, AudioDirection::Output), None);
    }
}
