mod apps;
mod front_stack;
mod skylight;

use std::time::{Duration, Instant};

use qol_platform::{permission_status, InputMark, Permission};

use super::{Asserted, Looked, Strategy};
use crate::focus::{millis, Cadence, Front, Lead, Refusal, Rival, Seen};
use crate::foreground::{AppTarget, Fact, Hazard, Target};
use crate::platform::macos::ax::{self, AxElement};
use crate::platform::macos::cg::{self, OnScreenWindow};
use front_stack::Parties;

const LOOKS: [Duration; 18] = millis([
    60, 40, 50, 50, 50, 50, 50, 50, 50, 50, 50, 50, 50, 100, 150, 150, 450, 500,
]);
const TEARDOWN_UNDO_WINDOW: Duration = Duration::from_millis(600);
const LAUNCH_GRACE: Duration = Duration::from_millis(300);
const STUCK_AFTER: Duration = Duration::from_millis(250);

pub(in crate::foreground) struct Platform {
    own_pid: i32,
}

pub(in crate::foreground) struct Aim {
    subject: Subject,
    bundle_id: Option<String>,
    pid: Option<i32>,
    lead: Lead,
    displaced: Option<i32>,
    stack_when_front: Option<Vec<OnScreenWindow>>,
    raised_before: bool,
    forced: bool,
    settled_stack_noted: bool,
    stuck_stack_noted: bool,
    key_focus_noted: bool,
}

enum Subject {
    Window {
        id: u32,
        title: String,
    },
    App {
        known: Vec<u32>,
        chosen: Option<u32>,
    },
}

impl Subject {
    fn window(&self) -> Option<(u32, &str)> {
        match self {
            Subject::Window { id, title } => Some((*id, title.as_str())),
            Subject::App { chosen, .. } => chosen.map(|id| (id, "")),
        }
    }
}

fn undo_window(lead: Lead, hazard: Hazard) -> Duration {
    match (lead, hazard) {
        (Lead::Follow, Hazard::None | Hazard::RequesterClosing)
        | (Lead::Assert, Hazard::RequesterClosing) => TEARDOWN_UNDO_WINDOW,
        (Lead::Assert, Hazard::None) => Duration::ZERO,
    }
}

fn app_frontmost(pid: i32) -> Result<(), Refusal> {
    let app = AxElement::app(pid).ok_or(Refusal::NoSuchTarget)?;
    if app.set_bool("AXFrontmost", true) {
        Ok(())
    } else {
        Err(Refusal::AssertFailed)
    }
}

fn raise_and_focus(window: &AxElement) {
    window.perform("AXRaise");
    window.set_bool("AXMain", true);
    window.set_bool("AXFocused", true);
}

fn raise_first(pid: i32, window_id: u32, title: &str, facts: &mut Vec<Fact>) -> bool {
    let started = Instant::now();
    let mut window = ax::find_window(pid, window_id, title);
    if window.is_none() {
        let (found, scan) = ax::find_window_brute_force(pid, window_id);
        facts.push(Fact::BruteForce {
            hit: scan.hit,
            scanned: scan.scanned,
            readable: scan.readable,
            windowish: scan.windowish,
            took: scan.elapsed,
        });
        window = found;
    }
    if let Some(window) = &window {
        window.set_bool("AXMinimized", false);
        raise_and_focus(window);
    }
    facts.push(Fact::Lookup(started.elapsed()));
    let forced = skylight::set_front(pid, window_id);
    if !forced {
        apps::activate(pid);
    }
    let _ = app_frontmost(pid);
    forced
}

fn raise_again(pid: i32, window_id: u32, title: &str, forced: bool) {
    if forced {
        skylight::set_front(pid, window_id);
    }
    apps::activate(pid);
    let _ = app_frontmost(pid);
    if let Some(window) = ax::find_window_on_any_space(pid, window_id, title) {
        raise_and_focus(&window);
    }
}

