use gpui::Keystroke;
use qol_gpui::Key;

use crate::config::KeysConfig;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ViewerKey {
    Previous,
    Next,
    ZoomIn,
    ZoomOut,
    ToggleFit,
    Close,
}

const COMMANDS: [ViewerKey; 6] = [
    ViewerKey::Previous,
    ViewerKey::Next,
    ViewerKey::ZoomIn,
    ViewerKey::ZoomOut,
    ViewerKey::ToggleFit,
    ViewerKey::Close,
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct KeyBindings {
    keys: [Vec<Key>; 6],
}

impl KeyBindings {
    pub(crate) fn new(config: &KeysConfig) -> Self {
        Self {
            keys: config.lists().map(readable),
        }
    }

    pub(crate) fn command(&self, keystroke: &Keystroke) -> Option<ViewerKey> {
        COMMANDS
            .into_iter()
            .zip(&self.keys)
            .find(|(_, keys)| keys.iter().any(|key| key.matches(keystroke)))
            .map(|(command, _)| command)
    }

    pub(crate) fn first(&self, command: ViewerKey) -> Option<Key> {
        COMMANDS
            .into_iter()
            .zip(&self.keys)
            .find(|(candidate, _)| *candidate == command)
            .and_then(|(_, keys)| keys.first().copied())
    }
}

fn readable(specs: &[String]) -> Vec<Key> {
    specs
        .iter()
        .filter_map(|spec| {
            let key = Key::parse(spec);
            if key.is_none() {
                log::warn!("the viewer cannot read the key name {spec:?}, so it does nothing");
            }
            key
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{KeyBindings, ViewerKey};
    use crate::config::KeysConfig;
    use gpui::{Keystroke, Modifiers};
    use qol_gpui::Key;

    fn stroke(key: &str, modifiers: Modifiers) -> Keystroke {
        Keystroke {
            modifiers,
            key: key.to_owned(),
            key_char: None,
        }
    }

    fn defaults() -> KeyBindings {
        KeyBindings::new(&KeysConfig::default())
    }

    #[test]
    fn every_default_key_has_its_command() {
        let none = Modifiers::none();
        let cases = [
            ("left", ViewerKey::Previous),
            ("pageup", ViewerKey::Previous),
            ("right", ViewerKey::Next),
            ("pagedown", ViewerKey::Next),
            ("+", ViewerKey::ZoomIn),
            ("=", ViewerKey::ZoomIn),
            ("-", ViewerKey::ZoomOut),
            ("0", ViewerKey::ToggleFit),
            ("escape", ViewerKey::Close),
        ];
        for (key, expected) in cases {
            assert_eq!(
                defaults().command(&stroke(key, none)),
                Some(expected),
                "{key}"
            );
        }
    }

    #[test]
    fn shift_still_reaches_plus_and_minus() {
        let shift = Modifiers::shift();
        assert_eq!(
            defaults().command(&stroke("=", shift)),
            Some(ViewerKey::ZoomIn)
        );
        assert_eq!(
            defaults().command(&stroke("+", shift)),
            Some(ViewerKey::ZoomIn)
        );
        assert_eq!(
            defaults().command(&stroke("-", shift)),
            Some(ViewerKey::ZoomOut)
        );
    }

    #[test]
    fn chords_and_other_keys_are_left_alone() {
        let bindings = defaults();
        assert_eq!(
            bindings.command(&stroke("left", Modifiers::control())),
            None
        );
        assert_eq!(
            bindings.command(&stroke("0", Modifiers::secondary_key())),
            None
        );
        for key in ["a", "enter", "up", "down", "space", "tab", "1"] {
            assert_eq!(
                bindings.command(&stroke(key, Modifiers::none())),
                None,
                "{key}"
            );
        }
    }

    #[test]
    fn configured_keys_replace_the_defaults() {
        let config = KeysConfig {
            next: vec!["Ctrl+Right".to_string(), "n".to_string()],
            close: vec!["q".to_string()],
            ..KeysConfig::default()
        };
        let bindings = KeyBindings::new(&config);
        assert_eq!(
            bindings.command(&stroke("right", Modifiers::control())),
            Some(ViewerKey::Next)
        );
        assert_eq!(bindings.command(&stroke("right", Modifiers::none())), None);
        assert_eq!(
            bindings.command(&stroke("n", Modifiers::none())),
            Some(ViewerKey::Next)
        );
        assert_eq!(
            bindings.command(&stroke("q", Modifiers::none())),
            Some(ViewerKey::Close)
        );
        assert_eq!(bindings.command(&stroke("escape", Modifiers::none())), None);
    }

    #[test]
    fn an_unreadable_key_is_skipped_and_the_rest_still_work() {
        let config = KeysConfig {
            previous: vec!["Ctrl+Nope".to_string(), "b".to_string()],
            ..KeysConfig::default()
        };
        let bindings = KeyBindings::new(&config);
        assert_eq!(
            bindings.command(&stroke("b", Modifiers::none())),
            Some(ViewerKey::Previous)
        );
        assert_eq!(bindings.first(ViewerKey::Previous), Some(Key::letter('b')));
    }

    #[test]
    fn the_first_key_of_each_command_names_it_in_the_hint_bar() {
        let bindings = defaults();
        assert_eq!(bindings.first(ViewerKey::Previous), Some(Key::LEFT));
        assert_eq!(bindings.first(ViewerKey::Next), Some(Key::RIGHT));
        assert_eq!(bindings.first(ViewerKey::ZoomIn), Some(Key::symbol('+')));
        assert_eq!(bindings.first(ViewerKey::ZoomOut), Some(Key::symbol('-')));
        assert_eq!(bindings.first(ViewerKey::Close), Some(Key::ESC));
        let none = KeyBindings::new(&KeysConfig {
            fit: Vec::new(),
            ..KeysConfig::default()
        });
        assert_eq!(none.first(ViewerKey::ToggleFit), None);
    }
}
