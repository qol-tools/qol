use gpui::{Keystroke, Modifiers};

pub(crate) fn is_standard_copy_chord(keystroke: &Keystroke) -> bool {
    keystroke.key.eq_ignore_ascii_case("c") && keystroke.modifiers == Modifiers::secondary_key()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keystroke(key: &str, modifiers: Modifiers) -> Keystroke {
        Keystroke {
            modifiers,
            key: key.to_string(),
            key_char: None,
        }
    }

    #[test]
    fn only_the_bare_secondary_c_is_the_copy_chord() {
        let secondary = Modifiers::secondary_key();
        let shifted = Modifiers {
            shift: true,
            ..secondary
        };
        assert!(is_standard_copy_chord(&keystroke("c", secondary)));
        assert!(!is_standard_copy_chord(&keystroke("c", shifted)));
        assert!(!is_standard_copy_chord(&keystroke("c", Modifiers::none())));
        assert!(!is_standard_copy_chord(&keystroke("p", secondary)));
    }
}
