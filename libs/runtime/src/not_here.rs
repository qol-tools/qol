use std::error::Error;
use std::fmt::{self, Display};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NotHere {
    actions: &'static [&'static str],
    reason: &'static str,
}

impl NotHere {
    pub const fn new(actions: &'static [&'static str], reason: &'static str) -> Self {
        Self { actions, reason }
    }

    pub const fn reason(&self) -> &'static str {
        self.reason
    }

    pub(crate) fn detail(&self) -> String {
        match self.actions {
            [] => self.reason.to_string(),
            actions => format!("{} (actions: {})", self.reason, actions.join(", ")),
        }
    }

    pub fn within<'a>(error: &'a (dyn Error + 'static)) -> Option<&'a Self> {
        std::iter::successors(Some(error), |cause| (*cause).source())
            .find_map(|cause| cause.downcast_ref())
    }
}

impl Display for NotHere {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.reason)
    }
}

impl Error for NotHere {}

impl From<NotHere> for String {
    fn from(refusal: NotHere) -> Self {
        refusal.reason.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::NotHere;

    #[test]
    fn a_refusal_says_why_and_the_log_says_which_actions() {
        for (actions, detail) in [
            (&[][..], "macOS has no lamp"),
            (
                &["lit", "dark"][..],
                "macOS has no lamp (actions: lit, dark)",
            ),
        ] {
            let refusal = NotHere::new(actions, "macOS has no lamp");
            assert_eq!(refusal.detail(), detail);
            assert_eq!(refusal.to_string(), "macOS has no lamp");
            assert_eq!(String::from(refusal), refusal.reason());
            assert_eq!(NotHere::within(&refusal), Some(&refusal));
        }
    }
}
