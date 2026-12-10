use gpui::Modifiers;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ViewerKey {
    Previous,
    Next,
    ZoomIn,
    ZoomOut,
    ToggleFit,
    Close,
}

pub(crate) fn viewer_key(key: &str, modifiers: &Modifiers) -> Option<ViewerKey> {
    if modifiers.control || modifiers.alt || modifiers.platform || modifiers.function {
        return None;
    }
    match key {
        "left" | "pageup" => Some(ViewerKey::Previous),
        "right" | "pagedown" => Some(ViewerKey::Next),
        "+" | "=" | "plus" | "add" => Some(ViewerKey::ZoomIn),
        "-" | "_" | "minus" | "subtract" => Some(ViewerKey::ZoomOut),
        "0" => Some(ViewerKey::ToggleFit),
        "escape" => Some(ViewerKey::Close),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{viewer_key, ViewerKey};
    use gpui::Modifiers;

    #[test]
    fn every_hinted_key_has_its_command() {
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
            assert_eq!(viewer_key(key, &none), Some(expected), "{key}");
        }
    }

    #[test]
    fn shift_still_reaches_plus_and_minus() {
        let shift = Modifiers::shift();
        assert_eq!(viewer_key("=", &shift), Some(ViewerKey::ZoomIn));
        assert_eq!(viewer_key("+", &shift), Some(ViewerKey::ZoomIn));
        assert_eq!(viewer_key("-", &shift), Some(ViewerKey::ZoomOut));
    }

    #[test]
    fn chords_and_other_keys_are_left_alone() {
        assert_eq!(viewer_key("left", &Modifiers::control()), None);
        assert_eq!(viewer_key("0", &Modifiers::secondary_key()), None);
        for key in ["a", "enter", "up", "down", "space", "tab", "1"] {
            assert_eq!(viewer_key(key, &Modifiers::none()), None, "{key}");
        }
    }
}
