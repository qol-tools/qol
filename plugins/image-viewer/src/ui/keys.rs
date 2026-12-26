use std::collections::BTreeMap;

use qol_gpui::keymap::{Binding, Command, Hint, Keymap};
use qol_gpui::{Key, Word};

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

#[derive(Clone, Copy, Debug)]
pub(crate) struct ViewerMoment {
    pub(crate) previous: bool,
    pub(crate) next: bool,
    pub(crate) zoom_in: bool,
    pub(crate) zoom_out: bool,
    pub(crate) fit: bool,
}

impl Command<ViewerMoment> for ViewerKey {
    fn enabled(self, now: &ViewerMoment) -> bool {
        match self {
            Self::Previous => now.previous,
            Self::Next => now.next,
            Self::ZoomIn => now.zoom_in,
            Self::ZoomOut => now.zoom_out,
            Self::ToggleFit => now.fit,
            Self::Close => true,
        }
    }
}

const VIEWER_KEYS: &[Binding<ViewerKey, ViewerMoment>] = &[
    Binding {
        id: "previous",
        action: Some(ViewerKey::Previous),
        keys: &["Left", "PageUp"],
        shown: None,
        hint: Some(Hint::new(Word::STEP, 1)),
        when: |_| true,
    },
    Binding {
        id: "next",
        action: Some(ViewerKey::Next),
        keys: &["Right", "PageDown"],
        shown: None,
        hint: Some(Hint::new(Word::STEP, 1)),
        when: |_| true,
    },
    Binding {
        id: "zoom_in",
        action: Some(ViewerKey::ZoomIn),
        keys: &["Plus", "="],
        shown: None,
        hint: Some(Hint::new(Word::ZOOM, 1)),
        when: |_| true,
    },
    Binding {
        id: "zoom_out",
        action: Some(ViewerKey::ZoomOut),
        keys: &["-"],
        shown: None,
        hint: Some(Hint::new(Word::ZOOM, 1)),
        when: |_| true,
    },
    Binding {
        id: "fit",
        action: Some(ViewerKey::ToggleFit),
        keys: &["0"],
        shown: None,
        hint: Some(Hint::new(Word::FIT, 1)),
        when: |_| true,
    },
    Binding {
        id: "close",
        action: Some(ViewerKey::Close),
        keys: &["Escape"],
        shown: None,
        hint: Some(Hint::new(Word::CLOSE, 1)),
        when: |_| true,
    },
];

pub(crate) fn viewer_keymap(config: &KeysConfig) -> Keymap<ViewerKey, ViewerMoment> {
    let chosen: BTreeMap<_, _> = VIEWER_KEYS
        .iter()
        .zip(config.lists())
        .map(|(binding, specs)| (binding.id.to_owned(), readable(specs)))
        .collect();
    Keymap::new(VIEWER_KEYS, &chosen)
}

