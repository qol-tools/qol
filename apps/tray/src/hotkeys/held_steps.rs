use super::capture::Phase;
use super::hold::Target;
use crate::plugins::{action_executor, SharedPluginManager};
use serde_json::Value;
use std::collections::HashMap;
use std::time::{Duration, Instant};

const REPEAT_AFTER: Duration = Duration::from_millis(200);
const STEP_REST: Duration = Duration::from_millis(50);

#[derive(Default)]
pub(crate) struct HeldSteps {
    rested_at: HashMap<Target, Instant>,
}

impl HeldSteps {
    pub(crate) fn press(
        &mut self,
        plugin_manager: &SharedPluginManager,
        target: &Target,
        phase: Phase,
        input: Value,
    ) {
        if runs_while_held(plugin_manager, target) {
            action_executor::press(plugin_manager, &target.plugin_uid, &target.action, input);
            return;
        }
        self.step(target, phase, Instant::now, || {
            action_executor::press(plugin_manager, &target.plugin_uid, &target.action, input);
        });
    }

    fn step(
        &mut self,
        target: &Target,
        phase: Phase,
        clock: impl Fn() -> Instant,
        run: impl FnOnce(),
    ) {
        if phase != Phase::START && phase != Phase::HEARTBEAT {
            self.rested_at.remove(target);
            return;
        }
        let rested = self.rested_at.get(target).is_some_and(|at| clock() >= *at);
        if phase == Phase::HEARTBEAT && !rested {
            return;
        }
        run();
        let rest = if phase == Phase::START {
            REPEAT_AFTER
        } else {
            STEP_REST
        };
        self.rested_at.insert(target.clone(), clock() + rest);
    }
}

fn runs_while_held(plugin_manager: &SharedPluginManager, target: &Target) -> bool {
    plugin_manager
        .lock()
        .plugins()
        .find(|plugin| plugin.uid() == target.plugin_uid)
        .and_then(|plugin| plugin.manifest.actions.get(&target.action))
        .is_some_and(|action| action.while_held)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugins::PluginUid;
    use std::cell::Cell;

    fn target(action: &str) -> Target {
        Target {
            plugin_uid: PluginUid::new("uid-sound"),
            action: action.into(),
        }
    }

    fn steps(events: &[(u64, Phase)], each_takes_ms: u64) -> Vec<u64> {
        let origin = Instant::now();
        let now = Cell::new(0);
        let clock = || origin + Duration::from_millis(now.get());
        let mut held = HeldSteps::default();
        let mut ran = Vec::new();
        for (at, phase) in events {
            now.set(now.get().max(*at));
            held.step(&target("up"), *phase, clock, || {
                ran.push(now.get());
                now.set(now.get() + each_takes_ms);
            });
        }
        ran
    }

    fn hold(until: u64) -> Vec<(u64, Phase)> {
        let beats = (1..)
            .map(|beat| beat * 100)
            .take_while(|at| *at < until)
            .map(|at| (at, Phase::HEARTBEAT));
        std::iter::once((0, Phase::START))
            .chain(beats)
            .chain([(until, Phase::STOP)])
            .collect()
    }

    #[test]
    fn a_held_key_steps_until_it_is_released() {
        let cases: [(&str, u64, u64, &[u64]); 5] = [
            ("a tap", 60, 5, &[0]),
            ("a slow tap", 190, 5, &[0]),
            ("a hold", 550, 5, &[0, 300, 400, 500]),
            ("a hold whose steps are slow", 950, 260, &[0, 500, 900]),
            ("a tap whose step is slow", 150, 900, &[0]),
        ];
        for (name, until, takes, expected) in cases {
            let ran = steps(&hold(until), takes);
            assert_eq!(ran, expected, "{name}");
        }
    }

    #[test]
    fn a_heartbeat_without_its_press_steps_nothing() {
        assert!(steps(&[(0, Phase::HEARTBEAT), (500, Phase::HEARTBEAT)], 5).is_empty());
        let late = [
            (0, Phase::START),
            (300, Phase::STOP),
            (900, Phase::HEARTBEAT),
        ];
        assert_eq!(steps(&late, 5), [0]);
        let forced = [
            (0, Phase::START),
            (300, Phase::CANCEL),
            (900, Phase::HEARTBEAT),
        ];
        assert_eq!(steps(&forced, 5), [0]);
    }

    #[test]
    fn two_held_keys_rest_on_their_own() {
        let now = Instant::now();
        let mut held = HeldSteps::default();
        let ran = Cell::new(0);
        let count = || ran.set(ran.get() + 1);
        held.step(&target("up"), Phase::START, || now, count);
        let later = now + REPEAT_AFTER;
        held.step(&target("down"), Phase::START, || later, count);
        held.step(&target("up"), Phase::HEARTBEAT, || later, count);
        held.step(&target("down"), Phase::HEARTBEAT, || later, count);
        assert_eq!(ran.get(), 3);
    }
}
