use super::super::{PanelLook, PanelTone};
use crate::tray::platform::ICON_SIZE;

const ST_WARNING: (u8, u8, u8) = (0xf5, 0x79, 0x3e);
const CINNAMON_COLOR_ICON: u32 = 24;
const CINNAMON_SYMBOLIC_ICON: u32 = 16;

pub(crate) fn current() -> PanelLook {
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    PanelLook {
        tone: PanelTone::Dark,
        update_accent: update_accent(&desktop),
        margin: margin(&desktop),
    }
}

fn margin(desktop: &str) -> u32 {
    if !is_cinnamon(desktop) {
        return 0;
    }
    (ICON_SIZE * CINNAMON_COLOR_ICON / CINNAMON_SYMBOLIC_ICON - ICON_SIZE) / 2
}

fn update_accent(desktop: &str) -> Option<(u8, u8, u8)> {
    is_cinnamon(desktop).then_some(ST_WARNING)
}

fn is_cinnamon(desktop: &str) -> bool {
    desktop.to_ascii_lowercase().contains("cinnamon")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cinnamon_is_found_in_any_desktop_list_position() {
        let cases = [
            ("X-Cinnamon", true),
            ("cinnamon", true),
            ("ubuntu:GNOME", false),
            ("KDE", false),
            ("", false),
        ];
        for (desktop, expected) in cases {
            assert_eq!(is_cinnamon(desktop), expected, "{desktop:?}");
        }
    }

    #[test]
    fn only_cinnamon_gets_the_st_warning_accent() {
        let cases = [
            ("X-Cinnamon", Some(ST_WARNING)),
            ("ubuntu:GNOME", None),
            ("KDE", None),
            ("", None),
        ];
        for (desktop, expected) in cases {
            assert_eq!(update_accent(desktop), expected, "{desktop:?}");
        }
    }

    #[test]
    fn cinnamon_draws_the_art_at_the_size_of_its_symbolic_icons() {
        let canvas = ICON_SIZE + 2 * margin("X-Cinnamon");
        assert_eq!(
            CINNAMON_COLOR_ICON * ICON_SIZE,
            CINNAMON_SYMBOLIC_ICON * canvas
        );
        for desktop in ["ubuntu:GNOME", "KDE", ""] {
            assert_eq!(margin(desktop), 0, "{desktop:?}");
        }
    }

    #[test]
    fn the_panel_tone_is_dark_whatever_the_theme() {
        assert_eq!(current().tone, PanelTone::Dark);
    }
}
