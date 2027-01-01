use crate::NotHere;
use std::error::Error;
use std::fmt::{self, Display};

const RETRY: &str = "Try again.";
const PRODUCT: &str = "qol";
const OPENING: &str = "Could not ";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CouldNot {
    title: String,
    detail: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal(String);

impl Refusal {
    pub fn new(reason: impl Into<String>) -> Self {
        Self(reason.into())
    }
}

impl Display for Refusal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl Error for Refusal {}

impl Refusal {
    pub fn within<'a>(error: &'a (dyn Error + 'static)) -> Option<&'a Self> {
        std::iter::successors(Some(error), |cause| (*cause).source())
            .find_map(|cause| cause.downcast_ref())
    }
}

pub fn could_not(what: impl Display) -> CouldNot {
    CouldNot {
        title: format!("{OPENING}{what}"),
        detail: RETRY.to_string(),
    }
}

impl CouldNot {
    #[must_use]
    pub fn because(mut self, reason: impl Display) -> Self {
        let Some(reason) = sentence(&reason.to_string()) else {
            return self;
        };
        if !reason.starts_with(OPENING) {
            self.detail = reason;
            return self;
        }
        let (title, detail) = reason
            .split_once(". ")
            .unwrap_or((reason.trim_end_matches('.'), RETRY));
        self.title = title.to_string();
        self.detail = detail.to_string();
        self
    }

    #[must_use]
    pub fn caused_by(self, error: impl AsRef<dyn Error + 'static>) -> Self {
        let error = error.as_ref();
        let chain: Vec<_> = std::iter::successors(Some(error), |cause| (*cause).source())
            .map(|cause| match cause.downcast_ref::<NotHere>() {
                Some(refusal) => refusal.detail(),
                None => cause.to_string(),
            })
            .collect();
        let failure = self.logged(chain.join(": "));
        if let Some(refusal) = Refusal::within(error) {
            return failure.because(refusal);
        }
        match NotHere::within(error) {
            Some(refusal) => failure.because(refusal),
            None => failure,
        }
    }

    #[must_use]
    pub fn logged(self, error: impl Display) -> Self {
        log::warn!("{}: {error:#}", self.title);
        self
    }

    pub fn is_told(reason: &str) -> bool {
        reason.starts_with(OPENING)
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn detail(&self) -> &str {
        &self.detail
    }
}

impl Display for CouldNot {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}. {}", self.title, self.detail)
    }
}

impl From<CouldNot> for String {
    fn from(failure: CouldNot) -> Self {
        failure.to_string()
    }
}

fn sentence(reason: &str) -> Option<String> {
    let reason = reason.trim();
    let mut letters = reason.chars();
    let first = letters.next()?;
    let named = reason.starts_with(PRODUCT)
        || reason
            .split_whitespace()
            .next()
            .is_some_and(|word| word.contains(char::is_uppercase));
    let mut text: String = match named {
        true => reason.to_string(),
        false => first.to_uppercase().chain(letters).collect(),
    };
    if !text.ends_with(['.', '!', '?']) {
        text.push('.');
    }
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::{could_not, CouldNot, Refusal};
    use crate::NotHere;
    use std::error::Error;
    use std::fmt;

    #[derive(Debug)]
    struct Wrapped(Box<dyn Error>);

    impl fmt::Display for Wrapped {
        fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("request to /api/hotkeys failed")
        }
    }

    impl Error for Wrapped {
        fn source(&self) -> Option<&(dyn Error + 'static)> {
            Some(self.0.as_ref())
        }
    }

    fn failed(cause: impl Error + 'static) -> CouldNot {
        let error: Box<dyn Error> = Box::new(Wrapped(Box::new(cause)));
        could_not("save the hotkey").caused_by(error)
    }

    #[test]
    fn only_a_reason_written_for_people_is_shown() {
        assert_eq!(
            failed(Refusal::new("that key is taken")).to_string(),
            "Could not save the hotkey. That key is taken."
        );
        assert_eq!(
            failed(NotHere::new(&["save"], "macOS keeps that key")).to_string(),
            "Could not save the hotkey. macOS keeps that key."
        );
        assert_eq!(
            failed(std::io::Error::from_raw_os_error(2)).to_string(),
            "Could not save the hotkey. Try again."
        );
    }

    #[test]
    fn a_failure_says_what_failed_and_what_to_do() {
        let cases = [
            (None, "Could not save the hotkey. Try again."),
            (Some(""), "Could not save the hotkey. Try again."),
            (Some("  "), "Could not save the hotkey. Try again."),
            (
                Some("another program uses that key"),
                "Could not save the hotkey. Another program uses that key.",
            ),
            (
                Some("qol already uses that key"),
                "Could not save the hotkey. qol already uses that key.",
            ),
            (
                Some("Pick another key."),
                "Could not save the hotkey. Pick another key.",
            ),
            (
                Some("Is it plugged in?"),
                "Could not save the hotkey. Is it plugged in?",
            ),
        ];
        for (reason, text) in cases {
            let failure = could_not("save the hotkey");
            let failure = match reason {
                Some(reason) => failure.because(reason),
                None => failure,
            };
            assert_eq!(failure.to_string(), text);
            assert_eq!(failure.title(), "Could not save the hotkey");
        }
    }

    #[test]
    fn a_reason_that_already_names_the_failure_is_said_once() {
        let cases = [
            (
                "Could not pair the headset",
                "Could not pair the headset. Try again.",
            ),
            (
                "Could not pair the headset. Turn it on. Then pair it.",
                "Could not pair the headset. Turn it on. Then pair it.",
            ),
        ];
        for (reason, text) in cases {
            assert_eq!(could_not("do that").because(reason).to_string(), text);
        }
    }

    #[test]
    fn the_raw_error_never_reaches_the_text() {
        let failure = could_not("open settings").logged("os error 2");
        assert_eq!(failure.to_string(), "Could not open settings. Try again.");
    }
}
