use std::time::{Duration, Instant};

#[derive(Debug, Default)]
pub struct Budget {
    attempts: u32,
    last_attempt: Option<Instant>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RepairDecision {
    Repair,
    Cooldown,
    Exhausted,
}

impl Budget {
    pub fn decide(&self, now: Instant, cooldown: Duration, max_attempts: u32) -> RepairDecision {
        if self.attempts >= max_attempts {
            return RepairDecision::Exhausted;
        }
        if self
            .last_attempt
            .is_some_and(|last| now.saturating_duration_since(last) < cooldown)
        {
            return RepairDecision::Cooldown;
        }
        RepairDecision::Repair
    }

    pub fn attempted(&mut self, now: Instant) {
        self.attempts = self.attempts.saturating_add(1);
        self.last_attempt = Some(now);
    }

    pub fn attempts(&self) -> u32 {
        self.attempts
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const COOLDOWN: Duration = Duration::from_secs(60);

    #[test]
    fn a_fresh_budget_repairs() {
        let budget = Budget::default();
        assert_eq!(
            budget.decide(Instant::now(), COOLDOWN, 3),
            RepairDecision::Repair
        );
    }

    #[test]
    fn an_attempt_cooldowns_until_the_window_elapses() {
        let now = Instant::now();
        let mut budget = Budget::default();
        budget.attempted(now);
        assert_eq!(budget.attempts(), 1);
        let cases = [
            (Duration::ZERO, RepairDecision::Cooldown),
            (
                COOLDOWN - Duration::from_millis(1),
                RepairDecision::Cooldown,
            ),
            (COOLDOWN, RepairDecision::Repair),
            (COOLDOWN * 10, RepairDecision::Repair),
        ];
        for (elapsed, expected) in cases {
            assert_eq!(
                budget.decide(now + elapsed, COOLDOWN, 3),
                expected,
                "elapsed: {elapsed:?}"
            );
        }
    }

    #[test]
    fn exhausting_the_attempts_cap_beats_elapsed_time() {
        let now = Instant::now();
        let mut budget = Budget::default();
        for _ in 0..3 {
            budget.attempted(now);
        }
        assert_eq!(budget.attempts(), 3);
        assert_eq!(
            budget.decide(now + COOLDOWN * 10, COOLDOWN, 3),
            RepairDecision::Exhausted
        );
    }

    #[test]
    fn a_zero_cap_is_exhausted_immediately() {
        let budget = Budget::default();
        assert_eq!(
            budget.decide(Instant::now(), COOLDOWN, 0),
            RepairDecision::Exhausted
        );
    }

    #[test]
    fn a_zero_cooldown_never_cooldowns() {
        let now = Instant::now();
        let mut budget = Budget::default();
        budget.attempted(now);
        assert_eq!(
            budget.decide(now, Duration::ZERO, 3),
            RepairDecision::Repair
        );
    }

    #[test]
    fn attempts_saturate_instead_of_wrapping() {
        let mut budget = Budget {
            attempts: u32::MAX,
            last_attempt: None,
        };
        budget.attempted(Instant::now());
        assert_eq!(budget.attempts(), u32::MAX);
    }
}
