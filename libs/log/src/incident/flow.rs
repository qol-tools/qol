use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use qol_sync::{Condvar, Mutex};

const SUSPEND_SLACK: Duration = Duration::from_secs(2);
const REACHED_KEPT: usize = 32;

pub type Heal = Arc<dyn Fn(&Miss) + Send + Sync>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Miss {
    pub flow: &'static str,
    pub step: &'static str,
    pub budget: Duration,
    pub reached: Vec<(&'static str, Duration)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Flow {
    name: &'static str,
    id: u64,
}

struct Expectation {
    step: &'static str,
    budget: Duration,
    deadline: Instant,
}

struct Open {
    name: &'static str,
    id: u64,
    started: Instant,
    heal: Option<Heal>,
    expected: Vec<Expectation>,
    reached: Vec<(&'static str, Duration)>,
}

#[derive(Default)]
struct Board {
    flows: Vec<Open>,
    next_id: u64,
    watching: bool,
}

impl Board {
    fn open(&mut self, name: &'static str, heal: Option<Heal>, now: Instant) -> Flow {
        self.flows.retain(|open| open.name != name);
        self.next_id += 1;
        let id = self.next_id;
        self.flows.push(Open {
            name,
            id,
            started: now,
            heal,
            expected: Vec::new(),
            reached: Vec::new(),
        });
        Flow { name, id }
    }

    fn by_id(&mut self, id: u64) -> Option<&mut Open> {
        self.flows.iter_mut().find(|open| open.id == id)
    }

    fn by_name(&mut self, name: &str) -> Option<&mut Open> {
        self.flows.iter_mut().find(|open| open.name == name)
    }

    fn earliest(&self) -> Option<Instant> {
        self.flows
            .iter()
            .flat_map(|open| open.expected.iter().map(|expected| expected.deadline))
            .min()
    }

    fn postpone(&mut self, by: Duration) {
        for open in &mut self.flows {
            for expected in &mut open.expected {
                expected.deadline += by;
            }
        }
    }

    fn take_missed(&mut self, now: Instant) -> Vec<(Miss, Option<Heal>)> {
        let mut missed = Vec::new();
        for open in &mut self.flows {
            let mut index = 0;
            while index < open.expected.len() {
                if open.expected[index].deadline > now {
                    index += 1;
                    continue;
                }
                let expected = open.expected.remove(index);
                missed.push((
                    Miss {
                        flow: open.name,
                        step: expected.step,
                        budget: expected.budget,
                        reached: open.reached.clone(),
                    },
                    open.heal.clone(),
                ));
            }
        }
        missed
    }
}

impl Open {
    fn has_reached(&self, step: &str) -> bool {
        self.reached.iter().any(|(reached, _)| *reached == step)
    }

    fn expect(&mut self, step: &'static str, budget: Duration, now: Instant) {
        if self.has_reached(step) {
            return;
        }
        self.expected.retain(|expected| expected.step != step);
        self.expected.push(Expectation {
            step,
            budget,
            deadline: now + budget,
        });
    }

    fn reach(&mut self, step: &'static str, now: Instant) {
        self.expected.retain(|expected| expected.step != step);
        if self.reached.len() < REACHED_KEPT && !self.has_reached(step) {
            self.reached
                .push((step, now.saturating_duration_since(self.started)));
        }
    }
}

fn board() -> &'static (Mutex<Board>, Condvar) {
    static BOARD: OnceLock<(Mutex<Board>, Condvar)> = OnceLock::new();
    BOARD.get_or_init(|| (Mutex::new(Board::default()), Condvar::new()))
}

pub fn start(name: &'static str) -> Flow {
    begin(name, None)
}

pub fn start_with_heal(name: &'static str, heal: impl Fn(&Miss) + Send + Sync + 'static) -> Flow {
    begin(name, Some(Arc::new(heal)))
}

fn begin(name: &'static str, heal: Option<Heal>) -> Flow {
    let (lock, _) = board();
    let mut board = lock.lock();
    let flow = board.open(name, heal, Instant::now());
    if !board.watching {
        board.watching = std::thread::Builder::new()
            .name("qol-incident-watch".into())
            .spawn(watch)
            .is_ok();
    }
    flow
}

pub fn reached(name: &str, step: &'static str) {
    let (lock, cvar) = board();
    if let Some(open) = lock.lock().by_name(name) {
        open.reach(step, Instant::now());
    }
    cvar.notify_all();
}

pub fn has_reached(name: &str, step: &'static str) -> bool {
    let (lock, _) = board();
    lock.lock()
        .by_name(name)
        .is_some_and(|open| open.has_reached(step))
}

pub fn wait_reached(name: &str, step: &'static str, timeout: Duration) -> bool {
    let (lock, cvar) = board();
    let deadline = Instant::now() + timeout;
    let mut board = lock.lock();
    loop {
        let done = board
            .by_name(name)
            .is_none_or(|open| open.has_reached(step));
        if done {
            return true;
        }
        let now = Instant::now();
        if now >= deadline {
            return false;
        }
        board = cvar.wait_timeout(board, deadline - now).0;
    }
}

impl Flow {
    pub fn expect(&self, step: &'static str, budget: Duration) {
        let (lock, cvar) = board();
        if let Some(open) = lock.lock().by_id(self.id) {
            open.expect(step, budget, Instant::now());
        }
        cvar.notify_all();
    }

    pub fn reached(&self, step: &'static str) {
        let (lock, cvar) = board();
        if let Some(open) = lock.lock().by_id(self.id) {
            open.reach(step, Instant::now());
        }
        cvar.notify_all();
    }

    pub fn cancel(&self) {
        let (lock, cvar) = board();
        lock.lock().flows.retain(|open| open.id != self.id);
        cvar.notify_all();
    }

    pub fn name(&self) -> &'static str {
        self.name
    }
}

