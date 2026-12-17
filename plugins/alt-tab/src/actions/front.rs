use std::time::Duration;

use qol_runtime::{foreground_probe, rival_label, ForegroundProbe};
use qol_windowing::foreground::{
    self, Event, Fact, Front, Hazard, Lead, Observer, Request, Rival, Seen, Target,
};
use qol_windowing::WindowId;

const COMMIT_PATIENCE: Duration = Duration::from_millis(1050);
const TITLE_SHOWN: usize = 120;

type Line = (&'static str, String);

pub(super) fn bring_to_front(window_id: u32, title: &str) {
    let request = Request {
        target: Target::Window(WindowId::from_u32(window_id)),
        lead: Lead::Assert,
        hazard: Hazard::RequesterClosing,
        patience: COMMIT_PATIENCE,
    };
    foreground::request(request, Trace::new(window_id, title));
}

pub(super) fn cancel_pending() {
    foreground::cancel_pending();
}

struct Trace {
    shared: ForegroundProbe,
    window_id: u32,
    title: String,
    settled: bool,
    key_focused: bool,
}

struct FirstAssert<'a> {
    took: Duration,
    forced: bool,
    stamp: Option<u32>,
    facts: &'a [Fact],
}

impl Trace {
    fn new(window_id: u32, title: &str) -> Self {
        Self {
            shared: foreground_probe("alt-tab")
                .noting("secure_input", qol_platform::secure_input_enabled()),
            window_id,
            title: qol_runtime::probe::quoted(title, TITLE_SHOWN),
            settled: false,
            key_focused: false,
        }
    }

    fn picked(&self, stamp: Option<u32>) -> String {
        let (wid, title) = (self.window_id, &self.title);
        match stamp {
            Some(time) => {
                format!("wid={wid} title=\"{title}\" source=2 timestamp={time} requester_active=0")
            }
            None => format!("wid={wid} title=\"{title}\""),
        }
    }

    fn first_assert(&self, assert: FirstAssert<'_>) -> Vec<Line> {
        let wid = self.window_id;
        let mut lines = vec![("ACTIVATE_WIN", self.picked(assert.stamp))];
        let mut lookup = String::new();
        for fact in assert.facts {
            match fact {
                Fact::Stack(stack) => {
                    lines.push((
                        "ACTIVATE_STACK",
                        format!("phase=req wid={wid} stack=[{stack}]"),
                    ));
                }
                Fact::BruteForce {
                    hit,
                    scanned,
                    readable,
                    windowish,
                    took,
                } => {
                    lines.push(("ACTIVATE_BRUTE", format!("wid={wid} hit={hit}")));
                    lines.push((
                        "ACTIVATE_BRUTE_SCAN",
                        format!(
                            "wid={wid} scanned={scanned} readable={readable} \
                             windowish={windowish} elapsed_ms={} hit={hit}",
                            took.as_millis()
                        ),
                    ));
                }
                Fact::Lookup(took) => lookup = format!(" ax_ms={}", took.as_millis()),
                Fact::KeyWindow(_) => {}
            }
        }
        lines.push((
            "ACTIVATE_TIMING",
            format!(
                "wid={wid}{lookup} total_ms={} forced={}",
                assert.took.as_millis(),
                assert.forced
            ),
        ));
        lines
    }

    fn asserted_again(&self, attempt: u8, at: Duration, rival: Option<Rival>) -> Vec<Line> {
        vec![(
            "ACTIVATE_REASSERT",
            format!(
                "wid={} elapsed_ms={} attempt={attempt} rival={}",
                self.window_id,
                at.as_millis(),
                rival_label(rival)
            ),
        )]
    }

    fn seen(&mut self, seen: &Seen, facts: &[Fact]) -> Vec<Line> {
        let wid = self.window_id;
        let elapsed_ms = seen.at.as_millis();
        let front = seen.front == Front::Target;
        let mut lines = Vec::new();
        if front && !self.settled {
            self.settled = true;
            lines.push((
                "ACTIVATE_SETTLED",
                format!("wid={wid} elapsed_ms={elapsed_ms}"),
            ));
        }
        for fact in facts {
            match fact {
                Fact::Stack(stack) => {
                    let phase = if front { "settled" } else { "stuck" };
                    lines.push((
                        "ACTIVATE_STACK",
                        format!("phase={phase} wid={wid} elapsed_ms={elapsed_ms} stack=[{stack}]"),
                    ));
                }
                Fact::KeyWindow(focused) => {
                    lines.push((
                        "ACTIVATE_KEY_SAMPLE",
                        format!("wid={wid} focused={focused:?} elapsed_ms={elapsed_ms}"),
                    ));
                    if *focused == Some(wid) && !self.key_focused {
                        self.key_focused = true;
                        lines.push((
                            "ACTIVATE_KEY_FOCUS",
                            format!("wid={wid} elapsed_ms={elapsed_ms}"),
                        ));
                    }
                }
                Fact::Lookup(_) | Fact::BruteForce { .. } => {}
            }
        }
        lines
    }

    fn lines(&mut self, event: &Event) -> Vec<Line> {
        match event {
            Event::Asserted {
                attempt: 0,
                took,
                forced,
                stamp,
                facts,
                ..
            } => self.first_assert(FirstAssert {
                took: *took,
                forced: *forced,
                stamp: *stamp,
                facts,
            }),
            Event::Asserted {
                attempt, at, rival, ..
            } => self.asserted_again(*attempt, *at, *rival),
            Event::Seen { seen, facts, .. } => self.seen(seen, facts),
            Event::Aimed { .. } | Event::Ended { .. } | Event::Handed { .. } => Vec::new(),
        }
    }
}

