use crate::settings_panel::components::SettingsHint;
use crate::word::Word;

use super::settle::SETTLE_AFTER;

pub const CONFIRM: Word = Word::SAVE;
pub const TYPED_DONE: Word = Word::DONE;
pub const USE_PICKS: Word = Word::USE;

pub const SAVE_QUESTION_TITLE: &str = "save changes";
pub const SAVE_ANSWER: &str = "Save changes";
pub const SAVE_VERB: Word = Word::SAVE;
pub const SAVING_HINT: &str = "saving";
pub const DISCARD_ANSWER: &str = "Discard changes";
pub const DISCARD_VERB: Word = Word::DISCARD;

pub fn saving() -> SettingsHint {
    SettingsHint::busy(SAVING_HINT)
}

pub fn settling() -> SettingsHint {
    SettingsHint::busy(format!(
        "writes in {}",
        crate::format_duration(SETTLE_AFTER.as_secs())
    ))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Writing {
    Arrangement,
    Resolution,
    Primary,
}

impl Writing {
    pub fn label(self) -> &'static str {
        match self {
            Writing::Arrangement => "writing the arrangement",
            Writing::Resolution => "changing the resolution",
            Writing::Primary => "setting the primary display",
        }
    }

    pub fn hint(self) -> SettingsHint {
        SettingsHint::busy(self.label())
    }
}

#[cfg(test)]
mod tests {
    use super::{
        saving, settling, Writing, CONFIRM, DISCARD_ANSWER, DISCARD_VERB, SAVE_ANSWER,
        SAVE_QUESTION_TITLE, SAVE_VERB, SAVING_HINT, TYPED_DONE, USE_PICKS,
    };

    const RETIRED: [&str; 3] = ["Apply", "apply", "Apply changes"];

    #[test]
    fn no_word_the_module_owns_says_apply() {
        let owned = [
            CONFIRM.text(),
            TYPED_DONE.text(),
            USE_PICKS.text(),
            SAVE_QUESTION_TITLE,
            SAVE_ANSWER,
            SAVE_VERB.text(),
            SAVING_HINT,
            DISCARD_ANSWER,
            DISCARD_VERB.text(),
            Writing::Arrangement.label(),
            Writing::Resolution.label(),
            Writing::Primary.label(),
        ];
        for word in owned {
            for retired in RETIRED {
                assert!(
                    !word.to_lowercase().contains(&retired.to_lowercase()),
                    "{word:?} says {retired:?}"
                );
            }
        }
    }

    #[test]
    fn enter_on_a_typed_edit_says_save() {
        assert_eq!(CONFIRM.text(), "save");
    }

    #[test]
    fn a_record_being_saved_says_saving_in_a_busy_hint() {
        let saving = saving();
        assert!(saving.busy);
        assert_eq!(saving.key, None);
        assert_eq!(saving.label.to_string(), SAVING_HINT);
    }

    #[test]
    fn the_settle_names_its_three_seconds() {
        let settling = settling();
        assert!(settling.busy);
        assert_eq!(settling.key, None);
        assert_eq!(settling.label.to_string(), "writes in 3 s");
    }

    #[test]
    fn every_write_names_what_it_writes_in_a_busy_hint() {
        let cases = [
            (Writing::Arrangement, "writing the arrangement"),
            (Writing::Resolution, "changing the resolution"),
            (Writing::Primary, "setting the primary display"),
        ];
        for (writing, label) in cases {
            let hint = writing.hint();
            assert!(hint.busy, "case: {label}");
            assert_eq!(hint.key, None, "case: {label}");
            assert_eq!(hint.label.to_string(), label);
        }
    }
}
