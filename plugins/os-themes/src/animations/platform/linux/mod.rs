use anyhow::{bail, Result};
use qol_desktop_settings::desktop::{classify_desktop, DesktopEnvironment};
use qol_desktop_settings::gsettings;

use crate::animations::{AnimationHost, Switch};

const CINNAMON: &[Switch] = &[
    Switch {
        group: "org.cinnamon",
        name: "desktop-effects-workspace",
        off: "false",
    },
    Switch {
        group: "org.cinnamon",
        name: "startup-animation",
        off: "false",
    },
];

const GNOME: &[Switch] = &[Switch {
    group: "org.gnome.desktop.interface",
    name: "enable-animations",
    off: "false",
}];

pub struct Platform;

impl AnimationHost for Platform {
    fn switches() -> Result<&'static [Switch]> {
        switches_for(&std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default())
    }

    fn read(group: &str, name: &str) -> Result<String> {
        gsettings::get(group, name)
    }

    fn write(group: &str, name: &str, value: &str) -> Result<()> {
        gsettings::set(group, name, value)
    }
}

fn switches_for(desktop: &str) -> Result<&'static [Switch]> {
    match classify_desktop(desktop) {
        DesktopEnvironment::Cinnamon => Ok(CINNAMON),
        DesktopEnvironment::Gnome => Ok(GNOME),
        DesktopEnvironment::Kde | DesktopEnvironment::Unknown => bail!(
            "turning system animations off is supported on GNOME and Cinnamon, not on {desktop:?}"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_supported_desktop_turns_off_its_own_keys() {
        let cases = [
            (
                "X-Cinnamon",
                Some(vec![
                    "org.cinnamon@desktop-effects-workspace",
                    "org.cinnamon@startup-animation",
                ]),
            ),
            (
                "ubuntu:GNOME",
                Some(vec!["org.gnome.desktop.interface@enable-animations"]),
            ),
            ("KDE", None),
            ("Hyprland", None),
            ("", None),
        ];
        for (desktop, expected) in cases {
            let actual = switches_for(desktop)
                .ok()
                .map(|switches| switches.iter().map(Switch::id).collect::<Vec<_>>());
            let expected =
                expected.map(|ids| ids.into_iter().map(str::to_string).collect::<Vec<_>>());
            assert_eq!(actual, expected, "desktop={desktop:?}");
        }
    }
}