impl Observer for Trace {
    fn event(&mut self, event: &Event) {
        self.shared.event(event);
        for (tag, line) in self.lines(event) {
            qol_runtime::probe::probe(tag, &line);
        }
    }

    fn wants_detail(&self) -> bool {
        cfg!(debug_assertions)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(value: u64) -> Duration {
        Duration::from_millis(value)
    }

    fn trace() -> Trace {
        Trace::new(55, "Target \"App\"")
    }

    fn look(at: u64, front: Front) -> Seen {
        Seen {
            at: ms(at),
            front,
            presses: None,
            pointer_on_target: false,
        }
    }

    fn tags(lines: &[Line]) -> Vec<&'static str> {
        lines.iter().map(|(tag, _)| *tag).collect()
    }

    #[test]
    fn the_first_assert_names_the_window_the_way_the_trace_reader_expects() {
        let cases = [
            (None, "wid=55 title=\"Target _App_\""),
            (
                Some(77),
                "wid=55 title=\"Target _App_\" source=2 timestamp=77 requester_active=0",
            ),
        ];
        for (stamp, expected) in cases {
            let lines = trace().first_assert(FirstAssert {
                took: ms(12),
                forced: true,
                stamp,
                facts: &[],
            });
            assert_eq!(
                lines,
                vec![
                    ("ACTIVATE_WIN", expected.to_string()),
                    (
                        "ACTIVATE_TIMING",
                        "wid=55 total_ms=12 forced=true".to_string()
                    ),
                ]
            );
        }
    }

    #[test]
    fn the_first_assert_reports_what_the_strategy_noted_on_the_way() {
        let facts = [
            Fact::Stack("1:l0:kitty:y0h900".to_string()),
            Fact::BruteForce {
                hit: true,
                scanned: 40,
                readable: 9,
                windowish: 3,
                took: ms(18),
            },
            Fact::Lookup(ms(21)),
        ];
        let lines = trace().first_assert(FirstAssert {
            took: ms(30),
            forced: false,
            stamp: None,
            facts: &facts,
        });
        assert_eq!(
            lines[1..],
            [
                (
                    "ACTIVATE_STACK",
                    "phase=req wid=55 stack=[1:l0:kitty:y0h900]".to_string()
                ),
                ("ACTIVATE_BRUTE", "wid=55 hit=true".to_string()),
                (
                    "ACTIVATE_BRUTE_SCAN",
                    "wid=55 scanned=40 readable=9 windowish=3 elapsed_ms=18 hit=true".to_string()
                ),
                (
                    "ACTIVATE_TIMING",
                    "wid=55 ax_ms=21 total_ms=30 forced=false".to_string()
                ),
            ]
        );
    }

    #[test]
    fn a_later_assert_says_which_attempt_it_is_and_who_was_in_front() {
        assert_eq!(
            trace().asserted_again(2, ms(140), Some(Rival::Displaced)),
            vec![(
                "ACTIVATE_REASSERT",
                "wid=55 elapsed_ms=140 attempt=2 rival=displaced".to_string()
            )]
        );
    }

    #[test]
    fn the_window_is_reported_settled_once_however_often_it_is_seen_in_front() {
        let mut trace = trace();
        let looks = [
            (60, Front::Other(Rival::Requester), 0),
            (100, Front::Target, 1),
            (150, Front::Target, 0),
            (200, Front::Other(Rival::Displaced), 0),
            (250, Front::Target, 0),
        ];
        for (at, front, settled_lines) in looks {
            let lines = trace.seen(&look(at, front), &[]);
            assert_eq!(lines.len(), settled_lines, "look at {at} ms");
        }
        assert_eq!(
            Trace::new(55, "").seen(&look(100, Front::Target), &[]),
            vec![("ACTIVATE_SETTLED", "wid=55 elapsed_ms=100".to_string())]
        );
    }

    #[test]
    fn key_focus_is_confirmed_once_when_the_picked_window_holds_it() {
        let mut trace = trace();
        let samples = [
            (Some(9), vec!["ACTIVATE_KEY_SAMPLE"]),
            (None, vec!["ACTIVATE_KEY_SAMPLE"]),
            (Some(55), vec!["ACTIVATE_KEY_SAMPLE", "ACTIVATE_KEY_FOCUS"]),
            (Some(55), vec!["ACTIVATE_KEY_SAMPLE"]),
        ];
        for (focused, expected) in samples {
            let lines = trace.seen(
                &look(300, Front::Other(Rival::Third)),
                &[Fact::KeyWindow(focused)],
            );
            assert_eq!(tags(&lines), expected, "focused {focused:?}");
        }
    }

    #[test]
    fn a_stack_seen_behind_is_marked_stuck_and_one_seen_in_front_settled() {
        let cases = [
            (
                Front::Target,
                "phase=settled wid=55 elapsed_ms=90 stack=[s]",
            ),
            (
                Front::Other(Rival::Third),
                "phase=stuck wid=55 elapsed_ms=90 stack=[s]",
            ),
        ];
        for (front, expected) in cases {
            let lines = trace().seen(&look(90, front), &[Fact::Stack("s".to_string())]);
            assert_eq!(
                lines.last(),
                Some(&("ACTIVATE_STACK", expected.to_string()))
            );
        }
    }
}
