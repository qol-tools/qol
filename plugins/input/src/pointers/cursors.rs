use std::collections::BTreeMap;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, ensure, Context, Result};
use qol_runtime::protocol::NotificationLevel;
use qol_sync::Mutex;
use serde::Serialize;

use super::{platform, Device, Inventory, Mouse};
use crate::config::Config;

const SETTLED: Duration = Duration::from_secs(10);

#[derive(Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Switches {
    on: Option<bool>,
    focus: Option<bool>,
    unavailable: BTreeMap<&'static str, String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Row {
    id: String,
    name: String,
    detail: String,
    can_lead: bool,
}

pub(crate) fn switches(config: Config) -> Switches {
    answer(config, platform::inventory())
}

fn answer(config: Config, inventory: Result<Inventory>) -> Switches {
    let mice = inventory.map(|found| found.devices.iter().filter(|mouse| mouse.moved).count());
    let refused = match mice {
        Err(error) => {
            let reason = format!("{error:#}");
            Some((reason.clone(), reason))
        }
        Ok(mice) if !config.cursor_per_mouse => {
            let focus = "Turn on a cursor for each mouse first.".to_owned();
            if mice >= 2 {
                return Switches {
                    on: Some(false),
                    focus: None,
                    unavailable: BTreeMap::from([("focus", focus)]),
                };
            }
            Some((
                "Plug in or move a second mouse to use this.".to_owned(),
                focus,
            ))
        }
        Ok(_) => None,
    };
    match refused {
        Some((on, focus)) => Switches {
            on: None,
            focus: None,
            unavailable: BTreeMap::from([("on", on), ("focus", focus)]),
        },
        None => Switches {
            on: Some(true),
            focus: Some(config.cursor_clicks_focus),
            unavailable: BTreeMap::new(),
        },
    }
}

#[derive(Debug)]
struct Known {
    id: u16,
    name: String,
    present: bool,
}

#[derive(Default)]
struct Fleet {
    choice: Option<Config>,
    known: Vec<Known>,
    failed: Option<(Vec<Mouse>, String)>,
}

impl Fleet {
    fn choose(&mut self, config: Config) {
        let on = config.cursor_per_mouse;
        self.choice = on.then_some(config);
        self.failed = None;
        if !on {
            self.known.retain(|mouse| mouse.present);
        }
    }

    fn plugged(&mut self, mut mice: Vec<Device>) {
        for known in &mut self.known {
            known.present = take(&mut mice, |mouse| {
                mouse.id == known.id && mouse.name == known.name
            })
            .is_some();
        }
        for known in self.known.iter_mut().filter(|known| !known.present) {
            if let Some(mouse) = take(&mut mice, |mouse| mouse.name == known.name) {
                known.id = mouse.id;
                known.present = true;
            }
        }
        for mouse in mice {
            let place = self.known.iter().position(|known| known.id > mouse.id);
            let known = Known {
                id: mouse.id,
                name: mouse.name,
                present: true,
            };
            self.known.insert(place.unwrap_or(self.known.len()), known);
        }
    }

    fn key(&self, place: usize) -> String {
        let name = &self.known[place].name;
        let twins = self.known[..place].iter();
        match twins.filter(|mouse| mouse.name == *name).count() {
            0 => name.clone(),
            before => format!("{name} ({})", before + 1),
        }
    }

    fn main(&self) -> Option<usize> {
        let chosen = &self.choice.as_ref()?.cursor_main_mouse;
        let present = || (0..self.known.len()).filter(|&place| self.known[place].present);
        present()
            .find(|&place| self.key(place) == *chosen)
            .or_else(|| present().next())
    }

    fn assigned(&self) -> Option<Vec<Mouse>> {
        let focus = self.choice.as_ref()?.cursor_clicks_focus;
        let main = self.main();
        let others = self.known.iter().enumerate();
        let mice: Vec<_> = others
            .filter(|&(place, mouse)| mouse.present && Some(place) != main)
            .map(|(_, mouse)| Mouse {
                id: mouse.id,
                focus,
            })
            .collect();
        (!mice.is_empty()).then_some(mice)
    }

    fn wanted(&mut self) -> Option<Vec<Mouse>> {
        let assigned = self.assigned();
        let failed = self
            .failed
            .take_if(|(mice, _)| Some(&*mice) != assigned.as_ref());
        drop(failed);
        assigned.filter(|_| self.failed.is_none())
    }

