use crate::{pictures, DeviceKind};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SoundFacts<'a> {
    pub reported: Option<DeviceKind>,
    pub port: Option<&'a str>,
    pub screen: bool,
    pub usb: bool,
}

pub fn output_picture(facts: SoundFacts<'_>) -> &'static str {
    output(facts).picture().unwrap_or(pictures::SPEAKER)
}

pub fn input_picture(facts: SoundFacts<'_>) -> &'static str {
    input(facts).picture().unwrap_or(pictures::MICROPHONE)
}

fn output(facts: SoundFacts<'_>) -> DeviceKind {
    if let Some(worn) = facts.port.and_then(worn_on) {
        return worn;
    }
    if facts.screen {
        return DeviceKind::Screen;
    }
    facts
        .reported
        .filter(|kind| {
            matches!(
                kind,
                DeviceKind::Headphones
                    | DeviceKind::Headset
                    | DeviceKind::Phone
                    | DeviceKind::Screen
            )
        })
        .unwrap_or(DeviceKind::Speaker)
}

fn input(facts: SoundFacts<'_>) -> DeviceKind {
    match facts.reported {
        Some(DeviceKind::Headset | DeviceKind::Headphones) => return DeviceKind::Headset,
        Some(kind @ (DeviceKind::Webcam | DeviceKind::Phone)) => return kind,
        Some(_) | None => {}
    }
    if facts.port.and_then(worn_on) == Some(DeviceKind::Headset) {
        return DeviceKind::Headset;
    }
    if facts.usb {
        return DeviceKind::UsbMicrophone;
    }
    DeviceKind::Microphone
}

fn worn_on(port: &str) -> Option<DeviceKind> {
    let port = port.to_ascii_lowercase();
    if port.contains("headset") {
        return Some(DeviceKind::Headset);
    }
    port.contains("headphone").then_some(DeviceKind::Headphones)
}

pub fn from_form_factor(form: &str) -> Option<DeviceKind> {
    Some(match form {
        "headphone" => DeviceKind::Headphones,
        "headset" | "hands-free" => DeviceKind::Headset,
        "speaker" | "portable" | "car" | "hifi" => DeviceKind::Speaker,
        "microphone" => DeviceKind::Microphone,
        "webcam" => DeviceKind::Webcam,
        "handset" => DeviceKind::Phone,
        "tv" => DeviceKind::Screen,
        _ => return None,
    })
}

pub fn from_endpoint_form(form: u32) -> Option<DeviceKind> {
    Some(match form {
        1 => DeviceKind::Speaker,
        3 => DeviceKind::Headphones,
        4 => DeviceKind::Microphone,
        5 => DeviceKind::Headset,
        6 => DeviceKind::Phone,
        9 => DeviceKind::Screen,
        _ => return None,
    })
}

pub fn from_stream_terminal(terminal: [u8; 4]) -> Option<DeviceKind> {
    Some(match &terminal {
        b"spkr" | b"lfes" => DeviceKind::Speaker,
        b"hdph" => DeviceKind::Headphones,
        b"hmic" => DeviceKind::Headset,
        b"micr" => DeviceKind::Microphone,
        b"rspk" | b"rmic" => DeviceKind::Phone,
        b"hdmi" | b"dprt" => DeviceKind::Screen,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::{
        from_endpoint_form, from_form_factor, from_stream_terminal, input_picture, output_picture,
        SoundFacts,
    };
    use crate::DeviceKind;

    #[test]
    fn an_output_shows_what_it_reports_and_a_speaker_when_it_reports_nothing() {
        let form = |form: &str| SoundFacts {
            reported: from_form_factor(form),
            ..SoundFacts::default()
        };
        let port = |port: &'static str| SoundFacts {
            port: Some(port),
            ..SoundFacts::default()
        };
        let cases = [
            (form("speaker"), "speaker"),
            (form("hands-free"), "headset"),
            (form("headphone"), "headphones"),
            (form("headset"), "headset"),
            (form("tv"), "hdmi"),
            (form("computer"), "speaker"),
            (form("internal"), "speaker"),
            (port("analog-output-headphones"), "headphones"),
            (port("headset-output"), "headset"),
            (port("analog-output-speaker"), "speaker"),
            (
                SoundFacts {
                    port: Some("analog-output-headphones"),
                    ..form("speaker")
                },
                "headphones",
            ),
            (
                SoundFacts {
                    screen: true,
                    ..form("speaker")
                },
                "hdmi",
            ),
            (form("microphone"), "speaker"),
            (
                SoundFacts {
                    screen: true,
                    ..SoundFacts::default()
                },
                "hdmi",
            ),
            (
                SoundFacts {
                    usb: true,
                    ..SoundFacts::default()
                },
                "speaker",
            ),
            (SoundFacts::default(), "speaker"),
        ];
        for (facts, picture) in cases {
            assert_eq!(output_picture(facts), picture, "{facts:?}");
        }
    }

    #[test]
    fn an_input_shows_what_it_reports_and_a_microphone_when_it_reports_nothing() {
        let usb = |form: &str| SoundFacts {
            reported: from_form_factor(form),
            usb: true,
            ..SoundFacts::default()
        };
        let cases = [
            (usb("webcam"), "webcam"),
            (usb("headset"), "headset"),
            (usb("microphone"), "usb-mic"),
            (usb("internal"), "usb-mic"),
            (usb("speaker"), "usb-mic"),
            (usb("headphone"), "headset"),
            (usb("hands-free"), "headset"),
            (
                SoundFacts {
                    reported: from_form_factor("speaker"),
                    port: Some("speaker-input"),
                    ..SoundFacts::default()
                },
                "mic",
            ),
            (
                SoundFacts {
                    port: Some("analog-input-headphone-mic"),
                    ..SoundFacts::default()
                },
                "mic",
            ),
            (
                SoundFacts {
                    port: Some("analog-input-headset-mic"),
                    ..SoundFacts::default()
                },
                "headset",
            ),
            (SoundFacts::default(), "mic"),
        ];
        for (facts, picture) in cases {
            assert_eq!(input_picture(facts), picture, "{facts:?}");
        }
    }

    #[test]
    fn every_system_names_the_same_things() {
        let cases = [
            ("speaker", 1, *b"spkr", DeviceKind::Speaker),
            ("headphone", 3, *b"hdph", DeviceKind::Headphones),
            ("headset", 5, *b"hmic", DeviceKind::Headset),
            ("microphone", 4, *b"micr", DeviceKind::Microphone),
            ("handset", 6, *b"rspk", DeviceKind::Phone),
            ("tv", 9, *b"hdmi", DeviceKind::Screen),
        ];
        for (form, endpoint, terminal, kind) in cases {
            assert_eq!(from_form_factor(form), Some(kind));
            assert_eq!(from_endpoint_form(endpoint), Some(kind));
            assert_eq!(from_stream_terminal(terminal), Some(kind));
        }
        assert_eq!(from_form_factor("internal"), None);
        assert_eq!(from_endpoint_form(2), None);
        assert_eq!(from_stream_terminal(*b"line"), None);
    }
}
