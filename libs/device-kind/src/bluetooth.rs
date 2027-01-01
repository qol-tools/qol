use crate::{reported, DeviceKind};

const HID_SERVICE: &str = "00001812-0000-1000-8000-00805f9b34fb";
const AUDIO_SINK_SERVICE: &str = "0000110b-0000-1000-8000-00805f9b34fb";

pub fn from_bluetooth(
    class: Option<u32>,
    icon: Option<&str>,
    services: &[String],
) -> Option<DeviceKind> {
    let reported = [
        class.and_then(from_class),
        icon.and_then(from_icon),
        from_services(services),
    ];
    let named = || reported.into_iter().flatten();
    named()
        .find(|kind| kind.is_exact())
        .or_else(|| named().next())
}

fn from_class(class: u32) -> Option<DeviceKind> {
    let minor = (class >> 2) & 0x3f;
    Some(match (class >> 8) & 0x1f {
        0x01 => DeviceKind::Computer,
        0x02 => DeviceKind::Phone,
        0x03 => DeviceKind::Network,
        0x04 => sound_class(minor),
        0x05 => input_class(minor),
        0x06 if class & 0x80 != 0 => DeviceKind::Printer,
        0x06 if class & 0x20 != 0 => DeviceKind::Camera,
        0x06 => DeviceKind::Screen,
        0x07 => DeviceKind::Wearable,
        0x08 => DeviceKind::Toy,
        _ => return None,
    })
}

fn sound_class(minor: u32) -> DeviceKind {
    match minor {
        0x01 | 0x02 => DeviceKind::Headset,
        0x05 | 0x07 | 0x08 | 0x0a => DeviceKind::Speaker,
        0x04 => DeviceKind::Microphone,
        0x06 => DeviceKind::Headphones,
        0x0c | 0x0d => DeviceKind::Camera,
        0x0e | 0x0f => DeviceKind::Screen,
        _ => DeviceKind::Sound,
    }
}

fn input_class(minor: u32) -> DeviceKind {
    match (minor >> 4, minor & 0x0f) {
        (_, 0x01 | 0x02) => DeviceKind::GameController,
        (0x01, _) => DeviceKind::Keyboard,
        (0x02, _) => DeviceKind::Mouse,
        (0x03, _) => DeviceKind::KeyboardAndMouse,
        _ => DeviceKind::Input,
    }
}

fn from_icon(icon: &str) -> Option<DeviceKind> {
    Some(match icon {
        reported::HEADPHONES_ICON => DeviceKind::Headphones,
        reported::HEADSET_ICON => DeviceKind::Headset,
        reported::SPEAKERS_ICON | reported::OTHER_SOUND_ICON => DeviceKind::Speaker,
        reported::KEYBOARD_ICON => DeviceKind::Keyboard,
        reported::MOUSE_ICON => DeviceKind::Mouse,
        reported::GAME_CONTROLLER_ICON => DeviceKind::GameController,
        reported::TABLET_ICON => DeviceKind::Tablet,
        "phone" => DeviceKind::Phone,
        "computer" => DeviceKind::Computer,
        "camera-photo" | "camera-video" => DeviceKind::Camera,
        "printer" => DeviceKind::Printer,
        "video-display" => DeviceKind::Screen,
        "multimedia-player" => DeviceKind::MediaPlayer,
        "modem" | "network-wireless" => DeviceKind::Network,
        icon if icon.starts_with("audio-") => DeviceKind::Sound,
        icon if icon.starts_with("input-") => DeviceKind::Input,
        _ => return None,
    })
}

fn from_services(services: &[String]) -> Option<DeviceKind> {
    let has = |wanted: &str| {
        services
            .iter()
            .any(|service| service.eq_ignore_ascii_case(wanted))
    };
    if has(HID_SERVICE) {
        return Some(DeviceKind::Input);
    }
    has(AUDIO_SINK_SERVICE).then_some(DeviceKind::Sound)
}

#[cfg(test)]
mod tests {
    use super::{from_bluetooth, AUDIO_SINK_SERVICE, HID_SERVICE};
    use crate::DeviceKind;

    type Case<'a> = (
        Option<u32>,
        Option<&'a str>,
        &'a [&'a str],
        Option<DeviceKind>,
    );

    #[test]
    fn a_device_is_what_its_class_then_its_icon_then_its_services_say() {
        let hid = HID_SERVICE.to_uppercase();
        let cases: &[Case] = &[
            (Some(0x240404), None, &[], Some(DeviceKind::Headset)),
            (Some(0x240418), None, &[], Some(DeviceKind::Headphones)),
            (Some(0x240414), None, &[], Some(DeviceKind::Speaker)),
            (
                Some(0x240414),
                Some("audio-headset"),
                &[],
                Some(DeviceKind::Speaker),
            ),
            (Some(0x240408), None, &[], Some(DeviceKind::Headset)),
            (Some(0x240428), None, &[], Some(DeviceKind::Speaker)),
            (
                Some(0x240400),
                Some("audio-headphones"),
                &[],
                Some(DeviceKind::Headphones),
            ),
            (Some(0x240400), None, &[], Some(DeviceKind::Sound)),
            (None, Some("audio-card"), &[], Some(DeviceKind::Speaker)),
            (None, Some("audio-speakers"), &[], Some(DeviceKind::Speaker)),
            (None, Some("audio-thing"), &[], Some(DeviceKind::Sound)),
            (
                Some(0x5a020c),
                Some("unknown-thing"),
                &[],
                Some(DeviceKind::Phone),
            ),
            (Some(0x002540), None, &[], Some(DeviceKind::Keyboard)),
            (Some(0x002580), None, &[], Some(DeviceKind::Mouse)),
            (
                Some(0x0025c0),
                None,
                &[],
                Some(DeviceKind::KeyboardAndMouse),
            ),
            (Some(0x002508), None, &[], Some(DeviceKind::GameController)),
            (Some(0x000680), None, &[], Some(DeviceKind::Printer)),
            (None, Some("input-mouse"), &[&hid], Some(DeviceKind::Mouse)),
            (None, None, &[&hid], Some(DeviceKind::Input)),
            (None, None, &[AUDIO_SINK_SERVICE], Some(DeviceKind::Sound)),
            (Some(0x001f00), None, &[], None),
            (None, None, &[], None),
        ];
        for (class, icon, services, expected) in cases {
            let services = services
                .iter()
                .map(|service| (*service).to_owned())
                .collect::<Vec<_>>();
            assert_eq!(
                from_bluetooth(*class, *icon, &services),
                *expected,
                "{class:x?} {icon:?} {services:?}"
            );
        }
    }
}