fn followed_app_front(
    known: &[u32],
    chosen: &mut Option<u32>,
    waited: Duration,
    parties: Parties,
    stack: &[OnScreenWindow],
) -> Front {
    let owned = front_stack::windows_of(parties.target, stack);
    if chosen.is_none() {
        *chosen = owned.iter().copied().find(|id| !known.contains(id));
    }
    if let Some(id) = *chosen {
        return front_stack::window_front(id, parties, stack);
    }
    let front = front_stack::app_front(parties, stack);
    if front == Front::Target {
        return Front::Target;
    }
    if waited < LAUNCH_GRACE {
        return Front::Gone;
    }
    *chosen = owned.first().copied();
    front
}

fn asserted_app_front(
    chosen: &mut Option<u32>,
    parties: Parties,
    stack: &[OnScreenWindow],
) -> Front {
    let front = front_stack::app_front(parties, stack);
    if chosen.is_none() && front != Front::Target {
        *chosen = front_stack::windows_of(parties.target, stack)
            .first()
            .copied();
    }
    front
}

impl Aim {
    fn front(&mut self, parties: Parties, waited: Duration, stack: &[OnScreenWindow]) -> Front {
        match (&mut self.subject, self.lead) {
            (Subject::Window { id, .. }, Lead::Assert | Lead::Follow) => {
                front_stack::window_front(*id, parties, stack)
            }
            (Subject::App { known, chosen }, Lead::Follow) => {
                followed_app_front(known, chosen, waited, parties, stack)
            }
            (Subject::App { chosen, .. }, Lead::Assert) => {
                asserted_app_front(chosen, parties, stack)
            }
        }
    }

    fn detail(&mut self, pid: i32, seen: &Seen) -> Vec<Fact> {
        let mut facts = Vec::new();
        let stuck = matches!(seen.front, Front::Other(_)) && seen.at >= STUCK_AFTER;
        if seen.front == Front::Target && !self.settled_stack_noted {
            self.settled_stack_noted = true;
            facts.push(Fact::Stack(cg::stack_snapshot()));
        } else if stuck && !self.stuck_stack_noted {
            self.stuck_stack_noted = true;
            facts.push(Fact::Stack(cg::stack_snapshot()));
        }
        if seen.front != Front::Gone && !self.key_focus_noted {
            let focused = ax::focused_window_id(pid);
            let wanted = self.subject.window().map(|(id, _)| id);
            self.key_focus_noted = focused.is_some() && focused == wanted;
            facts.push(Fact::KeyWindow(focused));
        }
        facts
    }
}

impl Strategy for Platform {
    type Aim = Aim;

    const SETTLE: Duration = Duration::from_millis(40);

    fn connect() -> Result<Self, Refusal> {
        Ok(Self {
            own_pid: std::process::id() as i32,
        })
    }

    fn front_self() -> Result<(), Refusal> {
        app_frontmost(std::process::id() as i32)
    }

    fn cadence(&self, lead: Lead, hazard: Hazard) -> Cadence {
        Cadence {
            looks: &LOOKS,
            undo_window: undo_window(lead, hazard),
        }
    }

    fn aim(&mut self, target: &Target, lead: Lead) -> Result<Aim, Refusal> {
        let stack = cg::on_screen_windows().unwrap_or_default();
        let (subject, pid, bundle_id) = match target {
            Target::Window(id) => {
                let id = id.as_u32().ok_or(Refusal::NoSuchTarget)?;
                let info = cg::window_info(id).ok_or(Refusal::NoSuchTarget)?;
                let subject = Subject::Window {
                    id,
                    title: info.title,
                };
                (subject, Some(info.pid), None)
            }
            Target::App(app) => {
                let (pid, bundle_id) = match app {
                    AppTarget::Pid(pid) => (i32::try_from(*pid).ok(), None),
                    AppTarget::Id(id) => (apps::pid_of(id), Some(id.clone())),
                };
                if pid.is_none() && (lead == Lead::Assert || bundle_id.is_none()) {
                    return Err(Refusal::NoSuchTarget);
                }
                let known = pid.map_or_else(Vec::new, |pid| front_stack::windows_of(pid, &stack));
                let subject = Subject::App {
                    known,
                    chosen: None,
                };
                (subject, pid, bundle_id)
            }
        };
        Ok(Aim {
            subject,
            bundle_id,
            pid,
            lead,
            displaced: front_stack::displaced(self.own_pid, pid, &stack),
            stack_when_front: None,
            raised_before: false,
            forced: false,
            settled_stack_noted: false,
            stuck_stack_noted: false,
            key_focus_noted: false,
        })
    }

