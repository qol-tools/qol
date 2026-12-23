use crate::tray_step::{self, TrayStep};
use crate::{update_try, RestartsTray, State, Try};
use qol_sim::{explore, Explorable};
use std::path::PathBuf;

const NUMBER: u64 = 412;
const BUILDS: usize = 3;
const REBOOTS: u8 = 2;
const MAX_STATES: usize = 512;

const TRAY_BUILD: usize = 0;
const PLUGINS_BUILD: usize = 1;
const REBOOT: usize = 2;
const PICK: usize = 3;
const UPDATE: usize = 4;
const RESTART: usize = 5;
const KEEP: usize = 6;
const ACTORS: [&str; 7] = [
    "the pull request gets a build that carries qol-tray",
    "the pull request gets a plugins-only build",
    "the machine reboots",
    "the user picks the pull request in the list",
    "the user presses Update",
    "the user answers Restart",
    "the user keeps the installed version",
];

const REFUSED_A_RESTART: &str = "a try that may restart qol-tray was refused";
const RUNS_NOTHING: &str = "refused because the tray build runs, while the installed tray runs";
const CARRIES_NOTHING: &str = "refused because the build carries qol-tray, which it does not";
const ASKED_AGAIN: &str = "Update asked about a restart the tried build already made known";
const UNNAMED_BUILD: &str = "a tray build runs that the record does not name";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Runs {
    Installed,
    Build(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Probe {
    Process,
    Record,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Machine {
    probe: Probe,
    builds: Vec<bool>,
    tried: Option<usize>,
    tray_recorded: bool,
    runs: Runs,
    asked: bool,
    reboots: u8,
    fault: Option<&'static str>,
}

impl Machine {
    fn new(probe: Probe) -> Self {
        Self {
            probe,
            builds: Vec::new(),
            tried: None,
            tray_recorded: false,
            runs: Runs::Installed,
            asked: false,
            reboots: REBOOTS,
            fault: None,
        }
    }

    fn head(&self) -> Option<usize> {
        self.builds.len().checked_sub(1)
    }

    fn record(&self) -> State {
        let Some(tried) = self.tried else {
            return State::default();
        };
        State {
            pull_request: Some(NUMBER),
            head_sha: Some(format!("build-{tried}")),
            tray: self
                .tray_recorded
                .then(|| PathBuf::from(format!("/builds/{tried}/qol-tray"))),
            ..State::default()
        }
    }

    fn tray_build_runs(&self) -> bool {
        self.tray_recorded
            && self
                .tried
                .is_some_and(|tried| self.runs == Runs::Build(tried))
    }

    fn probed(&self) -> bool {
        match self.probe {
            Probe::Process => self.tray_build_runs(),
            Probe::Record => self.tray_recorded,
        }
    }

    fn attempted(&self, request: Try, update: bool) -> Self {
        let mut next = self.clone();
        next.asked = false;
        let Some(head) = self.head() else {
            return next;
        };
        let record = self.record();
        let stepped = match tray_step::refusal(request, &record, self.probed()) {
            Some(refusal) => Err(refusal),
            None => tray_step::step(request, self.builds[head], &record),
        };
        match stepped {
            Err(refusal) => {
                next.asked = true;
                next.fault = self.asked_wrongly(request, &refusal, update);
            }
            Ok(step) => {
                next.tried = Some(head);
                match step {
                    TrayStep::Starts => {
                        next.tray_recorded = true;
                        next.runs = Runs::Build(head);
                    }
                    TrayStep::ComesBack => {
                        next.tray_recorded = false;
                        next.runs = Runs::Installed;
                    }
                    TrayStep::Stays => {}
                }
            }
        }
        next.fault = next.fault.or(next.broken());
        next
    }

    fn asked_wrongly(
        &self,
        request: Try,
        refusal: &RestartsTray,
        update: bool,
    ) -> Option<&'static str> {
        let carries = self.head().is_some_and(|head| self.builds[head]);
        match refusal {
            _ if !request.keep_tray => Some(REFUSED_A_RESTART),
            RestartsTray::Running { .. } if !self.tray_build_runs() => Some(RUNS_NOTHING),
            RestartsTray::Carries(_) if !carries => Some(CARRIES_NOTHING),
            _ if update && self.tray_recorded => Some(ASKED_AGAIN),
            _ => None,
        }
    }

    fn broken(&self) -> Option<&'static str> {
        let named = |build: usize| self.tray_recorded && self.tried == Some(build);
        match self.runs {
            Runs::Build(build) if !named(build) => Some(UNNAMED_BUILD),
            _ => None,
        }
    }

    fn newer(&self) -> bool {
        self.head() != self.tried
    }

    fn after(&self, order: &[usize]) -> Self {
        order.iter().fold(self.clone(), |machine, actor| {
            machine
                .stepped(*actor)
                .unwrap_or_else(|| panic!("{} cannot happen after {machine:?}", ACTORS[*actor]))
        })
    }
}

impl Explorable for Machine {
    fn actor_count(&self) -> usize {
        ACTORS.len()
    }

    fn actor_name(&self, actor: usize) -> String {
        ACTORS[actor].to_string()
    }

    fn stepped(&self, actor: usize) -> Option<Self> {
        if self.fault.is_some() {
            return None;
        }
        let mut next = self.clone();
        match actor {
            TRAY_BUILD | PLUGINS_BUILD if self.builds.len() < BUILDS => {
                next.builds.push(actor == TRAY_BUILD);
            }
            REBOOT if self.reboots > 0 && (self.runs != Runs::Installed || self.asked) => {
                next.runs = Runs::Installed;
                next.asked = false;
                next.reboots -= 1;
            }
            PICK if self.newer() && !self.asked => {
                let request = Try {
                    number: NUMBER,
                    keep_tray: true,
                };
                return Some(self.attempted(request, false));
            }
            UPDATE if self.tried.is_some() && self.newer() && !self.asked => {
                let request = update_try(&self.record()).expect("a try in effect has an update");
                return Some(self.attempted(request, true));
            }
            RESTART if self.asked => {
                let request = Try {
                    number: NUMBER,
                    keep_tray: false,
                };
                return Some(self.attempted(request, false));
            }
            KEEP if self.asked => next.asked = false,
            _ => return None,
        }
        Some(next)
    }
}

#[test]
fn every_order_of_builds_reboots_and_presses_ends_on_the_newest_build() {
    let exploration = explore(Machine::new(Probe::Process), MAX_STATES);
    assert!(!exploration.ends.is_empty(), "no order ran to the end");
    for end in &exploration.ends {
        let order = exploration.order_to(end);
        assert_eq!(end.fault, None, "order: {order:?}");
        assert_eq!(end.tried, end.head(), "order: {order:?}");
        assert_eq!(end.builds.len(), BUILDS, "order: {order:?}");
    }
    let rebooted_on_a_tray_build = exploration
        .ends
        .iter()
        .filter(|end| end.reboots < REBOOTS && end.tray_recorded)
        .count();
    assert!(
        rebooted_on_a_tray_build > 0,
        "no order rebooted while a tray build was tried"
    );
}

#[test]
fn believing_the_record_refuses_a_kept_tray_the_installed_tray_would_have_allowed() {
    let exploration = explore(Machine::new(Probe::Record), MAX_STATES);
    let faulty: Vec<_> = exploration
        .ends
        .iter()
        .filter(|end| end.fault.is_some())
        .collect();
    assert!(
        !faulty.is_empty(),
        "believing the record passed every order"
    );
    for end in faulty {
        let order = exploration.order_to(end);
        assert_eq!(end.fault, Some(RUNS_NOTHING), "order: {order:?}");
        assert!(
            order.iter().any(|actor| actor == ACTORS[REBOOT]),
            "order: {order:?}"
        );
    }
}

#[test]
fn an_update_or_a_pick_after_each_history_lands_where_the_build_says() {
    let cases = [
        (
            "the incident: a tray build, a reboot, a newer tray build",
            vec![TRAY_BUILD, PICK, RESTART, REBOOT, TRAY_BUILD],
            UPDATE,
            false,
            1,
            true,
            Runs::Build(1),
        ),
        (
            "a reboot, then a plugins-only build",
            vec![TRAY_BUILD, PICK, RESTART, REBOOT, PLUGINS_BUILD],
            UPDATE,
            false,
            1,
            false,
            Runs::Installed,
        ),
        (
            "a reboot, then a pick that keeps the tray",
            vec![TRAY_BUILD, PICK, RESTART, REBOOT, PLUGINS_BUILD],
            PICK,
            false,
            1,
            false,
            Runs::Installed,
        ),
        (
            "a newer tray build while the tried one runs",
            vec![TRAY_BUILD, PICK, RESTART, TRAY_BUILD],
            UPDATE,
            false,
            1,
            true,
            Runs::Build(1),
        ),
        (
            "a plugins-only build while the tried tray build runs",
            vec![TRAY_BUILD, PICK, RESTART, PLUGINS_BUILD],
            UPDATE,
            false,
            1,
            false,
            Runs::Installed,
        ),
        (
            "a first tray build after a plugins-only try",
            vec![PLUGINS_BUILD, PICK, TRAY_BUILD],
            UPDATE,
            true,
            0,
            false,
            Runs::Installed,
        ),
        (
            "a plugins-only build after a plugins-only try",
            vec![PLUGINS_BUILD, PICK, PLUGINS_BUILD],
            UPDATE,
            false,
            1,
            false,
            Runs::Installed,
        ),
    ];
    for (name, history, press, asked, tried, tray_recorded, runs) in cases {
        let end = Machine::new(Probe::Process).after(&history).after(&[press]);
        assert_eq!(end.fault, None, "{name}");
        assert_eq!(end.asked, asked, "{name}");
        assert_eq!(end.tried, Some(tried), "{name}");
        assert_eq!(end.tray_recorded, tray_recorded, "{name}");
        assert_eq!(end.runs, runs, "{name}");
    }
    let on_a_tray_build = Machine::new(Probe::Process).after(&[TRAY_BUILD, PICK, RESTART]);
    assert_eq!(on_a_tray_build.runs, Runs::Build(0));
    assert!(on_a_tray_build.tray_recorded);
}
