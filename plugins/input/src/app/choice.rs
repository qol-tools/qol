use qol_sync::Mutex;

use crate::config::{self, Config};

static UNSAVED: Mutex<Unsaved> = Mutex::new(Unsaved { latest: None });

struct Unsaved {
    latest: Option<Config>,
}

enum Changed {
    Nothing,
    Queued,
    NeedsWriter,
}

impl Unsaved {
    fn current(&self, stored: impl FnOnce() -> Config) -> Config {
        self.latest.clone().unwrap_or_else(stored)
    }

    fn change(&mut self, before: &Config, wanted: Config) -> Changed {
        if *before == wanted {
            return Changed::Nothing;
        }
        match self.latest.replace(wanted) {
            Some(_) => Changed::Queued,
            None => Changed::NeedsWriter,
        }
    }

    fn written(&mut self, config: &Config) -> bool {
        let last = self.latest.as_ref() == Some(config);
        if last {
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
            unsaved.latest = None;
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
        if let Err(error) = config::save(&config) {
            config::tell_unsaved(&error);
        }
        if UNSAVED.lock().written(&config) {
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
        let mut unsaved = Unsaved { latest: None };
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
        assert!(!unsaved.written(&first), "the last change is still unsaved");
        assert!(unsaved.written(&last));
        assert_eq!(unsaved.current(|| stored.clone()), stored);
    }

    #[test]
    fn a_choice_made_twice_is_saved_once() {
        let mut unsaved = Unsaved { latest: None };
        let stored = main_mouse("A");
        assert!(matches!(
            unsaved.change(&stored, stored.clone()),
            Changed::Nothing
        ));
        assert_eq!(unsaved.latest, None);
    }
}
