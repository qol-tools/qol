pub(super) const BREAKER_FILE: &str = "breaker";

const FAILURES_TO_SWITCH_OFF: u8 = 2;
const COUNTING: &str = "counting";
const OFF: &str = "off";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShareOutcome {
    Shared,
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BreakerVerdict {
    Keep,
    SwitchOff(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Breaker {
    Counting(u8),
    Off(String),
}

impl Breaker {
    pub(super) fn after(self, outcome: &ShareOutcome) -> (Breaker, BreakerVerdict) {
        match (self, outcome) {
            (Breaker::Off(reason), _) => (Breaker::Off(reason), BreakerVerdict::Keep),
            (Breaker::Counting(_), ShareOutcome::Shared) => {
                (Breaker::Counting(0), BreakerVerdict::Keep)
            }
            (Breaker::Counting(failures), ShareOutcome::Failed(reason)) => {
                let failures = failures.saturating_add(1);
                if failures >= FAILURES_TO_SWITCH_OFF {
                    return (
                        Breaker::Off(reason.clone()),
                        BreakerVerdict::SwitchOff(reason.clone()),
                    );
                }
                (Breaker::Counting(failures), BreakerVerdict::Keep)
            }
        }
    }

    pub(super) fn off_reason(&self) -> Option<&str> {
        match self {
            Breaker::Off(reason) => Some(reason),
            Breaker::Counting(_) => None,
        }
    }

    pub(super) fn parse(text: &str) -> Breaker {
        let line = text.lines().next().unwrap_or_default();
        match line.split_once(' ') {
            Some((OFF, reason)) => Breaker::Off(reason.to_string()),
            Some((COUNTING, count)) => Breaker::Counting(count.parse().unwrap_or(0)),
            _ => Breaker::Counting(0),
        }
    }

    pub(super) fn render(&self) -> String {
        match self {
            Breaker::Counting(failures) => format!("{COUNTING} {failures}\n"),
            Breaker::Off(reason) => format!("{OFF} {}\n", one_line(reason)),
        }
    }
}

fn one_line(reason: &str) -> String {
    let joined = reason.split_whitespace().collect::<Vec<_>>().join(" ");
    if joined.is_empty() {
        return "no reason was given".into();
    }
    joined
}

#[cfg(test)]
mod tests {
    use super::*;

    fn failed(reason: &str) -> ShareOutcome {
        ShareOutcome::Failed(reason.into())
    }

    fn run(outcomes: &[ShareOutcome]) -> (Breaker, Vec<BreakerVerdict>) {
        let mut breaker = Breaker::Counting(0);
        let mut verdicts = Vec::new();
        for outcome in outcomes {
            let (next, verdict) = breaker.after(outcome);
            breaker = next;
            verdicts.push(verdict);
        }
        (breaker, verdicts)
    }

    #[test]
    fn two_failed_shares_in_a_row_switch_the_path_off_once() {
        use BreakerVerdict::{Keep, SwitchOff};
        let shared = ShareOutcome::Shared;
        let cases: Vec<(Vec<ShareOutcome>, Vec<BreakerVerdict>)> = vec![
            (vec![], vec![]),
            (vec![failed("a")], vec![Keep]),
            (
                vec![failed("a"), failed("b")],
                vec![Keep, SwitchOff("b".into())],
            ),
            (
                vec![failed("a"), shared.clone(), failed("b")],
                vec![Keep, Keep, Keep],
            ),
            (
                vec![failed("a"), failed("b"), failed("c"), failed("d")],
                vec![Keep, SwitchOff("b".into()), Keep, Keep],
            ),
            (
                vec![
                    failed("a"),
                    failed("b"),
                    shared.clone(),
                    failed("c"),
                    failed("d"),
                ],
                vec![Keep, SwitchOff("b".into()), Keep, Keep, Keep],
            ),
            (
                vec![shared.clone(), shared.clone(), failed("a"), failed("b")],
                vec![Keep, Keep, Keep, SwitchOff("b".into())],
            ),
        ];
        for (outcomes, expected) in cases {
            let (_, verdicts) = run(&outcomes);
            assert_eq!(verdicts, expected, "outcomes: {outcomes:?}");
        }
    }

    #[test]
    fn the_state_survives_a_restart_through_its_file() {
        let states = [
            Breaker::Counting(0),
            Breaker::Counting(1),
            Breaker::Off("the stream stopped".into()),
        ];
        for state in states {
            assert_eq!(Breaker::parse(&state.render()), state, "state: {state:?}");
        }
        let (after_one, _) = run(&[failed("a")]);
        let (restarted, verdict) = Breaker::parse(&after_one.render()).after(&failed("b"));
        assert_eq!(verdict, BreakerVerdict::SwitchOff("b".into()));
        assert_eq!(restarted.off_reason(), Some("b"));
    }

    #[test]
    fn a_reason_is_kept_on_one_line_and_never_empty() {
        let cases = [
            ("a\nb\tc", "a b c"),
            ("  spaced  ", "spaced"),
            ("", "no reason was given"),
            ("\n", "no reason was given"),
        ];
        for (reason, kept) in cases {
            let parsed = Breaker::parse(&Breaker::Off(reason.into()).render());
            assert_eq!(parsed, Breaker::Off(kept.into()), "reason: {reason:?}");
        }
    }

    #[test]
    fn an_unreadable_file_counts_from_zero() {
        for text in ["", "garbage", "counting x", "counting", "off", "\n"] {
            assert_eq!(Breaker::parse(text), Breaker::Counting(0), "text: {text:?}");
        }
    }
}