    fn rows(&self) -> Vec<Row> {
        if self.choice.is_none() {
            return Vec::new();
        }
        let split = self.assigned().is_some();
        let main = self.main();
        let mut added = 1..;
        self.known
            .iter()
            .enumerate()
            .map(|(place, mouse)| {
                let cursor = if Some(place) == main {
                    Some(0)
                } else {
                    mouse.present.then(|| added.next()).flatten()
                };
                Row {
                    id: self.key(place),
                    name: mouse.name.clone(),
                    detail: self.detail(cursor, split),
                    can_lead: cursor.is_some_and(|cursor| cursor > 0),
                }
            })
            .collect()
    }

    fn detail(&self, cursor: Option<usize>, split: bool) -> String {
        let Some(cursor) = cursor else {
            return "Unplugged. Its cursor comes back when you plug it in.".to_owned();
        };
        let dot = platform::color_name(cursor);
        match (&self.failed, cursor) {
            (None, 0) if split => format!("Moves the main cursor, marked with a {dot} dot."),
            (_, 0) => "Moves the main cursor.".to_owned(),
            (Some((_, error)), _) => format!("Shares the main cursor: {error}"),
            (None, _) => format!("Moves its own cursor, marked with a {dot} dot."),
        }
    }
}

fn take(mice: &mut Vec<Device>, wanted: impl Fn(&Device) -> bool) -> Option<Device> {
    let place = mice.iter().position(wanted)?;
    Some(mice.remove(place))
}

enum Message {
    Choose(Config),
    Plugged(Vec<Device>),
    Unwatched(String),
    Ended(u32),
    Stop,
}

struct Running {
    number: u32,
    mice: Vec<Mouse>,
    since: Instant,
    stopper: platform::Stopper,
    thread: JoinHandle<Result<()>>,
}

impl Running {
    fn start(number: u32, mice: Vec<Mouse>, messages: &Sender<Message>) -> Result<Self> {
        let (ready, started) = mpsc::channel();
        let (messages, selected) = (messages.clone(), mice.clone());
        let thread = std::thread::Builder::new()
            .name("qol-cursors-run".into())
            .spawn(move || {
                let result = platform::run_until(&selected, |stopper| {
                    ready
                        .send(stopper)
                        .map_err(|_| anyhow!("the cursors are no longer wanted"))
                });
                drop(messages.send(Message::Ended(number)));
                result
            })?;
        match started.recv() {
            Ok(stopper) => Ok(Self {
                number,
                mice,
                since: Instant::now(),
                stopper,
                thread,
            }),
            Err(_) => {
                finish(thread)?;
                bail!("the cursors stopped before they started")
            }
        }
    }

    fn stop(self) {
        self.stopper.stop();
        if let Err(error) = finish(self.thread) {
            log::warn!("the cursors did not stop cleanly: {error:#}");
        }
    }
}

fn finish(thread: JoinHandle<Result<()>>) -> Result<()> {
    thread.join().map_err(|_| anyhow!("the cursors crashed"))?
}

pub(crate) struct Cursors {
    messages: Sender<Message>,
    rows: Arc<Mutex<Vec<Row>>>,
    supervisor: Mutex<Option<JoinHandle<()>>>,
}

impl Cursors {
    pub(crate) fn new() -> Self {
        let (messages, inbox) = mpsc::channel();
        let rows = Arc::new(Mutex::new(Vec::new()));
        let (sender, shown) = (messages.clone(), rows.clone());
        let supervisor = std::thread::Builder::new()
            .name("qol-cursors".into())
            .spawn(move || supervise(&inbox, &sender, &shown))
            .map_err(|error| log::error!("cursors cannot be supervised: {error}"))
            .ok();
        Self {
            messages,
            rows,
            supervisor: Mutex::new(supervisor),
        }
    }

    pub(crate) fn choose(&self, config: Config) -> Result<()> {
        self.messages
            .send(Message::Choose(config))
            .map_err(|_| anyhow!("the cursors stopped, restart Input"))
    }

    pub(crate) fn rows(&self) -> Vec<Row> {
        self.rows.lock().clone()
    }

    pub(crate) fn check_known(&self, id: &str) -> Result<()> {
        let rows = self.rows();
        ensure!(!rows.is_empty(), "turn on a cursor for each mouse first");
        ensure!(
            rows.iter().any(|row| row.id == id),
            "no mouse is called `{id}`"
        );
        Ok(())
    }

    pub(crate) fn stop(&self) {
        let supervisor = self.supervisor.lock().take();
        let Some(supervisor) = supervisor else {
            return;
        };
        if self.messages.send(Message::Stop).is_err() || supervisor.join().is_err() {
            log::warn!("the cursors were not restored, the next start recovers them");
        }
    }
}

