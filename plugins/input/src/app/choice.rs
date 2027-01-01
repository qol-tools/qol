use qol_sync::Mutex;

use crate::config::{self, Config};

static UNSAVED: Mutex<Unsaved> = Mutex::new(Unsaved::new());

struct Unsaved {
    latest: Option<Config>,
    writing: bool,
}

enum Changed {
    Nothing,
    Queued,
    NeedsWriter,
}

impl Unsaved {
    const fn new() -> Self {
        Self {
            latest: None,
            writing: false,
        }
    }

    fn current(&self, stored: impl FnOnce() -> Config) -> Config {
        self.latest.clone().unwrap_or_else(stored)
    }

    fn change(&mut self, before: &Config, wanted: Config) -> Changed {
        if *before == wanted && self.latest.is_none() {
            return Changed::Nothing;
        }
        self.latest = Some(wanted);
        if std::mem::replace(&mut self.writing, true) {
            return Changed::Queued;
        }
        Changed::NeedsWriter
    }

    fn written(&mut self, config: &Config, saved: bool) -> bool {
        let last = self.latest.as_ref() == Some(config);
        if last {
            self.writing = false;
        }
        if last && saved {
            self.latest = None;
        }
        last
    }
}

pub(super) fn current() -> Config {
    UNSAVED.lock().current(config::load)
}

pub(super) fn stored_elsewhere() -> Option<Config> {
    let unsaved = UNSAVED.lock();
    unsaved.latest.is_none().then(config::load)
}

pub(super) fn change(
    change: impl FnOnce(&mut Config),
    apply: impl FnOnce(Config) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    let mut unsaved = UNSAVED.lock();
    let before = unsaved.current(config::load);
    let mut wanted = before.clone();
    change(&mut wanted);
    apply(wanted.clone())?;
    if matches!(unsaved.change(&before, wanted), Changed::NeedsWriter) {
        let writer = std::thread::Builder::new().name("qol-input-save".into());
        if let Err(error) = writer.spawn(write) {
            unsaved.writing = false;
            return Err(error.into());
        }
    }
    Ok(())
}

fn write() {
    loop {
        let Some(config) = UNSAVED.lock().latest.clone() else {
            return;
        };
        let saved = config::save(&config);
        if let Err(error) = &saved {
            config::tell_unsaved(error);
        }
        if UNSAVED.lock().written(&config, saved.is_ok()) {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    fn main_mouse(name: &str) -> Config {
        Config {
            cursor_per_mouse: true,
            cursor_clicks_focus: true,
            cursor_main_mouse: name.into(),
            cursor_dots: BTreeMap::new(),
        }
    }

    #[test]
    fn a_change_during_a_save_is_saved_by_the_same_writer() {
        let mut unsaved = Unsaved::new();
        let [stored, first, last] = ["", "A", "B"].map(main_mouse);
        assert!(matches!(
            unsaved.change(&stored, first.clone()),
            Changed::NeedsWriter
        ));
        assert_eq!(unsaved.current(|| stored.clone()), first);
        assert!(matches!(
            unsaved.change(&first, last.clone()),
            Changed::Queued
        ));
        assert!(
            !unsaved.written(&first, true),
            "the last change is still unsaved"
        );
        assert!(unsaved.written(&last, true));
        assert_eq!(unsaved.current(|| stored.clone()), stored);
    }

    #[test]
    fn a_choice_that_was_not_saved_stays_and_is_saved_when_chosen_again() {
        let mut unsaved = Unsaved::new();
        let [stored, chosen] = ["", "A"].map(main_mouse);
        assert!(matches!(
            unsaved.change(&stored, chosen.clone()),
            Changed::NeedsWriter
        ));
        assert!(unsaved.written(&chosen, false));
        assert_eq!(unsaved.current(|| stored.clone()), chosen);
        assert!(matches!(
            unsaved.change(&chosen, chosen.clone()),
            Changed::NeedsWriter
        ));
        assert!(unsaved.written(&chosen, true));
        assert_eq!(unsaved.current(|| stored.clone()), stored);
    }

    #[test]
    fn a_choice_made_twice_is_saved_once() {
        let mut unsaved = Unsaved::new();
        let stored = main_mouse("A");
        assert!(matches!(
            unsaved.change(&stored, stored.clone()),
            Changed::Nothing
        ));
        assert_eq!(unsaved.latest, None);
    }
}
