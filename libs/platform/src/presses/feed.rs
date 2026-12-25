use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use qol_sync::{Condvar, Mutex};

use super::platform;
use super::{Press, PressClockUnreadable, Presses};

const STARTUP_WAIT: Duration = Duration::from_millis(100);
const OLDEST_BELIEVABLE_AGE: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Unobservable {
    Unsupported,
    NoDisplay,
    WaylandSession,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum ObserverStatus {
    Starting,
    Live { keys: bool },
    Refused(Unobservable),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PressedButton {
    pub pointer: u16,
    pub number: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PressEvent {
    pub press: Press,
    pub at: Instant,
    pub escape: bool,
    pub button: Option<PressedButton>,
}

pub struct PressSubscription {
    feed: &'static Feed,
    id: u64,
}

impl Drop for PressSubscription {
    fn drop(&mut self) {
        self.feed.unsubscribe(self.id);
    }
}

pub fn watch_presses() -> Result<(PressSubscription, Receiver<PressEvent>), Unobservable> {
    started().subscribe()
}

static FEED: OnceLock<Feed> = OnceLock::new();

pub(super) fn started() -> &'static Feed {
    let mut first = false;
    let feed = FEED.get_or_init(|| {
        first = true;
        Feed::new()
    });
    if first {
        platform::start(feed);
    }
    feed.wait_started(STARTUP_WAIT);
    feed
}

#[derive(Clone, Copy, Debug, Default)]
struct Last {
    pointer: Option<Instant>,
    key: Option<Instant>,
}

struct State {
    status: ObserverStatus,
    covered_from: Option<Instant>,
    last: Last,
    subscribers: Vec<(u64, Sender<PressEvent>)>,
    next_id: u64,
}

pub(super) struct Feed {
    state: Mutex<State>,
    settled: Condvar,
}

impl Feed {
    fn new() -> Self {
        Self {
            state: Mutex::new(State {
                status: ObserverStatus::Starting,
                covered_from: None,
                last: Last::default(),
                subscribers: Vec::new(),
                next_id: 0,
            }),
            settled: Condvar::new(),
        }
    }

    pub(super) fn live(&self, keys: bool) {
        let mut state = self.state.lock();
        state.status = ObserverStatus::Live { keys };
        state.covered_from = Some(Instant::now());
        drop(state);
        self.settled.notify_all();
    }

    pub(super) fn refused(&self, why: Unobservable) {
        let mut state = self.state.lock();
        state.status = ObserverStatus::Refused(why);
        state.covered_from = None;
        state.subscribers.clear();
        drop(state);
        self.settled.notify_all();
        log::warn!("input presses cannot be observed: {why:?}");
    }

    pub(super) fn note(&self, press: Press, age: Duration, escape: bool) {
        self.record(press, age, escape, None);
    }

    pub(super) fn record(
        &self,
        press: Press,
        age: Duration,
        escape: bool,
        button: Option<PressedButton>,
    ) {
        let at = happened_at(Instant::now(), age);
        let mut state = self.state.lock();
        let last = match press {
            Press::Pointer => &mut state.last.pointer,
            Press::Key => &mut state.last.key,
        };
        if last.is_none_or(|seen| at > seen) {
            *last = Some(at);
        }
        let event = PressEvent {
            press,
            at,
            escape,
            button,
        };
        state
            .subscribers
            .retain(|(_, sender)| sender.send(event).is_ok());
    }

    pub(super) fn presses_since(&self, mark: Instant) -> Result<Presses, PressClockUnreadable> {
        let state = self.state.lock();
        let ObserverStatus::Live { keys } = state.status else {
            return Err(PressClockUnreadable);
        };
        if state.covered_from.is_none_or(|from| from > mark) {
            return Err(PressClockUnreadable);
        }
        let after = |seen: Option<Instant>| seen.filter(|at| *at > mark).map(|at| at - mark);
        Ok(Presses {
            pointer: after(state.last.pointer),
            key: if keys {
                Ok(after(state.last.key))
            } else {
                Err(PressClockUnreadable)
            },
        })
    }

    fn subscribe(&'static self) -> Result<(PressSubscription, Receiver<PressEvent>), Unobservable> {
        let mut state = self.state.lock();
        if let ObserverStatus::Refused(why) = state.status {
            return Err(why);
        }
        let id = state.next_id;
        state.next_id += 1;
        let (sender, receiver) = mpsc::channel();
        state.subscribers.push((id, sender));
        Ok((PressSubscription { feed: self, id }, receiver))
    }

    fn unsubscribe(&self, id: u64) {
        self.state
            .lock()
            .subscribers
            .retain(|(held, _)| *held != id);
    }

    #[cfg(test)]
    fn status(&self) -> ObserverStatus {
        self.state.lock().status
    }

    fn wait_started(&self, limit: Duration) {
        let state = self.state.lock();
        let _ = self.settled.wait_timeout_while(state, limit, |state| {
            state.status == ObserverStatus::Starting
        });
    }
}

fn happened_at(now: Instant, age: Duration) -> Instant {
    if age > OLDEST_BELIEVABLE_AGE {
        return now;
    }
    now.checked_sub(age).unwrap_or(now)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(value: u64) -> Duration {
        Duration::from_millis(value)
    }

    fn feed() -> &'static Feed {
        Box::leak(Box::new(Feed::new()))
    }

    #[test]
    fn a_feed_that_is_not_live_cannot_be_read() {
        let feed = feed();
        let mark = Instant::now();
        assert_eq!(feed.presses_since(mark), Err(PressClockUnreadable));
        feed.refused(Unobservable::NoDisplay);
        assert_eq!(feed.presses_since(mark), Err(PressClockUnreadable));
        assert_eq!(
            feed.status(),
            ObserverStatus::Refused(Unobservable::NoDisplay)
        );
    }

    #[test]
    fn a_mark_taken_before_the_feed_went_live_cannot_be_read() {
        let feed = feed();
        let mark = Instant::now();
        std::thread::sleep(ms(2));
        feed.live(true);
        assert_eq!(feed.presses_since(mark), Err(PressClockUnreadable));
        assert!(feed.presses_since(Instant::now()).is_ok());
    }

    #[test]
    fn a_feed_the_os_paused_covers_only_marks_after_it_went_live_again() {
        let feed = feed();
        feed.live(true);
        let mark = Instant::now();
        std::thread::sleep(ms(2));
        feed.live(true);
        assert_eq!(feed.presses_since(mark), Err(PressClockUnreadable));
    }

    #[test]
    fn a_press_counts_only_when_it_came_after_the_mark() {
        let feed = feed();
        feed.live(true);
        let mark = Instant::now();
        assert_eq!(feed.presses_since(mark), Ok(Presses::default()));
        std::thread::sleep(ms(3));
        feed.note(Press::Pointer, Duration::ZERO, false);
        let presses = feed.presses_since(mark).unwrap();
        assert!(presses.pointer.is_some_and(|at| at >= ms(3)));
        assert_eq!(presses.key, Ok(None));
        let later = Instant::now();
        assert_eq!(feed.presses_since(later), Ok(Presses::default()));
    }

    #[test]
    fn a_press_is_placed_at_its_event_time_not_its_arrival() {
        let feed = feed();
        feed.live(true);
        let mark = Instant::now();
        std::thread::sleep(ms(40));
        let before = mark.elapsed();
        feed.note(Press::Key, ms(30), false);
        let after = mark.elapsed();
        let at = feed.presses_since(mark).unwrap().key.unwrap().unwrap();
        let arrived = at + ms(30);
        assert!(
            before <= arrived && arrived <= after,
            "key at {at:?}, noted between {before:?} and {after:?}"
        );
    }

    #[test]
    fn a_feed_that_cannot_hear_keys_says_so_and_still_reads_pointer_presses() {
        let feed = feed();
        feed.live(false);
        let mark = Instant::now();
        std::thread::sleep(ms(3));
        feed.note(Press::Pointer, Duration::ZERO, false);
        feed.note(Press::Key, Duration::ZERO, false);
        let presses = feed.presses_since(mark).unwrap();
        assert!(presses.pointer.is_some());
        assert_eq!(presses.key, Err(PressClockUnreadable));
    }

    #[test]
    fn a_late_report_of_an_older_press_never_moves_the_last_press_back() {
        let feed = feed();
        feed.live(true);
        let mark = Instant::now();
        std::thread::sleep(ms(20));
        feed.note(Press::Pointer, Duration::ZERO, false);
        let newest = feed.presses_since(mark).unwrap().pointer;
        feed.note(Press::Pointer, ms(1_500), false);
        assert_eq!(feed.presses_since(mark).unwrap().pointer, newest);
    }

    #[test]
    fn an_age_the_clocks_cannot_explain_counts_as_now() {
        let now = Instant::now();
        let cases = [
            ("fresh", ms(0), Some(ms(0))),
            ("a few frames old", ms(40), Some(ms(40))),
            ("older than any queue", ms(5_000), Some(ms(0))),
        ];
        for (case, age, back) in cases {
            let at = happened_at(now, age);
            assert_eq!(now.checked_duration_since(at), back, "case: {case}");
        }
    }

    #[test]
    fn every_subscriber_hears_each_press_until_it_lets_go() {
        let feed = feed();
        feed.live(false);
        let (first, first_events) = feed.subscribe().unwrap();
        let (_second, second_events) = feed.subscribe().unwrap();
        feed.note(Press::Key, Duration::ZERO, true);
        let heard = first_events.try_recv().unwrap();
        assert_eq!((heard.press, heard.escape), (Press::Key, true));
        assert_eq!(second_events.try_recv().unwrap().press, Press::Key);
        drop(first);
        feed.note(Press::Pointer, Duration::ZERO, false);
        assert!(first_events.try_recv().is_err());
        assert_eq!(second_events.try_recv().unwrap().press, Press::Pointer);
    }

    #[test]
    fn a_refusal_ends_every_subscription_and_refuses_new_ones() {
        let feed = feed();
        let (_held, events) = feed.subscribe().unwrap();
        feed.refused(Unobservable::WaylandSession);
        assert_eq!(
            events.recv_timeout(ms(50)),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
        assert_eq!(feed.subscribe().err(), Some(Unobservable::WaylandSession));
    }

    #[test]
    fn a_wait_for_a_feed_that_never_starts_gives_up() {
        let feed = feed();
        let started = Instant::now();
        feed.wait_started(ms(20));
        assert!(started.elapsed() >= ms(20));
        assert_eq!(feed.status(), ObserverStatus::Starting);
    }
}
