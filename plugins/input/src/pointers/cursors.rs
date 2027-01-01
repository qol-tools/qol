use std::collections::BTreeMap;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, ensure, Context, Result};
use qol_runtime::protocol::NotificationLevel;
use qol_sync::Mutex;
use serde::Serialize;

use super::{platform, Device, Dot, Inventory, Mouse};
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
    dot_color: String,
    dot_size: u16,
    can_lead: bool,
}

pub(crate) fn switches(config: Config) -> Switches {
    answer(config, platform::inventory())
}

fn answer(config: Config, inventory: Result<Inventory>) -> Switches {
    if let Err(error) = inventory {
        let reason = format!("{error:#}");
        return Switches {
            on: None,
            focus: None,
            unavailable: BTreeMap::from([("on", reason.clone()), ("focus", reason)]),
        };
    }
    Switches {
        on: Some(config.cursor_per_mouse),
        focus: Some(config.cursor_clicks_focus),
        unavailable: BTreeMap::new(),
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
    choice: Config,
    known: Vec<Known>,
    failed: Option<(Vec<Mouse>, String)>,
}

impl Fleet {
    fn choose(&mut self, config: Config) {
        let stays_on = self.choice.cursor_per_mouse && config.cursor_per_mouse;
        if !stays_on || self.choice.cursor_dots == config.cursor_dots {
            self.failed = None;
        }
        self.choice = config;
        self.forget_unplugged();
    }

    fn forget_unplugged(&mut self) {
        if !self.choice.cursor_per_mouse {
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
        self.forget_unplugged();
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
        let chosen = &self.choice.cursor_main_mouse;
        let present = || (0..self.known.len()).filter(|&place| self.known[place].present);
        present()
            .find(|&place| self.key(place) == *chosen)
            .or_else(|| present().next())
    }

    fn order(&self) -> Vec<usize> {
        let main = self.main();
        let others =
            (0..self.known.len()).filter(|&place| self.known[place].present && Some(place) != main);
        main.into_iter().chain(others).collect()
    }

    fn assigned(&self) -> Option<Vec<Mouse>> {
        if !self.choice.cursor_per_mouse {
            return None;
        }
        let focus = self.choice.cursor_clicks_focus;
        let added = self.order().into_iter().skip(1);
        let mice: Vec<_> = added
            .map(|place| Mouse {
                id: self.known[place].id,
                focus,
            })
            .collect();
        (!mice.is_empty()).then_some(mice)
    }

    fn dot(&self, place: usize, cursor: usize) -> Dot {
        let usual = Dot::of_cursor(cursor);
        let Some(chosen) = self.choice.cursor_dots.get(&self.key(place)) else {
            return usual;
        };
        let color = chosen.color.as_deref().and_then(qol_color::parse_hex_color);
        Dot {
            color: color.map_or(usual.color, |(red, green, blue)| {
                qol_color::rgb24(red, green, blue)
            }),
            size: chosen.size.map_or(usual.size, |size| {
                size.clamp(*Dot::SIZES.start(), *Dot::SIZES.end())
            }),
        }
    }

    fn dots(&self) -> Vec<Dot> {
        let order = self.order().into_iter().enumerate();
        order
            .map(|(cursor, place)| self.dot(place, cursor))
            .collect()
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
        let order = self.order();
        self.known
            .iter()
            .enumerate()
            .map(|(place, mouse)| {
                let cursor = order.iter().position(|&ordered| ordered == place);
                let dot = self.dot(place, cursor.unwrap_or(place));
                Row {
                    id: self.key(place),
                    name: mouse.name.clone(),
                    detail: self.detail(cursor),
                    dot_color: format!("#{:06x}", dot.color),
                    dot_size: dot.size,
                    can_lead: cursor.is_some_and(|cursor| cursor > 0),
                }
            })
            .collect()
    }

    fn detail(&self, cursor: Option<usize>) -> String {
        let Some(cursor) = cursor else {
            return "Unplugged. Its cursor comes back when you plug it in.".to_owned();
        };
        if !self.choice.cursor_per_mouse {
            let waits = match cursor {
                0 => "Gets the main cursor when this setting is on",
                _ => "Gets its own cursor when this setting is on",
            };
            return waits.to_owned();
        }
        match (&self.failed, cursor) {
            (_, 0) => "Main cursor, your typing follows it".to_owned(),
            (Some((_, error)), _) => format!("Shares the main cursor: {error}"),
            (None, _) => "Own cursor".to_owned(),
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
    dots: Vec<Dot>,
    since: Instant,
    remote: platform::Remote,
    thread: JoinHandle<Result<()>>,
}

impl Running {
    fn start(
        number: u32,
        mice: Vec<Mouse>,
        dots: Vec<Dot>,
        messages: &Sender<Message>,
    ) -> Result<Self> {
        let (ready, started) = mpsc::channel();
        let (messages, selected, drawn) = (messages.clone(), mice.clone(), dots.clone());
        let thread = std::thread::Builder::new()
            .name("qol-cursors-run".into())
            .spawn(move || {
                let result = platform::run_until(&selected, &drawn, |remote| {
                    ready
                        .send(remote)
                        .map_err(|_| anyhow!("the cursors are no longer wanted"))
                });
                drop(messages.send(Message::Ended(number)));
                result
            })?;
        match started.recv() {
            Ok(remote) => Ok(Self {
                number,
                mice,
                dots,
                since: Instant::now(),
                remote,
                thread,
            }),
            Err(_) => {
                finish(thread)?;
                bail!("the cursors stopped before they started")
            }
        }
    }

    fn paint(&mut self, dots: Vec<Dot>) {
        for (cursor, (dot, drawn)) in dots.iter().zip(&self.dots).enumerate() {
            if dot != drawn {
                self.remote.paint(cursor, *dot);
            }
        }
        self.dots = dots;
    }

    fn stop(self) {
        self.remote.stop();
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
        ensure!(
            rows.iter().any(|row| row.id == id),
            "no mouse called `{id}` has moved since Input started"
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
                fleet.choose(config);
                if !watched {
                    watched = watch(sender.clone());
                }
            }
            Message::Plugged(mice) => fleet.plugged(mice),
            Message::Unwatched(error) => {
                watched = false;
                if fleet.choice.cursor_per_mouse {
                    tell(&error);
                }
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
        *rows.lock() = fleet.rows();
        let wanted = fleet.wanted();
        if running.as_ref().map(|run| &run.mice) != wanted.as_ref() {
            if let Some(run) = running.take() {
                run.stop();
            }
            if let Some(mice) = wanted {
                runs += 1;
                match Running::start(runs, mice.clone(), fleet.dots(), sender) {
                    Ok(run) => running = Some(run),
                    Err(error) => {
                        let error = format!("{error:#}");
                        tell(&error);
                        fleet.failed = Some((mice, error));
                    }
                }
            }
        }
        if let Some(run) = &mut running {
            run.paint(fleet.dots());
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
    use crate::config::DotChoice;

    const ON: Config = Config {
        cursor_per_mouse: true,
        cursor_clicks_focus: true,
        cursor_main_mouse: String::new(),
        cursor_dots: BTreeMap::new(),
    };
    const OFF: Config = Config {
        cursor_per_mouse: false,
        cursor_clicks_focus: true,
        cursor_main_mouse: String::new(),
        cursor_dots: BTreeMap::new(),
    };

    fn mice(found: &[(u16, &str)]) -> Vec<Device> {
        let device = |&(id, name): &(u16, &str)| Device {
            id,
            name: name.into(),
            pointer: 2,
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
        assert!(shown[2].detail.starts_with("Main cursor"));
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
        assert!(shown[0].starts_with("Main cursor"));
        assert_eq!(shown[1], "Own cursor");
        fleet.failed = Some((fleet.assigned().unwrap(), "taken".into()));
        assert_eq!(details(&fleet)[1], "Shares the main cursor: taken");
        fleet.plugged(mice(&[(10, "A")]));
        assert!(details(&fleet)[1].starts_with("Unplugged."));
        fleet.choose(OFF);
        let shown = details(&fleet);
        assert_eq!(shown.len(), 1, "an unplugged mouse waits for no cursor");
        assert!(shown[0].starts_with("Gets the main cursor"));
    }

    #[test]
    fn a_mouse_is_set_up_before_its_cursor_is_turned_on() {
        let mut fleet = Fleet::default();
        fleet.choose(Config {
            cursor_per_mouse: false,
            cursor_main_mouse: "B".into(),
            ..painted("A", Some("#ffffff"), Some(20))
        });
        fleet.plugged(mice(&[(10, "A"), (16, "B")]));
        assert_eq!(fleet.wanted(), None);
        let shown = fleet.rows();
        assert_eq!((&*shown[0].dot_color, shown[0].dot_size), ("#ffffff", 20));
        assert_eq!((shown[0].can_lead, shown[1].can_lead), (true, false));
        fleet.choose(Config {
            cursor_main_mouse: "B".into(),
            ..painted("A", Some("#ffffff"), Some(20))
        });
        assert_eq!(ids(fleet.wanted()), [10]);
    }

    fn painted(name: &str, color: Option<&str>, size: Option<u16>) -> Config {
        let color = color.map(str::to_owned);
        Config {
            cursor_dots: BTreeMap::from([(name.to_owned(), DotChoice { color, size })]),
            ..ON
        }
    }

    #[test]
    fn a_dot_keeps_what_the_user_chose_for_its_mouse() {
        let mut fleet = fleet(&[(10, "A"), (16, "B")]);
        let usual = [Dot::of_cursor(0), Dot::of_cursor(1)];
        assert_eq!(fleet.dots(), usual);
        let (white, big) = (0xffffff, 20);
        for (color, size, expected) in [
            (
                Some("#ffffff"),
                None,
                Dot {
                    color: white,
                    ..usual[1]
                },
            ),
            (
                None,
                Some(big),
                Dot {
                    size: big,
                    ..usual[1]
                },
            ),
            (
                Some("#ffffff"),
                Some(big),
                Dot {
                    color: white,
                    size: big,
                },
            ),
            (
                Some("blue-ish"),
                Some(0),
                Dot {
                    size: 8,
                    ..usual[1]
                },
            ),
        ] {
            fleet.choose(painted("B", color, size));
            assert_eq!(fleet.dots(), [usual[0], expected], "{color:?} {size:?}");
        }
        fleet.choose(Config {
            cursor_main_mouse: "B".into(),
            ..painted("B", Some("#ffffff"), None)
        });
        assert_eq!(fleet.dots()[0].color, white, "the color follows the mouse");
        let shown = fleet.rows();
        assert_eq!((&*shown[1].dot_color, shown[1].dot_size), ("#ffffff", 12));
    }

    #[test]
    fn a_new_dot_restarts_no_cursor_and_retries_no_failure() {
        let mut fleet = fleet(&[(10, "A"), (16, "B")]);
        let wanted = fleet.wanted();
        fleet.choose(painted("B", Some("#ffffff"), None));
        assert_eq!(fleet.wanted(), wanted);
        fleet.failed = wanted.map(|mice| (mice, "taken".into()));
        fleet.choose(painted("B", Some("#000000"), None));
        assert_eq!(fleet.wanted(), None);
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
            ("two mice", OFF, found(2), Some(false), Some(true), vec![]),
            ("one mouse", OFF, found(1), Some(false), Some(true), vec![]),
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
