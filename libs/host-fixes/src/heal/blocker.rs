use super::HealRecord;
use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Blocker {
    pub id: &'static str,
    pub title: String,
    pub body: String,
}

impl Blocker {
    pub fn new(id: &'static str, title: impl Into<String>, body: impl Into<String>) -> Self {
        Self {
            id,
            title: title.into(),
            body: body.into(),
        }
    }
}

pub trait Reporter: Send + Sync {
    fn recorded(&self, record: &HealRecord, detail: &str);
    fn blocked(&self, blocker: Blocker);
    fn cleared(&self, id: &'static str);
}

static REPORTER: OnceLock<Arc<dyn Reporter>> = OnceLock::new();

pub fn report_to(reporter: Arc<dyn Reporter>) -> bool {
    REPORTER.set(reporter).is_ok()
}

pub(super) fn reporter() -> Option<Arc<dyn Reporter>> {
    REPORTER.get().cloned()
}

#[derive(Debug, Default)]
pub struct Ledger {
    open: BTreeMap<&'static str, Blocker>,
}

impl Ledger {
    pub const fn new() -> Self {
        Self {
            open: BTreeMap::new(),
        }
    }

    pub fn raise(&mut self, blocker: Blocker) -> bool {
        if self.open.get(blocker.id) == Some(&blocker) {
            return false;
        }
        self.open.insert(blocker.id, blocker);
        true
    }

    pub fn clear(&mut self, id: &str) -> bool {
        self.open.remove(id).is_some()
    }

    pub fn open(&self) -> Vec<Blocker> {
        self.open.values().cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blocker(id: &'static str, body: &str) -> Blocker {
        Blocker::new(id, "Windows are held to 60 Hz", body)
    }

    #[test]
    fn a_blocker_is_told_once_until_it_clears_or_changes() {
        let mut ledger = Ledger::new();
        let steps = [
            ("first sight", blocker("display.a", "flipping is on"), true),
            ("same again", blocker("display.a", "flipping is on"), false),
            ("new text", blocker("display.a", "it came back"), true),
            ("another one", blocker("input.b", "a key is stuck"), true),
        ];
        for (name, raised, told) in steps {
            assert_eq!(ledger.raise(raised), told, "{name}");
        }
        assert_eq!(
            ledger.open(),
            vec![
                blocker("display.a", "it came back"),
                blocker("input.b", "a key is stuck")
            ]
        );
        assert!(ledger.clear("display.a"));
        assert!(!ledger.clear("display.a"), "a cleared blocker is gone");
        assert!(
            ledger.raise(blocker("display.a", "it came back")),
            "a blocker that returns is told again"
        );
    }
}