fn supervise(inbox: &Receiver<Message>, sender: &Sender<Message>, rows: &Mutex<Vec<Row>>) {
    let mut fleet = Fleet::default();
    let mut running: Option<Running> = None;
    let mut watched = false;
    let mut runs = 0;
    for message in inbox {
        match message {
            Message::Choose(config) => {
                let on = config.cursor_per_mouse;
                fleet.choose(config);
                if on && !watched {
                    watched = watch(sender.clone());
                }
            }
            Message::Plugged(mice) => fleet.plugged(mice),
            Message::Unwatched(error) => {
                watched = false;
                tell(&error);
            }
            Message::Ended(number) => {
                if let Some(ended) = running.take_if(|run| run.number == number) {
                    let settled = ended.since.elapsed() >= SETTLED;
                    if let Err(error) = finish(ended.thread) {
                        let error = format!("{error:#}");
                        log::warn!("the cursors ended: {error}");
                        if !settled {
                            if plugged_in(&ended.mice) {
                                tell(&error);
                            }
                            fleet.failed = Some((ended.mice, error));
                        }
                    }
                }
            }
            Message::Stop => break,
        }
        let wanted = fleet.wanted();
        if running.as_ref().map(|run| &run.mice) != wanted.as_ref() {
            if let Some(run) = running.take() {
                run.stop();
            }
            if let Some(mice) = wanted {
                runs += 1;
                match Running::start(runs, mice.clone(), sender) {
                    Ok(run) => running = Some(run),
                    Err(error) => {
                        let error = format!("{error:#}");
                        tell(&error);
                        fleet.failed = Some((mice, error));
                    }
                }
            }
        }
        *rows.lock() = fleet.rows();
    }
    if let Some(run) = running {
        run.stop();
    }
}

fn plugged_in(mice: &[Mouse]) -> bool {
    platform::inventory().is_ok_and(|found| {
        mice.iter()
            .all(|mouse| found.devices.iter().any(|device| device.id == mouse.id))
    })
}

fn watch(messages: Sender<Message>) -> bool {
    let watching = std::thread::Builder::new()
        .name("qol-cursors-mice".into())
        .spawn(move || {
            let told = messages.clone();
            let result = platform::watch(move |mice| drop(told.send(Message::Plugged(mice))));
            if let Err(error) = result.context("the mice cannot be followed") {
                drop(messages.send(Message::Unwatched(format!("{error:#}"))));
            }
        });
    if let Err(error) = &watching {
        log::warn!("the mice cannot be followed: {error}");
    }
    watching.is_ok()
}

