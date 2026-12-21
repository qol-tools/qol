use gpui::{Keystroke, Modifiers};

use crate::capture::actions::ShotAction;

pub(crate) fn is_standard_copy_chord(keystroke: &Keystroke) -> bool {
    keystroke.key.eq_ignore_ascii_case("c") && keystroke.modifiers == Modifiers::secondary_key()
}

fn is_second_copy_chord(keystroke: &Keystroke) -> bool {
    let secondary_shift = Modifiers {
        shift: true,
        ..Modifiers::secondary_key()
    };
    keystroke.key.eq_ignore_ascii_case("c") && keystroke.modifiers == secondary_shift
}

pub(crate) fn shot_action_for_keystroke(
    keystroke: &Keystroke,
    copy_actions: [ShotAction; 2],
) -> Option<ShotAction> {
    if is_standard_copy_chord(keystroke) {
        return Some(copy_actions[0]);
    }
    if is_second_copy_chord(keystroke) {
        return Some(copy_actions[1]);
    }
    if keystroke.modifiers.modified() {
        return None;
    }

    let accel = keystroke.key.chars().next()?;
    ShotAction::ALL
        .iter()
        .copied()
        .find(|action| action.accel() == accel)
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

    const IMAGE_FIRST: [ShotAction; 2] = [ShotAction::Copy, ShotAction::CopyPath];
    const PATH_FIRST: [ShotAction; 2] = [ShotAction::CopyPath, ShotAction::Copy];

    #[test]
    fn ctrl_c_copies_the_default_and_ctrl_shift_c_the_other() {
        let chord = keystroke("c", Modifiers::secondary_key());
        let shifted = keystroke(
            "c",
            Modifiers {
                shift: true,
                ..Modifiers::secondary_key()
            },
        );

        for (copy, first, second) in [
            (IMAGE_FIRST, ShotAction::Copy, ShotAction::CopyPath),
            (PATH_FIRST, ShotAction::CopyPath, ShotAction::Copy),
        ] {
            assert_eq!(shot_action_for_keystroke(&chord, copy), Some(first));
            assert_eq!(shot_action_for_keystroke(&shifted, copy), Some(second));
        }
    }

    #[test]
    fn plain_accelerators_keep_their_direct_actions() {
        assert_eq!(
            shot_action_for_keystroke(&keystroke("c", Modifiers::none()), PATH_FIRST),
            Some(ShotAction::Copy)
        );
        assert_eq!(
            shot_action_for_keystroke(&keystroke("p", Modifiers::none()), IMAGE_FIRST),
            Some(ShotAction::CopyPath)
        );
        assert_eq!(
            shot_action_for_keystroke(&keystroke("o", Modifiers::none()), IMAGE_FIRST),
            Some(ShotAction::OpenFolder)
        );
    }

    #[test]
    fn unrelated_modified_accelerators_are_ignored() {
        assert_eq!(
            shot_action_for_keystroke(&keystroke("p", Modifiers::secondary_key()), IMAGE_FIRST),
            None
        );
    }
}
