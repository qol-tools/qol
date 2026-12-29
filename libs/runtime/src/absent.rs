use std::fmt::{self, Display};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Absent(String);

pub fn no(what: impl Display) -> Absent {
    Absent(format!("No {what}"))
}

impl Display for Absent {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl From<Absent> for String {
    fn from(absent: Absent) -> Self {
        absent.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_list_names_what_is_missing() {
        for (what, says) in [
            ("backups", "No backups"),
            ("sessions running", "No sessions running"),
        ] {
            assert_eq!(no(what).to_string(), says);
            assert_eq!(String::from(no(what)), says);
        }
    }
}