    fn pid(&self, aim: &Aim) -> Option<u32> {
        aim.pid.and_then(|pid| u32::try_from(pid).ok())
    }

    fn assert(&mut self, aim: &mut Aim, attempt: u8, detail: bool) -> Result<Asserted, Refusal> {
        let pid = aim.pid.ok_or(Refusal::NoSuchTarget)?;
        objc2::rc::autoreleasepool(|_| {
            let mut facts = Vec::new();
            if detail && attempt == 0 {
                facts.push(Fact::Stack(cg::stack_snapshot()));
            }
            match aim.subject.window() {
                Some((id, title)) if aim.raised_before => raise_again(pid, id, title, aim.forced),
                Some((id, title)) => aim.forced = raise_first(pid, id, title, &mut facts),
                None => {
                    let activated = apps::activate(pid);
                    let fronted = app_frontmost(pid).is_ok();
                    if !activated && !fronted {
                        return Err(Refusal::AssertFailed);
                    }
                }
            }
            aim.raised_before = true;
            Ok(Asserted {
                forced: aim.forced,
                stamp: None,
                facts,
            })
        })
    }

    fn look(&mut self, aim: &mut Aim, mark: &InputMark, detail: bool) -> Looked {
        objc2::rc::autoreleasepool(|_| {
            let presses = mark.presses().ok();
            let waited = mark.elapsed();
            let seen = |front, pointer_on_target| Seen {
                at: waited,
                front,
                presses,
                pointer_on_target,
            };
            if aim.pid.is_none() {
                aim.pid = aim.bundle_id.as_deref().and_then(apps::pid_of);
            }
            let Some(pid) = aim.pid else {
                return Looked {
                    seen: seen(Front::Gone, false),
                    facts: Vec::new(),
                };
            };
            let Some(stack) = cg::on_screen_windows() else {
                return Looked {
                    seen: seen(Front::Other(Rival::Unknown), false),
                    facts: Vec::new(),
                };
            };
            let parties = Parties {
                target: pid,
                requester: self.own_pid,
                displaced: aim.displaced,
            };
            let front = aim.front(parties, waited, &stack);
            if front == Front::Target {
                aim.stack_when_front = Some(stack);
            }
            let window = aim.subject.window().map(|(id, _)| id);
            let pointer_on_target = aim.stack_when_front.as_deref().is_some_and(|stack| {
                cg::pointer_location()
                    .is_some_and(|(x, y)| front_stack::pointer_on(pid, window, x, y, stack))
            });
            let seen = seen(front, pointer_on_target);
            let facts = if detail {
                aim.detail(pid, &seen)
            } else {
                Vec::new()
            };
            Looked { seen, facts }
        })
    }

    fn hand_back(&mut self, pid: u32) -> Result<(), Refusal> {
        let pid = i32::try_from(pid).map_err(|_| Refusal::NoSuchTarget)?;
        objc2::rc::autoreleasepool(|_| app_frontmost(pid))
    }

