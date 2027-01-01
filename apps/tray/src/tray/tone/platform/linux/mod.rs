mod cinnamon_panel;

use super::super::{PanelLook, PanelTone};
use crate::tray::platform::ICON_SIZE;
use cinnamon_panel::SlotSizes;

const ST_WARNING: (u8, u8, u8) = (0xf5, 0x79, 0x3e);

pub(crate) fn current() -> PanelLook {
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    PanelLook {
        tone: PanelTone::Dark,
        update_accent: update_accent(&desktop),
        margin: margin_on(&desktop, cinnamon_panel::slot_sizes),
    }
}

fn margin_on(desktop: &str, slot_sizes: impl FnOnce() -> Option<SlotSizes>) -> u32 {
    is_cinnamon(desktop)
        .then(slot_sizes)
        .flatten()
        .map_or(0, margin)
}

fn margin(slot: SlotSizes) -> u32 {
    let excess = (slot.color / slot.symbolic - 1.0).max(0.0);
    (f64::from(ICON_SIZE) * excess / 2.0).round() as u32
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
    fn the_art_is_drawn_at_the_size_of_the_symbolic_icons_beside_it() {
        let cases = [
            (24.0, 16.0),
            (32.0, 28.0),
            (32.0, 16.0),
            (48.0, 28.0),
            (22.0, 20.0),
            (40.0, 40.0),
        ];
        for (color, symbolic) in cases {
            let canvas = f64::from(ICON_SIZE + 2 * margin(SlotSizes { color, symbolic }));
            let drawn = color * f64::from(ICON_SIZE) / canvas;
            assert!(
                (drawn - symbolic).abs() <= 0.6,
                "{color}/{symbolic}: drawn at {drawn}"
            );
        }
    }

    #[test]
    fn art_already_smaller_than_the_icons_beside_it_fills_its_slot() {
        for (color, symbolic) in [(16.0, 28.0), (24.0, 24.0)] {
            assert_eq!(margin(SlotSizes { color, symbolic }), 0);
        }
    }

    #[test]
    fn the_art_fills_its_slot_on_other_desktops_and_without_panel_sizes() {
        let sizes = Some(SlotSizes {
            color: 24.0,
            symbolic: 16.0,
        });
        assert!(margin_on("X-Cinnamon", || sizes) > 0);
        assert_eq!(margin_on("X-Cinnamon", || None), 0);
        for desktop in ["ubuntu:GNOME", "KDE", ""] {
            assert_eq!(margin_on(desktop, || sizes), 0, "{desktop:?}");
        }
    }

    #[test]
    fn the_panel_tone_is_dark_whatever_the_theme() {
        assert_eq!(current().tone, PanelTone::Dark);
    }
}
