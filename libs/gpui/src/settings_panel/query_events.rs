use std::sync::OnceLock;
use std::time::{Duration, Instant};

use futures::channel::mpsc::{unbounded, TryRecvError, UnboundedReceiver, UnboundedSender};
use futures::StreamExt as _;
use qol_runtime::local_http::Client;
use qol_sync::Mutex;

const RECONNECT_DELAY: Duration = Duration::from_secs(1);
const STREAM_IDLE_LIMIT: Duration = Duration::from_secs(45);
const QUERIES_CHANGED: &str = "queries_changed";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum QueryEvent {
    Opened,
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
                broadcast(|_| Some(QueryEvent::Opened));
            },
            |data| {
                if let Some((plugin_id, queries)) = queries_changed(data) {
                    broadcast(|subscriber| {
                        (subscriber.plugin_id == plugin_id)
                            .then(|| QueryEvent::Changed(queries.clone()))
                    });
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

fn queries_changed(data: &str) -> Option<(String, Vec<String>)> {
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
    (event.kind == QUERIES_CHANGED).then_some((event.plugin_id, event.queries))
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
}

impl PushedQueries {
    fn new(pushed: Vec<bool>) -> Self {
        Self { pushed }
    }

    fn is_pushed(&self, index: usize) -> bool {
        self.pushed.get(index).copied().unwrap_or(false)
    }

    fn mark_due(&self, event: &QueryEvent, queries: &[String], due: &mut [Instant], now: Instant) {
        for (index, (query, slot)) in queries.iter().zip(due.iter_mut()).enumerate() {
            let named = match event {
                QueryEvent::Opened => true,
                QueryEvent::Changed(names) => names.iter().any(|name| name == query),
            };
            if named && self.is_pushed(index) {
                *slot = now;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_queries_changed_event_is_read_as_one() {
        let cases = [
            (
                r#"{"type":"queries_changed","plugin_id":"plugin-sound","queries":["volume"]}"#,
                Some(("plugin-sound".to_string(), vec!["volume".to_string()])),
            ),
            (
                r#"{"type":"status_changed","plugin_id":"plugin-sound","status":{}}"#,
                None,
            ),
            ("not json", None),
        ];
        for (data, expected) in cases {
            assert_eq!(queries_changed(data), expected, "{data}");
        }
    }

    #[test]
    fn a_push_makes_only_the_named_pushed_queries_due() {
        let queries = ["volume", "outputs", "mute_status"].map(String::from);
        let pushed = PushedQueries::new(vec![true, false, true]);
        let now = Instant::now();
        let later = now + Duration::from_secs(60);

        let mut due = [later; 3];
        pushed.mark_due(
            &QueryEvent::Changed(vec!["volume".into(), "outputs".into()]),
            &queries,
            &mut due,
            now,
        );
        assert_eq!(due, [now, later, later]);

        let mut due = [later; 3];
        pushed.mark_due(&QueryEvent::Opened, &queries, &mut due, now);
        assert_eq!(due, [now, later, now]);
    }
}