fn watch() {
    let (lock, cvar) = board();
    let mut board = lock.lock();
    loop {
        let wake_at = board.earliest();
        board = match wake_at {
            Some(at) => {
                let wait = at.saturating_duration_since(Instant::now());
                cvar.wait_timeout(board, wait).0
            }
            None => cvar.wait(board),
        };
        let now = Instant::now();
        if let Some(at) = wake_at {
            let overslept = now.saturating_duration_since(at);
            if overslept > SUSPEND_SLACK {
                board.postpone(overslept);
                continue;
            }
        }
        let missed = board.take_missed(now);
        if missed.is_empty() {
            continue;
        }
        drop(board);
        for (miss, heal) in missed {
            report(&miss, heal);
        }
        board = lock.lock();
    }
}

fn report(miss: &Miss, heal: Option<Heal>) {
    let reached = if miss.reached.is_empty() {
        "nothing".to_string()
    } else {
        miss.reached
            .iter()
            .map(|(step, at)| format!("{step} at {} ms", at.as_millis()))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let what = format!(
        "{} step {} missed its {} ms budget",
        miss.flow,
        miss.step,
        miss.budget.as_millis()
    );
    write_and_heal(miss, what, vec![format!("reached: {reached}")], heal);
}

pub fn raise(
    flow: &'static str,
    step: &'static str,
    what: String,
    heal: impl Fn(&Miss) + Send + Sync + 'static,
) {
    let miss = Miss {
        flow,
        step,
        budget: Duration::ZERO,
        reached: Vec::new(),
    };
    write_and_heal(&miss, what, Vec::new(), Some(Arc::new(heal)));
}

fn write_and_heal(miss: &Miss, what: String, details: Vec<String>, heal: Option<Heal>) {
    let healed = super::report::write(super::report::Report {
        flow: miss.flow,
        step: miss.step,
        what,
        details,
        steps: super::recorder::snapshot(),
        wants_heal: heal.is_some(),
    });
    if let (Some(true), Some(heal)) = (healed, heal) {
        let miss = miss.clone();
        let _ = std::thread::Builder::new()
            .name("qol-incident-heal".into())
            .spawn(move || heal(&miss));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_step_reached_in_time_never_misses() {
        let mut board = Board::default();
        let start = Instant::now();
        let flow = board.open("screenshot", None, start);
        let open = board.by_id(flow.id).unwrap();
        open.expect("drawn", Duration::from_secs(1), start);
        open.reach("drawn", start + Duration::from_millis(200));
        assert!(board.take_missed(start + Duration::from_secs(5)).is_empty());
    }

    #[test]
    fn a_step_reached_before_it_is_expected_stays_reached() {
        let mut board = Board::default();
        let start = Instant::now();
        let flow = board.open("screenshot", None, start);
        let open = board.by_id(flow.id).unwrap();
        open.reach("drawn", start);
        open.expect("drawn", Duration::from_secs(1), start);
        assert!(board.take_missed(start + Duration::from_secs(5)).is_empty());
    }

    #[test]
    fn a_late_step_misses_once_with_what_was_reached() {
        let mut board = Board::default();
        let start = Instant::now();
        let flow = board.open("screenshot", None, start);
        let open = board.by_id(flow.id).unwrap();
        open.reach("selected", start + Duration::from_millis(300));
        open.expect("preview", Duration::from_secs(1), start);
        assert!(board
            .take_missed(start + Duration::from_millis(900))
            .is_empty());
        let missed = board.take_missed(start + Duration::from_secs(2));
        assert_eq!(missed.len(), 1);
        assert_eq!(missed[0].0.step, "preview");
        assert_eq!(
            missed[0].0.reached,
            vec![("selected", Duration::from_millis(300))]
        );
        assert!(board.take_missed(start + Duration::from_secs(9)).is_empty());
    }

    #[test]
    fn starting_a_flow_again_drops_the_previous_run() {
        let mut board = Board::default();
        let start = Instant::now();
        let first = board.open("screenshot", None, start);
        board
            .by_id(first.id)
            .unwrap()
            .expect("drawn", Duration::from_secs(1), start);
        let second = board.open("screenshot", None, start);
        assert!(board.by_id(first.id).is_none());
        assert_eq!(board.by_name("screenshot").unwrap().id, second.id);
        assert!(board.take_missed(start + Duration::from_secs(5)).is_empty());
    }

    #[test]
    fn expecting_a_step_again_moves_its_deadline() {
        let mut board = Board::default();
        let start = Instant::now();
        let flow = board.open("ui-thread", None, start);
        let open = board.by_id(flow.id).unwrap();
        open.expect("beat", Duration::from_secs(5), start);
        open.expect(
            "beat",
            Duration::from_secs(5),
            start + Duration::from_secs(4),
        );
        assert!(board.take_missed(start + Duration::from_secs(8)).is_empty());
        assert_eq!(board.take_missed(start + Duration::from_secs(10)).len(), 1);
    }

    #[test]
    fn a_suspend_postpones_every_deadline() {
        let mut board = Board::default();
        let start = Instant::now();
        let flow = board.open("screenshot", None, start);
        board
            .by_id(flow.id)
            .unwrap()
            .expect("drawn", Duration::from_secs(1), start);
        board.postpone(Duration::from_secs(60));
        assert!(board
            .take_missed(start + Duration::from_secs(30))
            .is_empty());
        assert_eq!(board.earliest(), Some(start + Duration::from_secs(61)));
    }
}