    fn lacks_trust(&self) -> bool {
        permission_status(Permission::InputCapture).granted() == Some(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TARGET: i32 = 10;
    const OTHER: i32 = 40;
    const PARTIES: Parties = Parties {
        target: TARGET,
        requester: 20,
        displaced: Some(OTHER),
    };

    fn window(id: u32, owner: i32) -> OnScreenWindow {
        OnScreenWindow {
            id,
            layer: cg::LAYER_NORMAL,
            owner,
            bounds: None,
        }
    }

    fn ms(value: u64) -> Duration {
        Duration::from_millis(value)
    }

    #[test]
    fn the_teardown_window_covers_a_closing_requester_and_every_followed_launch() {
        let cases = [
            (Lead::Assert, Hazard::RequesterClosing, TEARDOWN_UNDO_WINDOW),
            (Lead::Assert, Hazard::None, Duration::ZERO),
            (Lead::Follow, Hazard::None, TEARDOWN_UNDO_WINDOW),
            (Lead::Follow, Hazard::RequesterClosing, TEARDOWN_UNDO_WINDOW),
        ];
        for (lead, hazard, expected) in cases {
            assert_eq!(undo_window(lead, hazard), expected, "{lead:?} {hazard:?}");
        }
    }

    #[test]
    fn the_looks_reach_two_seconds_and_stay_dense_inside_the_teardown_window() {
        let total: Duration = LOOKS.iter().sum();
        assert_eq!(total, ms(2000));
        let mut due = Duration::ZERO;
        let inside = LOOKS
            .iter()
            .take_while(|gap| {
                due += **gap;
                due <= TEARDOWN_UNDO_WINDOW
            })
            .count();
        assert_eq!(inside, 12);
        assert!(LOOKS[..inside].iter().all(|gap| *gap <= ms(60)));
    }

    #[test]
    fn a_followed_app_is_judged_by_its_new_window_or_after_the_grace_by_its_first() {
        let known = [1u32];
        type Case = (
            &'static str,
            Option<u32>,
            u64,
            &'static [(u32, i32)],
            Front,
            Option<u32>,
        );
        let cases: [Case; 8] = [
            (
                "nothing new, early",
                None,
                100,
                &[(9, OTHER), (1, TARGET)],
                Front::Gone,
                None,
            ),
            (
                "no window at all, early",
                None,
                100,
                &[(9, OTHER)],
                Front::Gone,
                None,
            ),
            (
                "already front, early",
                None,
                100,
                &[(1, TARGET), (9, OTHER)],
                Front::Target,
                None,
            ),
            (
                "a new window shows behind",
                None,
                100,
                &[(9, OTHER), (2, TARGET), (1, TARGET)],
                Front::Other(Rival::Displaced),
                Some(2),
            ),
            (
                "a new window shows in front",
                None,
                100,
                &[(2, TARGET), (9, OTHER), (1, TARGET)],
                Front::Target,
                Some(2),
            ),
            (
                "nothing new after the grace picks its first window",
                None,
                300,
                &[(9, OTHER), (1, TARGET)],
                Front::Other(Rival::Displaced),
                Some(1),
            ),
            (
                "no window after the grace",
                None,
                300,
                &[(9, OTHER)],
                Front::Gone,
                None,
            ),
            (
                "a chosen window is kept",
                Some(2),
                400,
                &[(9, OTHER), (3, TARGET), (2, TARGET)],
                Front::Other(Rival::Displaced),
                Some(2),
            ),
        ];
        for (case, chosen_before, waited, stack, expected, chosen_after) in cases {
            let stack: Vec<OnScreenWindow> = stack
                .iter()
                .map(|(id, owner)| window(*id, *owner))
                .collect();
            let mut chosen = chosen_before;
            let front = followed_app_front(&known, &mut chosen, ms(waited), PARTIES, &stack);
            assert_eq!((front, chosen), (expected, chosen_after), "case: {case}");
        }
    }

    #[test]
    fn an_asserted_app_picks_its_first_window_once_it_is_seen_behind() {
        let behind = [window(9, OTHER), window(4, TARGET)];
        let mut chosen = None;
        assert_eq!(
            asserted_app_front(&mut chosen, PARTIES, &behind),
            Front::Other(Rival::Displaced)
        );
        assert_eq!(chosen, Some(4));
        let front = [window(4, TARGET), window(9, OTHER)];
        let mut chosen = None;
        assert_eq!(
            asserted_app_front(&mut chosen, PARTIES, &front),
            Front::Target
        );
        assert_eq!(chosen, None);
    }
}