fn tell(error: &str) {
    log::warn!("your mice share one cursor: {error}");
    qol_runtime::PlatformStateClient::from_env().send_notification(
        "Your mice share one cursor",
        error,
        NotificationLevel::Warn,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    const ON: Config = Config {
        cursor_per_mouse: true,
        cursor_clicks_focus: true,
        cursor_main_mouse: String::new(),
    };
    const OFF: Config = Config {
        cursor_per_mouse: false,
        cursor_clicks_focus: true,
        cursor_main_mouse: String::new(),
    };

    fn mice(found: &[(u16, &str)]) -> Vec<Device> {
        let device = |&(id, name): &(u16, &str)| Device {
            id,
            name: name.into(),
            pointer: 2,
            moved: true,
        };
        found.iter().map(device).collect()
    }

    fn fleet(found: &[(u16, &str)]) -> Fleet {
        let mut fleet = Fleet::default();
        fleet.choose(ON);
        fleet.plugged(mice(found));
        fleet
    }

    fn ids(assigned: Option<Vec<Mouse>>) -> Vec<u16> {
        let mice = assigned.unwrap_or_default();
        mice.into_iter().map(|mouse| mouse.id).collect()
    }

    #[test]
    fn every_mouse_after_the_first_gets_its_own_cursor() {
        for (found, expected) in [
            (vec![], vec![]),
            (vec![(10, "A")], vec![]),
            (vec![(10, "A"), (16, "B")], vec![16]),
            (vec![(16, "B"), (10, "A"), (12, "C")], vec![12, 16]),
        ] {
            assert_eq!(ids(fleet(&found).wanted()), expected, "case: {found:?}");
        }
    }

    #[test]
    fn a_mouse_keeps_its_cursor_when_it_comes_back_with_another_id() {
        let mut fleet = fleet(&[(10, "A"), (16, "B"), (18, "C")]);
        fleet.plugged(mice(&[(16, "B"), (18, "C")]));
        assert_eq!(ids(fleet.wanted()), [18], "B stands in for A");
        fleet.plugged(mice(&[(16, "B"), (18, "C"), (22, "A")]));
        assert_eq!(ids(fleet.wanted()), [16, 18], "A moves the main cursor");
    }

    #[test]
    fn two_mice_of_one_model_stay_two_mice() {
        let mut fleet = fleet(&[(10, "A"), (16, "A")]);
        assert_eq!(ids(fleet.wanted()), [16]);
        fleet.plugged(mice(&[(16, "A")]));
        assert!(ids(fleet.wanted()).is_empty());
        assert_eq!(fleet.rows().len(), 2);
    }

    #[test]
    fn the_chosen_mouse_keeps_the_main_cursor() {
        let led_by = |name: &str, found: &[(u16, &str)]| {
            let mut fleet = Fleet::default();
            fleet.choose(Config {
                cursor_main_mouse: name.into(),
                ..ON
            });
            fleet.plugged(mice(found));
            fleet
        };
        let found = [(10, "A"), (16, "B"), (18, "B")];
        for (chosen, expected) in [
            ("", [16, 18]),
            ("A", [16, 18]),
            ("B", [10, 18]),
            ("B (2)", [10, 16]),
            ("gone", [16, 18]),
        ] {
            let mut fleet = led_by(chosen, &found);
            assert_eq!(ids(fleet.wanted()), expected, "case: {chosen}");
        }
        let mut fleet = led_by("B (2)", &found);
        let shown = fleet.rows();
        let told: Vec<_> = shown.iter().map(|row| (&*row.id, row.can_lead)).collect();
        assert_eq!(told, [("A", true), ("B", true), ("B (2)", false)]);
        assert!(shown[2].detail.starts_with("Moves the main cursor, marked"));
        fleet.plugged(mice(&found[..2]));
        assert_eq!(ids(fleet.wanted()), [16], "A stands in for the chosen one");
        fleet.plugged(mice(&[(10, "A"), (16, "B"), (22, "B")]));
        assert_eq!(ids(fleet.wanted()), [10, 16], "it leads again");
    }

    #[test]
    fn a_failure_waits_for_a_new_choice_or_other_mice() {
        let failed = || {
            let mut fleet = fleet(&[(10, "A"), (16, "B")]);
            let wanted = fleet.wanted().unwrap();
            fleet.failed = Some((wanted, "taken".into()));
            assert_eq!(fleet.wanted(), None);
            fleet
        };
        let mut chosen = failed();
        chosen.choose(ON);
        assert_eq!(ids(chosen.wanted()), [16]);
        let mut plugged = failed();
        plugged.plugged(mice(&[(10, "A"), (16, "B"), (18, "C")]));
        assert_eq!(ids(plugged.wanted()), [16, 18]);
    }

    #[test]
    fn the_rows_say_which_mouse_moves_which_cursor() {
        let details = |fleet: &Fleet| -> Vec<String> {
            fleet.rows().into_iter().map(|row| row.detail).collect()
        };
        let mut fleet = fleet(&[(10, "A"), (16, "B")]);
        let shown = details(&fleet);
        assert!(shown[0].starts_with("Moves the main cursor, marked"));
        assert!(shown[1].starts_with("Moves its own cursor, marked"));
        fleet.failed = Some((fleet.assigned().unwrap(), "taken".into()));
        assert_eq!(
            details(&fleet),
            ["Moves the main cursor.", "Shares the main cursor: taken"]
        );
        fleet.plugged(mice(&[(10, "A")]));
        assert!(details(&fleet)[1].starts_with("Unplugged."));
        fleet.choose(OFF);
        assert!(fleet.rows().is_empty());
    }

    #[test]
    fn the_switches_say_why_they_cannot_be_used() {
        let found = |count: u16| {
            Ok(Inventory {
                backend: "test",
                devices: (0..count).flat_map(|id| mice(&[(id, "A")])).collect(),
            })
        };
        let cases = [
            ("two mice", OFF, found(2), Some(false), None, vec!["focus"]),
            ("one mouse", OFF, found(1), None, None, vec!["focus", "on"]),
            ("on", ON, found(2), Some(true), Some(true), vec![]),
            (
                "on with one mouse",
                ON,
                found(1),
                Some(true),
                Some(true),
                vec![],
            ),
            (
                "no X11",
                ON,
                Err(anyhow!("no")),
                None,
                None,
                vec!["focus", "on"],
            ),
        ];
        for (case, config, inventory, on, focus, dimmed) in cases {
            let shown = answer(config, inventory);
            assert_eq!((shown.on, shown.focus), (on, focus), "case: {case}");
            let reasons: Vec<_> = shown.unavailable.into_keys().collect();
            assert_eq!(reasons, dimmed, "case: {case}");
        }
    }
}
