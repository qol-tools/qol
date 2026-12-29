use anyhow::{bail, Context as _, Result};
use qol_host_fixes::elevation;
use qol_host_fixes::heal::{
    Blocker, Context, Detection, Evidence, Heal, Outcome, Placement, Policy, Repaired, Runner,
    Subject, Tier, Trigger,
};
use qol_host_fixes::policy::cli::ResidentCommand;
use qol_host_fixes::policy::managed::{self, Lineage, DEB_LINEAGE_ID};
use qol_host_fixes::policy::nvidia::{self, PolicyStatusView};
use qol_host_fixes::policy::{PolicyState, ResidentPolicy};
use qol_host_fixes::residency::HostResidency;
use qol_sync::Mutex;

use super::helper;
use super::restore::is_platform_unsupported;
use crate::features::profile::driver_hold;

const ID: &str = "updates.driver_hold";
const SUBJECT: &str = "NVIDIA driver packages";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Change {
    Hold,
    HoldAgain,
    Release,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Finding {
    Settled,
    Differs(Change),
    Stuck { wanted: bool, problem: String },
}

struct Asked {
    finding: Finding,
    runner: Runner,
}

static ASKED: Mutex<Option<Asked>> = Mutex::new(None);

pub fn spawn_follow(why: Trigger) {
    let spawned = std::thread::Builder::new()
        .name("qol-driver-hold".into())
        .spawn(move || {
            if let Err(error) = follow(why) {
                log::warn!("driver hold: {error:#}");
            }
        });
    if let Err(error) = spawned {
        log::error!("driver hold: the check could not start: {error}");
    }
}

pub(super) fn follow(why: Trigger) -> Result<()> {
    let mut asked = ASKED.lock();
    let finding = read()?;
    let heal = DriverHoldHeal {
        finding: finding.clone(),
        ask: helper::run,
    };
    let known = asked
        .take()
        .filter(|last| why != Trigger::UserRequested && last.finding == finding);
    let runner = known.map_or_else(|| Runner::new(Policy::once()), |last| last.runner);
    let last = asked.insert(Asked { finding, runner });
    let settled = last
        .runner
        .run_detailed(&heal, &why)
        .iter()
        .all(|(record, _)| record.outcome == Outcome::Healed);
    if settled {
        return Ok(());
    }
    bail!(heal.notice())
}

fn read() -> Result<Finding> {
    let policy = ResidentPolicy::nvidia();
    let view = match policy.status() {
        Ok(view) => view,
        Err(error) if is_platform_unsupported(&error) => return Ok(Finding::Settled),
        Err(error) => return Err(error).context("reading the driver hold on this PC"),
    };
    let wanted = driver_hold::enabled()? && HostResidency::try_current()?.is_resident();
    let owner = managed::owner_for_lineage(&Lineage(DEB_LINEAGE_ID.into()))?;
    let found = compare(wanted, &view, owner.as_str(), nvidia::has_driver_packages)?;
    Ok(match found {
        Finding::Differs(change) => {
            obstacle(change).map_or(found, |problem| Finding::Stuck { wanted, problem })
        }
        other => other,
    })
}

fn compare(
    wanted: bool,
    view: &PolicyStatusView,
    owner: &str,
    has_packages: impl FnOnce() -> Result<bool>,
) -> Result<Finding> {
    let stuck = || Finding::Stuck {
        wanted,
        problem: format!("{}.", view.detail),
    };
    if !wanted {
        return Ok(match view.state {
            PolicyState::Absent | PolicyState::Unjournaled => Finding::Settled,
            _ if !view.owners.iter().any(|held| held == owner) => Finding::Settled,
            PolicyState::Drifted => stuck(),
            PolicyState::Preparing
            | PolicyState::Active
            | PolicyState::MissingFragment
            | PolicyState::Releasing
            | PolicyState::ReleaseFailed => Finding::Differs(Change::Release),
        });
    }
    Ok(match view.state {
        PolicyState::Active => Finding::Settled,
        PolicyState::Absent if !has_packages()? => Finding::Settled,
        PolicyState::Absent | PolicyState::Preparing => Finding::Differs(Change::Hold),
        PolicyState::Releasing => Finding::Differs(Change::HoldAgain),
        PolicyState::MissingFragment
        | PolicyState::Unjournaled
        | PolicyState::Drifted
        | PolicyState::ReleaseFailed => stuck(),
    })
}

fn obstacle(change: Change) -> Option<String> {
    let hardest = match change {
        Change::Hold | Change::HoldAgain => ResidentCommand::Enable,
        Change::Release => ResidentCommand::Disable { owner: None },
    };
    helper::state_for(&hardest).problem().or_else(|| {
        (!elevation::available())
            .then(|| "This PC has no way to ask for your password.".to_string())
    })
}

struct DriverHoldHeal<F> {
    finding: Finding,
    ask: F,
}

impl<F> DriverHoldHeal<F> {
    fn wanted(&self) -> bool {
        match &self.finding {
            Finding::Settled => true,
            Finding::Differs(change) => *change != Change::Release,
            Finding::Stuck { wanted, .. } => *wanted,
        }
    }

    fn title(&self) -> &'static str {
        if self.wanted() {
            "NVIDIA driver updates are not held"
        } else {
            "NVIDIA driver updates are still held"
        }
    }

    fn notice(&self) -> String {
        let reason = match &self.finding {
            Finding::Stuck { problem, .. } => problem.as_str(),
            Finding::Settled | Finding::Differs(_) => {
                "Your password was not given, or the change failed."
            }
        };
        let next = if self.wanted() {
            "An update can break graphics until you restart. Switch Hold NVIDIA driver updates off and on in qol's settings to try again, or leave it off."
        } else {
            "Switch Hold NVIDIA driver updates on and off in qol's settings to try again."
        };
        format!("{reason} {next}")
    }
}

