use std::sync::OnceLock;
use std::time::{Duration, Instant};

use futures::channel::mpsc::{unbounded, TryRecvError, UnboundedReceiver, UnboundedSender};
use futures::StreamExt as _;
use qol_runtime::local_http::Client;
use qol_sync::Mutex;

const RECONNECT_DELAY: Duration = Duration::from_secs(1);
const STREAM_IDLE_LIMIT: Duration = Duration::from_secs(45);
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum QueryEvent {
    Resync,
    Changed(Vec<String>),
}

struct Subscriber {
    plugin_id: String,
    sender: UnboundedSender<QueryEvent>,
}

static SUBSCRIBERS: Mutex<Vec<Subscriber>> = Mutex::new(Vec::new());
static LISTENER: OnceLock<()> = OnceLock::new();

pub(super) fn subscribe(plugin_id: &str) -> UnboundedReceiver<QueryEvent> {
    let (sender, receiver) = unbounded();
    SUBSCRIBERS.lock().push(Subscriber {
        plugin_id: plugin_id.to_string(),
        sender,
    });
    LISTENER.get_or_init(|| {
        if let Err(error) = std::thread::Builder::new()
            .name("qol-settings-events".into())
            .spawn(listen)
        {
            log::warn!("settings: cannot start the tray event listener: {error}");
        }
    });
    receiver
}

fn listen() {
    let Ok(token) = std::env::var(qol_conventions::ENV_HTTP_TOKEN) else {
        log::warn!("settings: no tray HTTP token, pushed queries keep their first answer");
        return;
    };
    let mut warned = false;
    loop {
        let client = Client::tray(token.clone()).with_io_timeout(STREAM_IDLE_LIMIT);
        let result = client.stream_events(
            qol_conventions::api_routes::EVENTS,
            || {
                warned = false;
                broadcast(|_| Some(QueryEvent::Resync));
            },
            |data| {
                match tray_event(data) {
                    Some(TrayEvent::QueriesChanged { plugin_id, queries }) => {
                        broadcast(|subscriber| {
                            (subscriber.plugin_id == plugin_id)
                                .then(|| QueryEvent::Changed(queries.clone()))
                        });
                    }
                    Some(TrayEvent::Lagged) => broadcast(|_| Some(QueryEvent::Resync)),
                    None => {}
                }
                true
            },
        );
        if let Err(error) = result {
            if !warned {
                warned = true;
                log::warn!("settings: tray event stream dropped, reconnecting: {error}");
            }
        }
        std::thread::sleep(RECONNECT_DELAY);
    }
}

fn broadcast(event_for: impl Fn(&Subscriber) -> Option<QueryEvent>) {
    SUBSCRIBERS
        .lock()
        .retain(|subscriber| match event_for(subscriber) {
            Some(event) => subscriber.sender.unbounded_send(event).is_ok(),
            None => !subscriber.sender.is_closed(),
        });
}

#[derive(Debug, PartialEq, Eq)]
enum TrayEvent {
    QueriesChanged {
        plugin_id: String,
        queries: Vec<String>,
    },
    Lagged,
}

fn tray_event(data: &str) -> Option<TrayEvent> {
    #[derive(serde::Deserialize)]
    struct Event {
        #[serde(rename = "type")]
        kind: String,
        #[serde(default)]
        plugin_id: String,
        #[serde(default)]
        queries: Vec<String>,
    }
    let event: Event = serde_json::from_str(data).ok()?;
    match event.kind.as_str() {
        qol_conventions::tray_events::QUERIES_CHANGED => Some(TrayEvent::QueriesChanged {
            plugin_id: event.plugin_id,
            queries: event.queries,
        }),
        qol_conventions::tray_events::EVENTS_LAGGED => Some(TrayEvent::Lagged),
        _ => None,
    }
}

pub(super) struct PushedFeed {
    pushed: PushedQueries,
    events: Option<UnboundedReceiver<QueryEvent>>,
}

