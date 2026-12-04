use super::evdev_backend::{emit_key_ups, TrackedVirtualDevice};
use crate::platform::linux::keycode::keycode_name;
use anyhow::Result;
use evdev::raw_stream::RawDevice;
use evdev::{AttributeSet, KeyCode};
use qol_host_fixes::heal::{
    Blocker, Context, Detection, Evidence, Heal, Placement, Policy, Repaired, Runner, Subject,
    Tier, Trigger,
};
use qol_sync::Mutex;
use std::collections::HashSet;
use std::path::PathBuf;

pub(super) fn physical_down_union(keyboards: &[(PathBuf, RawDevice)]) -> HashSet<u16> {
    let mut down = HashSet::new();
    for (_, device) in keyboards {
        for key in device.get_key_state().unwrap_or_default().iter() {
            down.insert(key.0);
        }
    }
    down
}

pub(super) fn stuck_candidates(x_down: &HashSet<u16>, physical_down: &HashSet<u16>) -> Vec<u16> {
    let mut candidates: Vec<u16> = x_down.difference(physical_down).copied().collect();
    candidates.sort_unstable();
    candidates
}

pub(super) fn healable_candidates(
    candidates: &[u16],
    declared_keys: &AttributeSet<KeyCode>,
) -> (Vec<u16>, Vec<u16>) {
    let mut healable = Vec::new();
    let mut unhealable = Vec::new();
    for &code in candidates {
        if declared_keys.contains(KeyCode::new(code)) {
            healable.push(code);
        } else {
            unhealable.push(code);
        }
    }
    (healable, unhealable)
}

const UNDECLARED_REASON: &str = "the virtual keyboard does not declare them (their keyboard was unplugged or belongs to a skipped device class)";

pub(super) struct StuckKeyHeal<'a> {
    physical_down: &'a HashSet<u16>,
    declared_keys: &'a AttributeSet<KeyCode>,
    release: &'a dyn Fn(Vec<u16>),
}

impl<'a> StuckKeyHeal<'a> {
    pub(super) fn new(
        physical_down: &'a HashSet<u16>,
        declared_keys: &'a AttributeSet<KeyCode>,
        release: &'a dyn Fn(Vec<u16>),
    ) -> Self {
        Self {
            physical_down,
            declared_keys,
            release,
        }
    }
}

fn subjects(codes: &[u16]) -> Vec<Subject> {
    codes
        .iter()
        .map(|code| Subject::new(u32::from(*code), keycode_name(*code)))
        .collect()
}

fn classify(
    x_down: &HashSet<u16>,
    physical_down: &HashSet<u16>,
    declared_keys: &AttributeSet<KeyCode>,
) -> Detection {
    let candidates = stuck_candidates(x_down, physical_down);
    if candidates.is_empty() {
        return Detection::Healthy;
    }
    let (healable, unhealable) = healable_candidates(&candidates, declared_keys);
    Detection::Broken(
        Evidence::new(subjects(&healable), subjects(&unhealable)).because(UNDECLARED_REASON),
    )
}

