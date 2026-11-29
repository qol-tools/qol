use crate::key::Key;
use crate::settings_panel::components::SettingsHint;

use super::settle::SETTLE_AFTER;

pub const CONFIRM: &str = "save";
pub const CANCEL: &str = "cancel";
pub const PUT_BACK: &str = "put back";
pub const TYPED_DONE: &str = "done";
pub const USE_PICKS: &str = "use";

pub const SAVE_QUESTION_TITLE: &str = "save changes";
pub const SAVE_ANSWER: &str = "Save changes";
pub const SAVE_VERB: &str = "save";
pub const SAVING_HINT: &str = "saving";
pub const DISCARD_ANSWER: &str = "Discard changes";
pub const DISCARD_VERB: &str = "discard";

pub fn confirm() -> SettingsHint {
    SettingsHint::new(Key::ENTER, CONFIRM)
}

pub fn cancel() -> SettingsHint {
    SettingsHint::new(Key::ESC, CANCEL)
}

pub fn put_back() -> SettingsHint {
    SettingsHint::new(Key::ESC, PUT_BACK)
}

pub fn saving() -> SettingsHint {
    SettingsHint::busy(SAVING_HINT)
}

pub fn settling() -> SettingsHint {
    SettingsHint::busy(format!("writes in {} s", SETTLE_AFTER.as_secs()))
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
        cancel, confirm, put_back, saving, settling, Writing, CANCEL, CONFIRM, DISCARD_ANSWER,
        DISCARD_VERB, PUT_BACK, SAVE_ANSWER, SAVE_QUESTION_TITLE, SAVE_VERB, SAVING_HINT,
        TYPED_DONE, USE_PICKS,
    };
    use crate::key::Key;

    const RETIRED: [&str; 3] = ["Apply", "apply", "Apply changes"];

    #[test]
    fn no_word_the_module_owns_says_apply() {
        let owned = [
            CONFIRM,
            CANCEL,
            PUT_BACK,
            TYPED_DONE,
            USE_PICKS,
            SAVE_QUESTION_TITLE,
            SAVE_ANSWER,
            SAVE_VERB,
            SAVING_HINT,
            DISCARD_ANSWER,
            DISCARD_VERB,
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
    fn the_typed_edit_hints_are_enter_and_escape() {
        let confirm = confirm();
        assert_eq!(confirm.key, Some(Key::ENTER));
        assert_eq!(confirm.label.to_string(), "save");
        assert!(!confirm.busy);
        let cancel = cancel();
        assert_eq!(cancel.key, Some(Key::ESC));
        assert_eq!(cancel.label.to_string(), "cancel");
    }

    #[test]
    fn a_record_being_saved_says_saving_in_a_busy_hint() {
        let saving = saving();
        assert!(saving.busy);
        assert_eq!(saving.key, None);
        assert_eq!(saving.label.to_string(), SAVING_HINT);
    }

    #[test]
    fn the_settle_names_its_three_seconds_and_escape_puts_back() {
        let settling = settling();
        assert!(settling.busy);
        assert_eq!(settling.key, None);
        assert_eq!(settling.label.to_string(), "writes in 3 s");
        let put_back = put_back();
        assert_eq!(put_back.key, Some(Key::ESC));
        assert_eq!(put_back.label.to_string(), "put back");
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
