use super::*;
use qol_platform::PressClockUnreadable;

const TEARDOWN_LOOKS: [Duration; 18] = millis([
    60, 40, 50, 50, 50, 50, 50, 50, 50, 50, 50, 50, 50, 100, 150, 150, 450, 500,
]);
const UNDO_WINDOW: Duration = Duration::from_millis(600);
const TEARDOWN: Cadence = Cadence {
    looks: &TEARDOWN_LOOKS,
    undo_window: UNDO_WINDOW,
};
const COMMIT: Duration = Duration::from_millis(1050);
const LAUNCH: Duration = Duration::from_millis(2000);
const LOOKS_IN_COMMIT: usize = 16;

#[derive(Clone)]
struct World {
    front: Front,
    changes: Vec<(u64, Front)>,
    pointer: Vec<u64>,
    keys: Vec<u64>,
    pointer_over_target: Vec<(u64, bool)>,
    clock_readable: bool,
    keys_heard: bool,
    asserts_work: bool,
    cut_at: Option<u64>,
    assert_reply: FocusReply,
}

fn switching() -> World {
    World {
        front: Front::Other(Rival::Displaced),
        changes: Vec::new(),
        pointer: Vec::new(),
        keys: Vec::new(),
        pointer_over_target: Vec::new(),
        clock_readable: true,
        keys_heard: true,
        asserts_work: true,
        cut_at: None,
        assert_reply: FocusReply::Sent,
    }
}

fn launching() -> World {
    World {
        front: Front::Gone,
        ..switching()
    }
}

impl World {
    fn then(mut self, at: u64, front: Front) -> Self {
        self.changes.push((at, front));
        self
    }

    fn click(mut self, at: u64) -> Self {
        self.pointer.push(at);
        self.pointer_over_target.push((at, false));
        self
    }

    fn click_in_target(mut self, at: u64) -> Self {
        self.pointer.push(at);
        self.pointer_over_target.push((at, true));
        self
    }

    fn pointer_leaves_target(mut self, at: u64) -> Self {
        self.pointer_over_target.push((at, false));
        self
    }

    fn keys(mut self, at: &[u64]) -> Self {
        self.keys.extend_from_slice(at);
        self
    }

    fn cut(mut self, at: u64) -> Self {
        self.cut_at = Some(at);
        self
    }

    fn unreadable(mut self) -> Self {
        self.clock_readable = false;
        self
    }

    fn keys_unheard(mut self) -> Self {
        self.keys_heard = false;
        self
    }

    fn stubborn(mut self) -> Self {
        self.asserts_work = false;
        self
    }

    fn replying(mut self, reply: FocusReply) -> Self {
        self.assert_reply = reply;
        self
    }

    fn settle(&mut self, now: u64) {
        while let Some(&(at, front)) = self.changes.first() {
            if at > now {
                break;
            }
            self.front = front;
            self.changes.remove(0);
        }
    }

    fn assert(&mut self, now: u64) -> FocusReply {
        self.settle(now);
        if self.asserts_work && self.front != Front::Gone {
            self.front = Front::Target;
        }
        self.assert_reply
    }

    fn seen(&mut self, now: u64) -> Seen {
        self.settle(now);
        let last = |presses: &[u64]| {
            presses
                .iter()
                .copied()
                .filter(|at| *at <= now)
                .max()
                .map(Duration::from_millis)
        };
        Seen {
            at: Duration::from_millis(now),
            front: self.front,
            presses: self.clock_readable.then(|| Presses {
                pointer: last(&self.pointer),
                key: if self.keys_heard {
                    Ok(last(&self.keys))
                } else {
                    Err(PressClockUnreadable)
                },
            }),
            pointer_on_target: self
                .pointer_over_target
                .iter()
                .filter(|(at, _)| *at <= now)
                .max_by_key(|(at, _)| *at)
                .is_some_and(|(_, over)| *over),
        }
    }
}