impl Heal for StuckKeyHeal<'_> {
    fn id(&self) -> &'static str {
        "input.stuck_keys"
    }

    fn context(&self) -> Context {
        Context::Input
    }

    fn triggers(&self) -> &'static [Trigger] {
        &[Trigger::Startup]
    }

    fn tier(&self) -> Tier {
        Tier::Automatic
    }

    fn residency(&self) -> Placement {
        Placement::Anywhere
    }

    fn detect(&self, _why: &Trigger) -> Detection {
        if qol_platform::linux_display_backend() == qol_platform::LinuxDisplayBackend::Wayland {
            log::info!(
                "evdev: skipping stuck-key heal on a Wayland session; the X server (XWayland) core keymap only reflects events delivered to X clients and is empty or stale whenever a Wayland-native window has focus, so its bits are not trustworthy stuck-key candidates"
            );
            return Detection::NotApplicable;
        }
        let x_down = crate::hotkeys::platform::PhysicalHotkeyState::connect()
            .ok()
            .and_then(|state| state.snapshot().ok())
            .map(|snapshot| snapshot.down_evdev_codes());
        let Some(x_down) = x_down else {
            log::info!("evdev: X core keymap healing is unavailable; skipping stuck-key heal");
            return Detection::NotApplicable;
        };
        classify(&x_down, self.physical_down, self.declared_keys)
    }

    fn repair(&self, evidence: &Evidence) -> Result<Repaired> {
        let codes: Vec<u16> = evidence
            .repairable
            .iter()
            .filter_map(|subject| u16::try_from(subject.id).ok())
            .collect();
        let subjects = codes.len();
        (self.release)(codes);
        Ok(Repaired { subjects })
    }

    fn blocker(&self, evidence: &Evidence) -> Blocker {
        let keys: Vec<&str> = evidence
            .unrepairable
            .iter()
            .chain(&evidence.repairable)
            .map(|subject| subject.label.as_str())
            .collect();
        Blocker::new(
            self.id(),
            "A key is stuck down",
            format!(
                "The X server holds these keys down and no keyboard reports them: {}. qol could not release them, so shortcuts that use them can misfire. Press and release each one once.",
                keys.join(", ")
            ),
        )
    }
}