impl<F: Fn(&ResidentCommand) -> Result<()>> Heal for DriverHoldHeal<F> {
    fn id(&self) -> &'static str {
        ID
    }

    fn context(&self) -> Context {
        Context::Updates
    }

    fn triggers(&self) -> &'static [Trigger] {
        &[
            Trigger::Startup,
            Trigger::SettingsChanged,
            Trigger::UserRequested,
        ]
    }

    fn tier(&self) -> Tier {
        Tier::Automatic
    }

    fn residency(&self) -> Placement {
        Placement::Anywhere
    }

    fn detect(&self, _why: &Trigger) -> Detection {
        let subject = vec![Subject::new(0, SUBJECT)];
        match &self.finding {
            Finding::Settled => Detection::Healthy,
            Finding::Differs(_) => Detection::Broken(Evidence::new(subject, Vec::new())),
            Finding::Stuck { problem, .. } => {
                Detection::Broken(Evidence::new(Vec::new(), subject).because(problem.clone()))
            }
        }
    }

    fn repair(&self, _evidence: &Evidence) -> Result<Repaired> {
        let release = ResidentCommand::Disable { owner: None };
        let steps = match &self.finding {
            Finding::Differs(Change::Hold) => vec![ResidentCommand::Enable],
            Finding::Differs(Change::HoldAgain) => vec![release, ResidentCommand::Enable],
            Finding::Differs(Change::Release) => vec![release],
            Finding::Settled | Finding::Stuck { .. } => bail!("nothing to change"),
        };
        for step in &steps {
            (self.ask)(step)?;
        }
        Ok(Repaired { subjects: 1 })
    }

    fn blocker(&self, _evidence: &Evidence) -> Blocker {
        Blocker::new(ID, self.title(), self.notice())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    const OWNER: &str = "qol-resident-abc";
    const EVERY_STATE: [PolicyState; 8] = [
        PolicyState::Absent,
        PolicyState::Unjournaled,
        PolicyState::Preparing,
        PolicyState::Active,
        PolicyState::Drifted,
        PolicyState::MissingFragment,
        PolicyState::Releasing,
        PolicyState::ReleaseFailed,
    ];

    fn view(state: PolicyState, owner: &str) -> PolicyStatusView {
        PolicyStatusView {
            policy: nvidia::NVIDIA_POLICY_ID.to_string(),
            state,
            owners: vec![owner.to_string()],
            expected_module_version: None,
            detail: "the detail".to_string(),
        }
    }

    fn found(wanted: bool, state: PolicyState, owner: &str, packages: bool) -> Finding {
        compare(wanted, &view(state, owner), OWNER, || Ok(packages)).unwrap()
    }

    fn stuck(wanted: bool) -> Finding {
        Finding::Stuck {
            wanted,
            problem: "the detail.".to_string(),
        }
    }

    #[test]
    fn a_wanted_hold_is_applied_whenever_the_pc_lacks_it() {
        let expected = [
            Finding::Differs(Change::Hold),
            stuck(true),
            Finding::Differs(Change::Hold),
            Finding::Settled,
            stuck(true),
            stuck(true),
            Finding::Differs(Change::HoldAgain),
            stuck(true),
        ];
        for (state, expected) in EVERY_STATE.into_iter().zip(expected) {
            assert_eq!(found(true, state, OWNER, true), expected, "{state:?}");
        }
    }

    #[test]
    fn an_unwanted_hold_is_released_only_when_qol_owns_it() {
        let expected = [
            Finding::Settled,
            Finding::Settled,
            Finding::Differs(Change::Release),
            Finding::Differs(Change::Release),
            stuck(false),
            Finding::Differs(Change::Release),
            Finding::Differs(Change::Release),
            Finding::Differs(Change::Release),
        ];
        for (state, expected) in EVERY_STATE.into_iter().zip(expected) {
            assert_eq!(found(false, state, OWNER, true), expected, "{state:?}");
            assert_eq!(
                found(false, state, "someone-else", true),
                Finding::Settled,
                "{state:?}"
            );
        }
    }

    #[test]
    fn a_pc_without_nvidia_packages_has_nothing_to_hold() {
        assert_eq!(
            found(true, PolicyState::Absent, OWNER, false),
            Finding::Settled
        );
    }

    fn willing(finding: Finding) -> DriverHoldHeal<impl Fn(&ResidentCommand) -> Result<()>> {
        DriverHoldHeal {
            finding,
            ask: |_: &ResidentCommand| Ok(()),
        }
    }

    fn asked_for(finding: Finding) -> (Result<Repaired>, Vec<&'static str>) {
        let asked = RefCell::new(Vec::new());
        let heal = DriverHoldHeal {
            finding,
            ask: |command: &ResidentCommand| -> Result<()> {
                asked.borrow_mut().push(command.operation());
                Ok(())
            },
        };
        let repaired = heal.repair(&Evidence::default());
        (repaired, asked.into_inner())
    }

    #[test]
    fn each_change_asks_the_helper_for_its_own_steps() {
        for (change, steps) in [
            (Change::Hold, vec!["enable"]),
            (Change::HoldAgain, vec!["disable", "enable"]),
            (Change::Release, vec!["disable"]),
        ] {
            let (repaired, asked) = asked_for(Finding::Differs(change));
            assert!(repaired.is_ok(), "{change:?}");
            assert_eq!(asked, steps, "{change:?}");
        }
        for finding in [Finding::Settled, stuck(true)] {
            let (repaired, asked) = asked_for(finding);
            assert!(repaired.is_err());
            assert!(asked.is_empty());
        }
    }

    #[test]
    fn a_dismissed_prompt_is_asked_once_and_raises_the_blocker() {
        let asked = RefCell::new(0);
        let heal = DriverHoldHeal {
            finding: Finding::Differs(Change::Hold),
            ask: |_: &ResidentCommand| -> Result<()> {
                *asked.borrow_mut() += 1;
                bail!("dismissed")
            },
        };
        let mut runner = Runner::new(Policy::once());
        for why in [Trigger::Startup, Trigger::SettingsChanged] {
            let records = runner.run(&heal, &why);
            assert_eq!(records.len(), 1);
            assert_ne!(records[0].outcome, Outcome::Healed);
        }
        assert_eq!(*asked.borrow(), 1);
    }

    #[test]
    fn the_heal_meets_the_contract_and_follows_the_setting() {
        for finding in [
            Finding::Settled,
            Finding::Differs(Change::Hold),
            Finding::Differs(Change::Release),
            stuck(true),
            stuck(false),
        ] {
            let heal = willing(finding);
            qol_host_fixes::heal::conformance(&heal);
            for why in [Trigger::Startup, Trigger::SettingsChanged] {
                assert!(heal.triggers().contains(&why), "{why:?}");
            }
        }
    }

    #[test]
    fn the_notice_names_the_problem_and_the_setting() {
        let heal = willing(stuck(true));
        let notice = heal.notice();
        assert!(notice.starts_with("the detail."), "{notice}");
        assert!(notice.contains("Hold NVIDIA driver updates"), "{notice}");
        assert!(heal.title().contains("not held"));
    }
}
