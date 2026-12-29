pub const REGISTERED_IDS: &[&str] = &[
    "input.stuck_keys",
    "display.compositor_sync",
    "autostart.boot_selection",
    "desktop.app_icons",
    "bluetooth.orphaned_autostart",
    "updates.driver_hold",
];

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn registered_ids_are_unique_and_scoped_by_context() {
        let mut seen = HashSet::new();
        for id in REGISTERED_IDS {
            assert!(seen.insert(*id), "duplicate id: {id}");
            assert!(
                id.split_once('.')
                    .is_some_and(|(context, name)| !context.is_empty() && !name.is_empty()),
                "id must read context.name: {id}"
            );
        }
    }
}