fn pursue(lead: Lead, patience: Duration, mut world: World) -> (End, Vec<u64>) {
    let mut machine = Pursuit::new(lead, TEARDOWN, patience);
    let mut now = 0;
    let mut asserts = Vec::new();
    let mut reply = FocusReply::Started;
    loop {
        reply = match machine.resume(reply) {
            Step::Call(FocusCall::Assert(attempt)) => {
                assert_eq!(usize::from(attempt), asserts.len());
                asserts.push(now);
                world.assert(now)
            }
            Step::Call(FocusCall::Wait(gap)) => {
                let due = now + gap.as_millis() as u64;
                match world.cut_at {
                    Some(cut) if cut <= due => FocusReply::Waited(Wait::Cut),
                    _ => {
                        now = due;
                        FocusReply::Waited(Wait::Elapsed)
                    }
                }
            }
            Step::Call(FocusCall::Look) => FocusReply::Seen(world.seen(now)),
            Step::Call(other) => panic!("a pursuit never makes {other:?}"),
            Step::End(end) => {
                assert_eq!(usize::from(machine.asserts()), asserts.len());
                assert_eq!(machine.resume(FocusReply::Sent), Step::End(end));
                return (end, asserts);
            }
        };
    }
}

#[test]
fn a_committed_switch_holds_the_front_through_the_teardown_and_yields_to_the_user() {
    use Front::{Gone, Other};
    use Rival::{Displaced, Third};
    let cases: Vec<(&str, World, End, Vec<u64>)> =
        vec![
        ("clean switch", switching(), End::Settled, vec![0]),
        (
            "the teardown restores the old app at 90",
            switching().then(90, Other(Displaced)),
            End::Settled,
            vec![0, 100],
        ),
        (
            "the teardown restores the old app at 480",
            switching().then(480, Other(Displaced)),
            End::Settled,
            vec![0, 500],
        ),
        (
            "a click on the old window at 300",
            switching().click(300).then(300, Other(Displaced)),
            End::Yielded(Press::Pointer),
            vec![0],
        ),
        (
            "a click that a look still sees the target in front of",
            switching().click(295).then(340, Other(Displaced)),
            End::Yielded(Press::Pointer),
            vec![0],
        ),
        (
            "a click on the old window at 410",
            switching().click(410).then(430, Other(Displaced)),
            End::Yielded(Press::Pointer),
            vec![0],
        ),
        (
            "typing into the target while the old app is restored at 480",
            switching()
                .keys(&[150, 220, 300, 380, 470])
                .then(480, Other(Displaced)),
            End::Settled,
            vec![0, 500],
        ),
        (
            "a keyboard switch to a third app at 300",
            switching().keys(&[290]).then(300, Other(Third)),
            End::Yielded(Press::Key),
            vec![0],
        ),
        (
            "a click on a third app while the pointer rests over the target",
            switching().click_in_target(290).then(300, Other(Third)),
            End::Yielded(Press::Pointer),
            vec![0],
        ),
        (
            "the picker reopens at 200",
            switching().cut(200),
            End::Superseded,
            vec![0],
        ),
        (
            "the target closes at 300",
            switching().then(300, Gone),
            End::TargetGone,
            vec![0],
        ),
        (
            "a click in the target at 200, the old app restored at 480",
            switching().click_in_target(200).then(480, Other(Displaced)),
            End::Settled,
            vec![0, 500],
        ),
        (
            "a click in the target at 410, the old app restored at 480",
            switching().click_in_target(410).then(480, Other(Displaced)),
            End::Settled,
            vec![0, 500],
        ),
        (
            "a click in the target at 200, the pointer gone by 300, the old app restored at 480",
            switching()
                .click_in_target(200)
                .pointer_leaves_target(300)
                .then(480, Other(Displaced)),
            End::Settled,
            vec![0, 500],
        ),
        (
            "a click in the target at 200, then a click on the old window at 400",
            switching()
                .click_in_target(200)
                .click(400)
                .then(410, Other(Displaced)),
            End::Yielded(Press::Pointer),
            vec![0],
        ),
        (
            "a click on the old window at 200 that brings nothing forward, restored at 480",
            switching().click(200).then(480, Other(Displaced)),
            End::Settled,
            vec![0, 500],
        ),
        (
            "lost at 90 and again at 300 to the old app",
            switching()
                .then(90, Other(Displaced))
                .then(300, Other(Displaced)),
            End::Settled,
            vec![0, 100, 300],
        ),
        (
            "lost at 90 and again at 300 to a third app",
            switching().then(90, Other(Third)).then(300, Other(Third)),
            End::Lost(Third),
            vec![0, 100],
        ),
        (
            "lost at 90 and again to the old app once the undo window passed",
            switching()
                .then(90, Other(Displaced))
                .then(580, Other(Displaced)),
            End::Lost(Displaced),
            vec![0, 100],
        ),
        (
            "a keyboard switch to a third app at 300 that the feed cannot hear",
            switching().keys_unheard().keys(&[290]).then(300, Other(Third)),
            End::Lost(Third),
            vec![0],
        ),
        (
            "keys unheard, a third app in front before the target ever was is asserted over",
            World {
                front: Gone,
                ..switching()
            }
            .keys_unheard()
            .then(60, Other(Third)),
            End::Settled,
            vec![0, 60],
        ),
        (
            "keys unheard, the teardown restores the old app at 480",
            switching().keys_unheard().then(480, Other(Displaced)),
            End::Settled,
            vec![0, 500],
        ),
        (
            "keys unheard, a click on the old window at 300",
            switching()
                .keys_unheard()
                .click(300)
                .then(300, Other(Displaced)),
            End::Yielded(Press::Pointer),
            vec![0],
        ),
        (
            "a press clock that cannot be read settles at the first look in front",
            switching().unreadable().then(480, Other(Displaced)),
            End::Settled,
            vec![0],
        ),
        (
            "a target on another Space that shows up at 320",
            World {
                front: Gone,
                ..switching()
            }
            .then(320, Other(Displaced)),
            End::Settled,
            vec![0, 60, 100, 150, 200, 250, 300, 350],
        ),
        (
            "a target on another Space is asserted while the user types",
            World {
                front: Gone,
                ..switching()
            }
            .keys(&[80, 140])
            .then(120, Other(Displaced)),
            End::Settled,
            vec![0, 60, 100, 150],
        ),
        (
            "a click while the target is still off screen",
            World {
                front: Gone,
                ..switching()
            }
            .click(80),
            End::Yielded(Press::Pointer),
            vec![0, 60],
        ),
        (
            "a refused first assert",
            switching().replying(FocusReply::Refused(Refusal::NoSuchTarget)),
            End::Refused(Refusal::NoSuchTarget),
            vec![0],
        ),
        (
            "a failed first assert",
            switching().replying(FocusReply::Failed),
            End::Refused(Refusal::AssertFailed),
            vec![0],
        ),
        (
            "a desktop without the call",
            switching().replying(FocusReply::Unsupported),
            End::Refused(Refusal::Unsupported(Lacks::Platform)),
            vec![0],
        ),
    ];
    for (case, world, end, asserts) in cases {
        assert_eq!(
            pursue(Lead::Assert, COMMIT, world),
            (end, asserts),
            "case: {case}"
        );
    }
}

