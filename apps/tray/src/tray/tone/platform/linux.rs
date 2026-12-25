use super::super::{PanelLook, PanelTone};

const ST_WARNING: (u8, u8, u8) = (0xf5, 0x79, 0x3e);

pub(crate) fn current() -> PanelLook {
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    PanelLook {
        tone: PanelTone::Dark,
        update_accent: update_accent(&desktop),
    }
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
    fn the_panel_tone_is_dark_whatever_the_theme() {
        assert_eq!(current().tone, PanelTone::Dark);
    }
}
