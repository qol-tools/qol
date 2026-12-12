use std::thread;
use std::time::Duration;

use qol_runtime::protocol::{RuntimeEvent, RuntimeEventKind};
use qol_runtime::{PlatformStateClient, Subscription};

use crate::capture_path::DisplayChanges;

const RESUBSCRIBE: Duration = Duration::from_secs(2);

pub(super) fn from_tray() -> Box<dyn DisplayChanges> {
    Box::new(Changes::new(TrayFeed::default()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Event {
    Monitors,
    Other,
}

trait Feed: Send {
    fn subscribe(&mut self) -> bool;
    fn next_event(&mut self) -> Option<Event>;
    fn pause(&mut self);
}

#[derive(Default)]
struct TrayFeed {
    subscription: Option<Subscription>,
}

impl Feed for TrayFeed {
    fn subscribe(&mut self) -> bool {
        self.subscription =
            PlatformStateClient::from_env().subscribe(vec![RuntimeEventKind::MonitorsChanged]);
        self.subscription.is_some()
    }

    fn next_event(&mut self) -> Option<Event> {
        let event = self.subscription.as_mut()?.next_event()?;
        if matches!(event, RuntimeEvent::MonitorsChanged { .. }) {
            Some(Event::Monitors)
        } else {
            Some(Event::Other)
        }
    }

    fn pause(&mut self) {
        thread::sleep(RESUBSCRIBE);
    }
}

struct Changes<F> {
    feed: F,
    subscribed: bool,
    waiting: bool,
}

impl<F> Changes<F> {
    fn new(feed: F) -> Self {
        Self {
            feed,
            subscribed: false,
            waiting: false,
        }
    }
}

impl<F: Feed> Changes<F> {
    fn subscribe(&mut self) -> bool {
        self.subscribed = self.feed.subscribe();
        if self.subscribed {
            self.waiting = false;
            return true;
        }
        if !self.waiting {
            self.waiting = true;
            log::warn!(
                "qol-tray does not report monitor changes; asking again every {}s",
                RESUBSCRIBE.as_secs()
            );
        }
        self.feed.pause();
        false
    }
}

impl<F: Feed> DisplayChanges for Changes<F> {
    fn next_change(&mut self) -> bool {
        loop {
            if !self.subscribed {
                if self.subscribe() {
                    return true;
                }
            } else {
                match self.feed.next_event() {
                    Some(Event::Monitors) => return true,
                    Some(Event::Other) => {}
                    None => {
                        log::warn!("the monitor change subscription ended; subscribing again");
                        self.subscribed = false;
                        self.feed.pause();
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use super::*;

    struct Script {
        subscribes: VecDeque<bool>,
        events: VecDeque<Option<Event>>,
        calls: Vec<&'static str>,
    }

    impl Feed for Script {
        fn subscribe(&mut self) -> bool {
            let accepted = self.subscribes.pop_front().expect("one more subscribe");
            self.calls
                .push(if accepted { "subscribed" } else { "refused" });
            accepted
        }

        fn next_event(&mut self) -> Option<Event> {
            let event = self.events.pop_front().expect("one more event");
            self.calls.push(match event {
                Some(Event::Monitors) => "monitors",
                Some(Event::Other) => "other",
                None => "ended",
            });
            event
        }

        fn pause(&mut self) {
            self.calls.push("pause");
        }
    }

    #[test]
    fn a_change_follows_each_monitor_event_and_each_new_subscription() {
        let feed = Script {
            subscribes: [false, false, true, true].into(),
            events: [
                Some(Event::Other),
                Some(Event::Monitors),
                None,
                Some(Event::Monitors),
            ]
            .into(),
            calls: Vec::new(),
        };
        let mut changes = Changes::new(feed);

        for _ in 0..4 {
            assert!(changes.next_change());
        }

        assert_eq!(
            changes.feed.calls,
            [
                "refused",
                "pause",
                "refused",
                "pause",
                "subscribed",
                "other",
                "monitors",
                "ended",
                "pause",
                "subscribed",
                "monitors",
            ]
        );
    }
}
