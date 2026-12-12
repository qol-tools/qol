use qol_platform::CaptureRecipe;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AppRow {
    pub command: &'static str,
    pub name: &'static str,
    pub process: &'static str,
    pub recipe: CaptureRecipe,
}

pub static APPS: [AppRow; 1] = [AppRow {
    command: "discord",
    name: "Discord",
    process: "Discord",
    recipe: CaptureRecipe::SessionValue,
}];

pub fn row(command: &str) -> Option<&'static AppRow> {
    APPS.iter().find(|row| row.command == command)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_row_names_a_bare_command_once() {
        for (index, app) in APPS.iter().enumerate() {
            assert!(!app.command.is_empty(), "row: {app:?}");
            assert!(!app.command.contains(['/', ' ', '\'', '"']), "row: {app:?}");
            assert!(!app.command.starts_with('-'), "row: {app:?}");
            assert!(!app.process.is_empty(), "row: {app:?}");
            assert_eq!(
                APPS.iter().position(|other| other.command == app.command),
                Some(index),
                "row: {app:?}"
            );
            assert_eq!(row(app.command), Some(app), "row: {app:?}");
        }
    }

    #[test]
    fn a_command_outside_the_table_has_no_row() {
        for command in ["", "Discord", "discord ", "foo", "/usr/bin/discord"] {
            assert_eq!(row(command), None, "command: {command:?}");
        }
    }
}
