use std::collections::VecDeque;
use std::sync::OnceLock;

use qol_sync::Mutex;

const CAPACITY: usize = 4096;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    pub at_ms: u128,
    pub tag: String,
    pub msg: String,
    pub repeats: u32,
    pub last_at_ms: u128,
    pub last_msg: String,
}

pub(crate) struct Ring {
    steps: VecDeque<Step>,
    capacity: usize,
}

impl Ring {
    pub(crate) fn new(capacity: usize) -> Self {
        Self {
            steps: VecDeque::with_capacity(capacity.min(256)),
            capacity,
        }
    }

    pub(crate) fn push(&mut self, at_ms: u128, tag: &str, msg: String) {
        if let Some(last) = self.steps.back_mut() {
            if last.tag == tag {
                last.repeats = last.repeats.saturating_add(1);
                last.last_at_ms = at_ms;
                last.last_msg = msg;
                return;
            }
        }
        if self.steps.len() >= self.capacity {
            self.steps.pop_front();
        }
        self.steps.push_back(Step {
            at_ms,
            tag: tag.to_owned(),
            msg,
            repeats: 0,
            last_at_ms: at_ms,
            last_msg: String::new(),
        });
    }

    pub(crate) fn snapshot(&self) -> Vec<Step> {
        self.steps.iter().cloned().collect()
    }
}

fn ring() -> &'static Mutex<Ring> {
    static RING: OnceLock<Mutex<Ring>> = OnceLock::new();
    RING.get_or_init(|| Mutex::new(Ring::new(CAPACITY)))
}

pub fn record(tag: &str, msg: String) {
    let at_ms = super::now_ms();
    ring().lock().push(at_ms, tag, msg);
}

pub(crate) fn snapshot() -> Vec<Step> {
    ring().lock().snapshot()
}

pub(crate) fn try_snapshot() -> Vec<Step> {
    ring()
        .try_lock()
        .map(|ring| ring.snapshot())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::Ring;

    #[test]
    fn repeats_of_one_step_fold_into_the_first_entry() {
        let mut ring = Ring::new(8);
        ring.push(1, "DRAG", "x=1".into());
        ring.push(2, "DRAG", "x=2".into());
        ring.push(3, "DRAG", "x=3".into());
        ring.push(4, "DONE", "ok".into());
        let steps = ring.snapshot();
        assert_eq!(steps.len(), 2);
        assert_eq!(steps[0].msg, "x=1");
        assert_eq!(steps[0].repeats, 2);
        assert_eq!(steps[0].last_at_ms, 3);
        assert_eq!(steps[0].last_msg, "x=3");
        assert_eq!(steps[1].tag, "DONE");
    }

    #[test]
    fn a_full_ring_drops_its_oldest_step() {
        let mut ring = Ring::new(3);
        for (at, tag) in ["A", "B", "C", "D"].into_iter().enumerate() {
            ring.push(at as u128, tag, String::new());
        }
        let tags: Vec<_> = ring.snapshot().into_iter().map(|step| step.tag).collect();
        assert_eq!(tags, ["B", "C", "D"]);
    }
}