#[test]
fn a_target_that_never_takes_the_front_is_asserted_at_every_look_and_then_left() {
    let (end, asserts) = pursue(Lead::Assert, COMMIT, switching().stubborn());
    assert_eq!(end, End::Unwatched);
    assert_eq!(asserts.len(), LOOKS_IN_COMMIT + 1);
    assert_eq!(asserts.last(), Some(&1050));
}

#[test]
fn a_target_that_never_shows_is_given_up_without_a_last_assert() {
    let hidden = World {
        front: Front::Gone,
        ..switching()
    };
    let (end, asserts) = pursue(Lead::Assert, COMMIT, hidden);
    assert_eq!(end, End::NeverAppeared);
    assert_eq!(asserts.len(), LOOKS_IN_COMMIT);
    assert_eq!(asserts.last(), Some(&900));
}

#[test]
fn a_followed_launch_is_asserted_only_when_it_shows_up_behind() {
    use Front::{Other, Target};
    use Rival::Displaced;
    let cases: Vec<(&str, World, End, Vec<u64>)> = vec![
        (
            "it takes the front by itself",
            launching().then(100, Target),
            End::Settled,
            vec![],
        ),
        (
            "it shows up behind",
            launching().then(180, Other(Displaced)),
            End::Settled,
            vec![200],
        ),
        (
            "in front at 100, the closing requester restores the old app at 300",
            launching().then(100, Target).then(300, Other(Displaced)),
            End::Settled,
            vec![300],
        ),
        ("it never shows", launching(), End::NeverAppeared, vec![]),
        (
            "a click elsewhere before it shows up behind",
            launching().click(150).then(180, Other(Displaced)),
            End::Yielded(Press::Pointer),
            vec![],
        ),
        (
            "a click before it shows at all",
            launching().click(120),
            End::Yielded(Press::Pointer),
            vec![],
        ),
        (
            "the user keeps typing while it launches",
            launching().keys(&[80, 140]),
            End::Yielded(Press::Key),
            vec![],
        ),
        (
            "typing into it once it was in front does not give it up",
            launching()
                .then(100, Target)
                .keys(&[200, 260])
                .then(300, Other(Displaced)),
            End::Settled,
            vec![300],
        ),
        (
            "a newer request while it launches",
            launching().cut(120),
            End::Superseded,
            vec![],
        ),
    ];
    for (case, world, end, asserts) in cases {
        assert_eq!(
            pursue(Lead::Follow, LAUNCH, world),
            (end, asserts),
            "case: {case}"
        );
    }
}