fn readable(specs: &[String]) -> Vec<String> {
    specs
        .iter()
        .filter(|spec| {
            let known = Key::parse(spec).is_some();
            if !known {
                log::warn!("the viewer cannot read the key name {spec:?}, so it does nothing");
            }
            known
        })
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{viewer_keymap, ViewerKey, ViewerMoment};
    use crate::config::KeysConfig;
    use gpui::{Keystroke, Modifiers};
    use qol_gpui::keymap::Keymap;
    use qol_gpui::Key;

    const READY: ViewerMoment = ViewerMoment {
        previous: true,
        next: true,
        zoom_in: true,
        zoom_out: true,
        fit: true,
    };

    fn stroke(key: &str, modifiers: Modifiers) -> Keystroke {
        Keystroke {
            modifiers,
            key: key.to_owned(),
            key_char: None,
        }
    }

    fn defaults() -> Keymap<ViewerKey, ViewerMoment> {
        viewer_keymap(&KeysConfig::default())
    }

    fn hints(keys: &Keymap<ViewerKey, ViewerMoment>, now: &ViewerMoment) -> Vec<(Key, String)> {
        keys.offers(now)
            .iter()
            .map(|offer| (offer.key, offer.label.text().to_owned()))
            .collect()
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
                defaults().action(&stroke(key, none), &READY),
                Some(expected),
                "{key}"
            );
        }
    }

    #[test]
    fn the_table_holds_the_keys_the_config_starts_with() {
        let own = Keymap::fixed(super::VIEWER_KEYS);
        for binding in super::VIEWER_KEYS {
            assert_eq!(
                defaults().keys(binding.id),
                own.keys(binding.id),
                "{}",
                binding.id
            );
        }
    }

    #[test]
    fn shift_still_reaches_plus_and_minus() {
        let shift = Modifiers::shift();
        for (key, expected) in [
            ("=", ViewerKey::ZoomIn),
            ("+", ViewerKey::ZoomIn),
            ("-", ViewerKey::ZoomOut),
        ] {
            assert_eq!(
                defaults().action(&stroke(key, shift), &READY),
                Some(expected),
                "{key}"
            );
        }
    }

    #[test]
    fn chords_and_other_keys_are_left_alone() {
        let keys = defaults();
        assert_eq!(
            keys.action(&stroke("left", Modifiers::control()), &READY),
            None
        );
        assert_eq!(
            keys.action(&stroke("0", Modifiers::secondary_key()), &READY),
            None
        );
        for key in ["a", "enter", "up", "down", "space", "tab", "1"] {
            assert_eq!(
                keys.action(&stroke(key, Modifiers::none()), &READY),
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
        let keys = viewer_keymap(&config);
        let none = Modifiers::none();
        let cases = [
            ("right", Modifiers::control(), Some(ViewerKey::Next)),
            ("right", none, None),
            ("n", none, Some(ViewerKey::Next)),
            ("q", none, Some(ViewerKey::Close)),
            ("escape", none, None),
        ];
        for (key, modifiers, expected) in cases {
            assert_eq!(
                keys.action(&stroke(key, modifiers), &READY),
                expected,
                "{key} with {modifiers:?}"
            );
        }
    }

    #[test]
    fn an_unreadable_key_is_skipped_and_the_rest_still_work() {
        let config = KeysConfig {
            previous: vec!["Ctrl+Nope".to_string(), "b".to_string()],
            next: vec!["Pagedwn".to_string()],
            ..KeysConfig::default()
        };
        let keys = viewer_keymap(&config);
        assert_eq!(
            keys.action(&stroke("b", Modifiers::none()), &READY),
            Some(ViewerKey::Previous)
        );
        assert_eq!(keys.keys("previous"), [Key::letter('b')]);
        assert!(keys.keys("next").is_empty());
    }

    #[test]
    fn the_first_key_of_each_command_names_it_in_the_hint_bar() {
        let expected = [
            ("Left", "step"),
            ("Right", "step"),
            ("Plus", "zoom"),
            ("-", "zoom"),
            ("0", "fit"),
            ("Escape", "close"),
        ]
        .map(|(spec, word)| (Key::parse(spec).expect("a readable key"), word.to_owned()));
        assert_eq!(hints(&defaults(), &READY), expected);
        let without_fit = viewer_keymap(&KeysConfig {
            fit: Vec::new(),
            ..KeysConfig::default()
        });
        assert!(hints(&without_fit, &READY)
            .iter()
            .all(|(_, word)| word != "fit"));
    }

    #[test]
    fn a_lone_picture_that_is_not_drawn_only_closes() {
        let now = ViewerMoment {
            previous: false,
            next: false,
            zoom_in: false,
            zoom_out: false,
            fit: false,
        };
        let keys = defaults();
        assert_eq!(hints(&keys, &now), [(Key::ESC, "close".to_owned())]);
        for key in ["left", "pagedown", "+", "-", "0"] {
            assert_eq!(
                keys.action(&stroke(key, Modifiers::none()), &now),
                None,
                "{key}"
            );
        }
    }

    #[test]
    fn the_first_picture_steps_only_forward_and_the_largest_zooms_only_out() {
        let now = ViewerMoment {
            previous: false,
            zoom_in: false,
            ..READY
        };
        let keys = defaults();
        let shown = hints(&keys, &now);
        assert_eq!(shown[0], (Key::RIGHT, "step".to_owned()));
        assert_eq!(shown[1], (Key::symbol('-'), "zoom".to_owned()));
        assert_eq!(shown.len(), 4);
        for key in ["left", "+"] {
            assert_eq!(
                keys.action(&stroke(key, Modifiers::none()), &now),
                None,
                "{key}"
            );
        }
    }
}