impl PushedFeed {
    pub(super) fn subscribe(plugin_id: &str, pushed: Vec<bool>) -> Self {
        Self {
            pushed: PushedQueries::new(pushed),
            events: Some(subscribe(plugin_id)),
        }
    }

    pub(super) fn is_pushed(&self, index: usize) -> bool {
        self.events.is_some() && self.pushed.is_pushed(index)
    }

    pub(super) fn take_woken(&mut self, index: usize) -> bool {
        self.pushed.woken.get_mut(index).is_some_and(std::mem::take)
    }

    pub(super) fn drain(&mut self, queries: &[String], due: &mut [Instant]) {
        while let Some(events) = self.events.as_mut() {
            match events.try_recv() {
                Ok(event) => self.pushed.mark_due(&event, queries, due, Instant::now()),
                Err(TryRecvError::Closed) => self.events = None,
                Err(TryRecvError::Empty) => break,
            }
        }
    }

    pub(super) async fn wait(
        &mut self,
        timer: impl std::future::Future<Output = ()>,
        queries: &[String],
        due: &mut [Instant],
    ) {
        let Some(events) = self.events.as_mut() else {
            timer.await;
            return;
        };
        let timer = futures::FutureExt::fuse(timer);
        futures::pin_mut!(timer);
        futures::select_biased! {
            event = events.next() => match event {
                Some(event) => self.pushed.mark_due(&event, queries, due, Instant::now()),
                None => self.events = None,
            },
            () = timer => {}
        }
    }
}

struct PushedQueries {
    pushed: Vec<bool>,
    woken: Vec<bool>,
}

impl PushedQueries {
    fn new(pushed: Vec<bool>) -> Self {
        let woken = vec![false; pushed.len()];
        Self { pushed, woken }
    }

    fn is_pushed(&self, index: usize) -> bool {
        self.pushed.get(index).copied().unwrap_or(false)
    }

    fn mark_due(
        &mut self,
        event: &QueryEvent,
        queries: &[String],
        due: &mut [Instant],
        now: Instant,
    ) {
        for (index, (query, slot)) in queries.iter().zip(due.iter_mut()).enumerate() {
            let due_now = match event {
                QueryEvent::Resync => self.is_pushed(index),
                QueryEvent::Changed(names) => names.iter().any(|name| name == query),
            };
            if due_now {
                *slot = now;
                if let Some(woken) = self.woken.get_mut(index) {
                    *woken = true;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_events_read_as_changed_queries_or_a_lag() {
        let cases = [
            (
                r#"{"type":"queries_changed","plugin_id":"plugin-sound","queries":["volume"]}"#,
                Some(TrayEvent::QueriesChanged {
                    plugin_id: "plugin-sound".to_string(),
                    queries: vec!["volume".to_string()],
                }),
            ),
            (
                r#"{"type":"events_lagged","skipped":3}"#,
                Some(TrayEvent::Lagged),
            ),
            (
                r#"{"type":"status_changed","plugin_id":"plugin-sound","status":{}}"#,
                None,
            ),
            ("not json", None),
        ];
        for (data, expected) in cases {
            assert_eq!(tray_event(data), expected, "{data}");
        }
    }

    #[test]
    fn a_push_makes_its_named_queries_due_and_a_resync_every_pushed_one() {
        let queries = ["volume", "outputs", "mute_status"].map(String::from);
        let mut pushed = PushedQueries::new(vec![true, false, true]);
        let now = Instant::now();
        let later = now + Duration::from_secs(60);

        let mut due = [later; 3];
        pushed.mark_due(
            &QueryEvent::Changed(vec!["volume".into(), "outputs".into()]),
            &queries,
            &mut due,
            now,
        );
        assert_eq!(due, [now, now, later]);
        assert_eq!(pushed.woken, [true, true, false]);
        pushed.woken = vec![false; 3];

        let mut due = [later; 3];
        pushed.mark_due(&QueryEvent::Resync, &queries, &mut due, now);
        assert_eq!(due, [now, later, now]);
        assert_eq!(pushed.woken, [true, false, true]);
    }
}