pub(super) fn run_startup_heal(
    virtual_device: &Mutex<TrackedVirtualDevice>,
    physical_down: &HashSet<u16>,
    declared_keys: &AttributeSet<KeyCode>,
) {
    let release = |codes: Vec<u16>| emit_key_ups(virtual_device, codes);
    let heal = StuckKeyHeal::new(physical_down, declared_keys, &release);
    Runner::new(Policy::once()).run(&heal, &Trigger::Startup);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn codes(keys: &[KeyCode]) -> HashSet<u16> {
        keys.iter().map(|key| key.0).collect()
    }

    fn named(keys: &[KeyCode]) -> Vec<Subject> {
        keys.iter()
            .map(|key| Subject::new(u32::from(key.0), keycode_name(key.0)))
            .collect()
    }

    #[test]
    fn classify_turns_stuck_keys_into_detections() {
        let declared = AttributeSet::from_iter([KeyCode::KEY_A, KeyCode::KEY_LEFTCTRL]);
        let cases = [
            (
                "nothing latched",
                codes(&[]),
                codes(&[KeyCode::KEY_A]),
                Detection::Healthy,
            ),
            (
                "latched key still physically down",
                codes(&[KeyCode::KEY_A]),
                codes(&[KeyCode::KEY_A]),
                Detection::Healthy,
            ),
            (
                "declared latched key heals",
                codes(&[KeyCode::KEY_LEFTCTRL, KeyCode::KEY_A]),
                codes(&[]),
                Detection::Broken(
                    Evidence::new(named(&[KeyCode::KEY_LEFTCTRL, KeyCode::KEY_A]), vec![])
                        .because(UNDECLARED_REASON),
                ),
            ),
            (
                "undeclared latched key needs the user",
                codes(&[KeyCode::KEY_C]),
                codes(&[]),
                Detection::Broken(
                    Evidence::new(vec![], named(&[KeyCode::KEY_C])).because(UNDECLARED_REASON),
                ),
            ),
            (
                "mixed latched keys split",
                codes(&[KeyCode::KEY_A, KeyCode::KEY_C, KeyCode::KEY_B]),
                codes(&[KeyCode::KEY_B]),
                Detection::Broken(
                    Evidence::new(named(&[KeyCode::KEY_A]), named(&[KeyCode::KEY_C]))
                        .because(UNDECLARED_REASON),
                ),
            ),
        ];
        for (label, x_down, physical_down, expected) in cases {
            assert_eq!(
                classify(&x_down, &physical_down, &declared),
                expected,
                "case: {label}"
            );
        }
    }

    #[test]
    fn only_the_healable_codes_are_released_on_repair() {
        let physical = HashSet::new();
        let declared = AttributeSet::new();
        let released = std::cell::RefCell::new(Vec::new());
        let release = |codes: Vec<u16>| released.borrow_mut().extend(codes);
        let heal = StuckKeyHeal::new(&physical, &declared, &release);
        let evidence = Evidence::new(
            named(&[KeyCode::KEY_A, KeyCode::KEY_LEFTCTRL]),
            named(&[KeyCode::KEY_C]),
        );
        let repaired = heal.repair(&evidence).unwrap();
        assert_eq!(repaired.subjects, 2);
        assert_eq!(
            *released.borrow(),
            vec![KeyCode::KEY_A.0, KeyCode::KEY_LEFTCTRL.0]
        );
    }

    #[test]
    fn the_stuck_key_heal_conforms_to_the_heal_contract() {
        let physical = HashSet::new();
        let declared = AttributeSet::new();
        let release = |_: Vec<u16>| {};
        let heal = StuckKeyHeal::new(&physical, &declared, &release);
        qol_host_fixes::heal::conformance(&heal);
        assert_eq!(heal.tier(), Tier::Automatic);
        assert_eq!(heal.triggers(), &[Trigger::Startup]);
    }

    #[test]
    fn healable_candidates_split_on_declared_key_caps() {
        let declared = AttributeSet::from_iter([KeyCode::KEY_A, KeyCode::KEY_LEFTCTRL]);
        let candidates = [
            KeyCode::KEY_A.0,
            KeyCode::KEY_RIGHTCTRL.0,
            KeyCode::KEY_LEFTCTRL.0,
            KeyCode::KEY_C.0,
        ];
        let (healable, unhealable) = healable_candidates(&candidates, &declared);
        assert_eq!(healable, vec![KeyCode::KEY_A.0, KeyCode::KEY_LEFTCTRL.0]);
        assert_eq!(unhealable, vec![KeyCode::KEY_RIGHTCTRL.0, KeyCode::KEY_C.0]);
    }

    #[test]
    fn healable_candidates_preserve_candidate_order_within_each_side() {
        let declared = AttributeSet::from_iter([KeyCode::KEY_Z, KeyCode::KEY_B]);
        let candidates = [
            KeyCode::KEY_C.0,
            KeyCode::KEY_Z.0,
            KeyCode::KEY_A.0,
            KeyCode::KEY_B.0,
        ];
        let (healable, unhealable) = healable_candidates(&candidates, &declared);
        assert_eq!(healable, vec![KeyCode::KEY_Z.0, KeyCode::KEY_B.0]);
        assert_eq!(unhealable, vec![KeyCode::KEY_C.0, KeyCode::KEY_A.0]);
    }

    #[test]
    fn healable_candidates_with_no_declared_keys_unheal_everything() {
        let declared = AttributeSet::new();
        let candidates = [KeyCode::KEY_A.0, KeyCode::KEY_DOWN.0];
        let (healable, unhealable) = healable_candidates(&candidates, &declared);
        assert!(healable.is_empty());
        assert_eq!(unhealable, candidates.to_vec());
    }

    #[test]
    fn healable_candidates_with_everything_declared_unheal_nothing() {
        let declared = AttributeSet::from_iter([KeyCode::KEY_A, KeyCode::KEY_DOWN]);
        let candidates = [KeyCode::KEY_A.0, KeyCode::KEY_DOWN.0];
        let (healable, unhealable) = healable_candidates(&candidates, &declared);
        assert_eq!(healable, candidates.to_vec());
        assert!(unhealable.is_empty());
    }

    #[test]
    fn healable_candidates_on_empty_candidates_are_both_empty() {
        let declared = AttributeSet::from_iter([KeyCode::KEY_A]);
        let (healable, unhealable) = healable_candidates(&[], &declared);
        assert!(healable.is_empty());
        assert!(unhealable.is_empty());
    }
}