#[test]
fn patience_cuts_the_watch_by_how_long_it_has_run() {
    let cases: [(&str, Lead, u64, End, Vec<u64>); 6] = [
        (
            "no patience: one assert",
            Lead::Assert,
            0,
            End::Unwatched,
            vec![0],
        ),
        (
            "no patience: a follow does nothing",
            Lead::Follow,
            0,
            End::Unwatched,
            vec![],
        ),
        (
            "one millisecond short of the first look",
            Lead::Assert,
            59,
            End::Unwatched,
            vec![0],
        ),
        ("two looks", Lead::Assert, 100, End::Settled, vec![0]),
        (
            "the whole undo window",
            Lead::Assert,
            600,
            End::Settled,
            vec![0],
        ),
        (
            "longer than every look",
            Lead::Assert,
            60_000,
            End::Settled,
            vec![0],
        ),
    ];
    for (case, lead, patience, end, asserts) in cases {
        assert_eq!(
            pursue(lead, Duration::from_millis(patience), switching()),
            (end, asserts),
            "case: {case}"
        );
    }
}

#[test]
fn looks_are_kept_while_their_running_total_fits_the_patience() {
    let cases = [
        (0, 0),
        (59, 0),
        (60, 1),
        (99, 1),
        (100, 2),
        (1050, LOOKS_IN_COMMIT),
        (2000, 18),
    ];
    for (patience, kept) in cases {
        assert_eq!(
            looks_within(&TEARDOWN_LOOKS, Duration::from_millis(patience)).len(),
            kept,
            "patience: {patience}"
        );
    }
    assert_eq!(looks_within(&TEARDOWN_LOOKS, Duration::MAX).len(), 18);
}

#[test]
fn a_stalled_patient_target_stops_at_the_last_look_inside_the_patience() {
    let (end, asserts) = pursue(
        Lead::Assert,
        Duration::from_millis(150),
        switching().stubborn(),
    );
    assert_eq!((end, asserts), (End::Unwatched, vec![0, 60, 100, 150]));
}

#[test]
fn a_press_is_judged_by_where_the_pointer_was_when_a_look_first_saw_it() {
    let seen = |pressed_at: u64, pointer_on_target: bool| Seen {
        at: Duration::from_millis(pressed_at + 30),
        front: Front::Target,
        presses: Some(Presses {
            pointer: Some(Duration::from_millis(pressed_at)),
            key: Ok(None),
        }),
        pointer_on_target,
    };
    let cases = [
        ("the same press read again", 200, true),
        ("the same press read a little later", 220, true),
        ("a newer press", 221, false),
        ("a much newer press", 900, false),
    ];
    for (case, read_again_at, still_on_target) in cases {
        let mut machine = Pursuit::new(Lead::Assert, TEARDOWN, COMMIT);
        machine.note_pointer_press(&seen(200, true));
        machine.note_pointer_press(&seen(read_again_at, false));
        assert_eq!(
            machine.pointer_press.map(|press| press.on_target),
            Some(still_on_target),
            "case: {case}"
        );
    }
}

#[test]
fn a_look_without_a_pointer_press_leaves_the_last_press_as_it_was_judged() {
    let mut machine = Pursuit::new(Lead::Assert, TEARDOWN, COMMIT);
    let quiet = Seen {
        at: Duration::from_millis(100),
        front: Front::Target,
        presses: Some(Presses::default()),
        pointer_on_target: true,
    };
    machine.note_pointer_press(&quiet);
    assert_eq!(machine.pointer_press, None);
    let unreadable = Seen {
        presses: None,
        ..quiet
    };
    machine.note_pointer_press(&unreadable);
    assert_eq!(machine.pointer_press, None);
}
