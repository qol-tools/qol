use std::collections::BTreeSet;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use qol_audio::devices::Direction;
use qol_audio::watch::{Change, Watch};
use qol_runtime::PlatformStateClient;

const SETTLE: Duration = Duration::from_millis(20);

pub(crate) fn start() -> Option<Watch> {
    let (changes, received) = mpsc::channel();
    let watch = match qol_audio::watch::watch(move |change| {
        let _ = changes.send(change);
    }) {
        Ok(Some(watch)) => watch,
        Ok(None) => return None,
        Err(error) => {
            log::warn!("sound: cannot watch for volume and device changes: {error}");
            return None;
        }
    };
    let pusher = std::thread::Builder::new()
        .name("sound-push".into())
        .spawn(move || push(&received));
    if let Err(error) = pusher {
        log::warn!("sound: cannot start the change pusher: {error}");
        return None;
    }
    Some(watch)
}

fn push(received: &Receiver<Change>) {
    let client = PlatformStateClient::from_env();
    let mut refused = false;
    while let Ok(first) = received.recv() {
        let queries = settled(first, received);
        let accepted = client.send_queries_changed(&queries);
        if !accepted && !refused {
            log::warn!("sound: the tray did not take the changed queries {queries:?}");
        }
        refused = !accepted;
    }
}

fn settled(first: Change, received: &Receiver<Change>) -> Vec<String> {
    let mut queries = BTreeSet::new();
    queries.extend(queries_for(first));
    let until = Instant::now() + SETTLE;
    while let Ok(change) = received.recv_timeout(until.saturating_duration_since(Instant::now())) {
        queries.extend(queries_for(change));
    }
    queries.into_iter().map(str::to_owned).collect()
}

fn queries_for(change: Change) -> &'static [&'static str] {
    match change {
        Change::Volume(Direction::Output) => &["volume"],
        Change::Volume(Direction::Input) => &["input_volume"],
        Change::Mute(_) => &["mute_status"],
        Change::DefaultDevice(Direction::Output) => {
            &["outputs", "output_status", "volume", "mute_status"]
        }
        Change::DefaultDevice(Direction::Input) => {
            &["inputs", "input_status", "input_volume", "mute_status"]
        }
        Change::Devices => &["outputs", "inputs", "output_status", "input_status"],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pushes_name_declared_queries_and_cover_every_query_pushed_on_macos() {
        let spec =
            qol_config::contract::parse_runtime_spec_str(include_str!("../../qol-runtime.toml"))
                .expect("the runtime contract parses");
        let changes = [
            Change::Volume(Direction::Output),
            Change::Volume(Direction::Input),
            Change::Mute(Direction::Output),
            Change::Mute(Direction::Input),
            Change::DefaultDevice(Direction::Output),
            Change::DefaultDevice(Direction::Input),
            Change::Devices,
        ];
        let pushed = changes
            .into_iter()
            .flat_map(queries_for)
            .copied()
            .collect::<BTreeSet<_>>();
        for query in &pushed {
            assert!(spec.queries.contains_key(*query), "{query} is not declared");
        }
        for (name, query) in &spec.queries {
            if query.pushed_on.contains(&qol_platform::Os::Macos) {
                assert!(pushed.contains(name.as_str()), "{name} is never pushed");
            }
        }
    }

    #[test]
    fn changes_that_arrive_together_push_each_query_once() {
        let (changes, received) = mpsc::channel();
        for change in [
            Change::Volume(Direction::Output),
            Change::Volume(Direction::Output),
            Change::Mute(Direction::Input),
        ] {
            changes.send(change).unwrap();
        }
        let first = received.recv().unwrap();
        assert_eq!(settled(first, &received), ["mute_status", "volume"]);
    }
}
