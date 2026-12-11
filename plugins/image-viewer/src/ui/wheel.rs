use gpui::Modifiers;
use qol_gpui::Key;

use crate::config::{WheelAction, WheelConfig};

pub(crate) fn wheel_action(wheel: &WheelConfig, modifiers: &Modifiers) -> WheelAction {
    let secondary = Modifiers::secondary_key();
    let held_other = modifiers.alt
        || (modifiers.control && !secondary.control)
        || (modifiers.platform && !secondary.platform);
    if held_other {
        return WheelAction::Nothing;
    }
    match (modifiers.secondary(), modifiers.shift) {
        (true, true) => WheelAction::Nothing,
        (true, false) => wheel.ctrl,
        (false, true) => wheel.shift,
        (false, false) => wheel.plain,
    }
}

pub(crate) fn wheel_key(wheel: &WheelConfig, action: WheelAction) -> Option<Key> {
    [
        (wheel.plain, Key::WHEEL),
        (wheel.ctrl, Key::WHEEL.secondary()),
        (wheel.shift, Key::WHEEL.shift()),
    ]
    .into_iter()
    .find(|(bound, _)| *bound == action)
    .map(|(_, key)| key)
}

#[cfg(test)]
mod tests {
    use super::{wheel_action, wheel_key};
    use crate::config::{WheelAction, WheelConfig};
    use gpui::Modifiers;
    use qol_gpui::Key;

    fn with_shift(modifiers: Modifiers) -> Modifiers {
        Modifiers {
            shift: true,
            ..modifiers
        }
    }

    #[test]
    fn the_default_wheel_scrolls_zooms_and_goes_sideways() {
        let wheel = WheelConfig::default();
        let cases = [
            ("plain", Modifiers::none(), WheelAction::Scroll),
            ("ctrl", Modifiers::secondary_key(), WheelAction::Zoom),
            ("shift", Modifiers::shift(), WheelAction::ScrollSideways),
        ];
        for (name, modifiers, expected) in cases {
            assert_eq!(wheel_action(&wheel, &modifiers), expected, "{name}");
        }
    }

    #[test]
    fn other_modifiers_and_mixes_do_nothing() {
        let wheel = WheelConfig::default();
        let cases = [
            ("alt", Modifiers::alt()),
            ("ctrl and shift", with_shift(Modifiers::secondary_key())),
            (
                "alt and shift",
                Modifiers {
                    alt: true,
                    shift: true,
                    ..Modifiers::default()
                },
            ),
        ];
        for (name, modifiers) in cases {
            assert_eq!(
                wheel_action(&wheel, &modifiers),
                WheelAction::Nothing,
                "{name}"
            );
        }
    }

    #[test]
    fn a_changed_wheel_follows_the_settings() {
        let wheel = WheelConfig {
            plain: WheelAction::Step,
            ctrl: WheelAction::Scroll,
            shift: WheelAction::Zoom,
        };
        assert_eq!(wheel_action(&wheel, &Modifiers::none()), WheelAction::Step);
        assert_eq!(
            wheel_action(&wheel, &Modifiers::secondary_key()),
            WheelAction::Scroll
        );
        assert_eq!(wheel_action(&wheel, &Modifiers::shift()), WheelAction::Zoom);
    }

    #[test]
    fn the_hint_names_the_first_wheel_bound_to_an_action() {
        let wheel = WheelConfig::default();
        assert_eq!(
            wheel_key(&wheel, WheelAction::Zoom),
            Some(Key::WHEEL.secondary())
        );
        assert_eq!(wheel_key(&wheel, WheelAction::Step), None);
        let stepping = WheelConfig {
            plain: WheelAction::Step,
            ..WheelConfig::default()
        };
        assert_eq!(wheel_key(&stepping, WheelAction::Step), Some(Key::WHEEL));
    }
}
