use std::collections::HashSet;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

use anyhow::Result;
use qol_hotkeys::macos_keycode::PhysicalLayout;
use qol_runtime::hotkey_relay::HotkeyLease;
use qol_runtime::protocol::NotificationLevel;

use super::compile::{self, Compiled};
use super::document::Synced;
use super::hotkeys::Hotkeys;
use super::service::{self, Probe};
use super::store::Store;
use super::system_modifier_keys::{self, DeviceModifiers};
use crate::config::KeyBackendChoice;
use crate::platform::engine::remap::ResolvedConfig;
use crate::platform::macos::input::selection::Availability;
use crate::platform::macos::input::{BackendId, InputState};
use crate::platform::macos::layout::LayoutSnapshot;

const PROBE_INTERVAL: Duration = Duration::from_secs(2);
const RELOAD_SETTLE: Duration = Duration::from_secs(1);
const WAKE_GAP: Duration = Duration::from_secs(10);
const WAKE_WINDOW: Duration = Duration::from_secs(30);
const WAKE_RESETS: u8 = 3;
const RESTORE_GAP: Duration = Duration::from_secs(1);
const FALLBACK_GRACE: Duration = Duration::from_secs(10);
const FALLBACK_TITLE: &str = "Key Remap fell back to the event tap";

pub(crate) trait Karabiner {
    fn probe(&self) -> Probe;
    fn sync(&self, compiled: &Compiled) -> Result<Synced>;
    fn remove(&self) -> Result<()>;
    fn set_active(&self, active: bool) -> Result<()>;
    fn reset_variables(&self, active: bool) -> Result<()>;
    fn system_modifier_keys(&self) -> Vec<DeviceModifiers>;
    fn config_modified(&self) -> Option<SystemTime>;
    fn notify(&self, title: &str, body: &str);
}

pub(crate) struct Installed(pub(crate) Store);

impl Karabiner for Installed {
    fn probe(&self) -> Probe {
        service::probe(&self.0)
    }

    fn sync(&self, compiled: &Compiled) -> Result<Synced> {
        self.0.sync(compiled)
    }

    fn remove(&self) -> Result<()> {
        self.0.remove().map(|_| ())
    }

    fn set_active(&self, active: bool) -> Result<()> {
        service::set_active(active)
    }

    fn reset_variables(&self, active: bool) -> Result<()> {
        service::reset_variables(active)
    }

    fn system_modifier_keys(&self) -> Vec<DeviceModifiers> {
        system_modifier_keys::read()
    }

    fn config_modified(&self) -> Option<SystemTime> {
        std::fs::metadata(self.0.config_path())
            .and_then(|metadata| metadata.modified())
            .ok()
    }

    fn notify(&self, title: &str, body: &str) {
        let client = qol_runtime::PlatformStateClient::from_env();
        if !client.send_notification(title, body, NotificationLevel::Warn) {
            log::warn!("could not show the Key Remap fallback warning in qol-tray");
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum State {
    Unknown,
    Off,
    Waiting {
        next_probe: Instant,
    },
    Active {
        core_pid: Option<u32>,
        layout: String,
        enabled: bool,
        system_keys: Vec<DeviceModifiers>,
        set_after: Option<SystemTime>,
        next_probe: Instant,
    },
}

pub(crate) struct Backend<K> {
    karabiner: K,
    state: State,
    said: HashSet<String>,
    toasted: HashSet<String>,
    falling_back_since: Option<Instant>,
    hotkeys: Hotkeys,
    checked: Option<(Instant, SystemTime)>,
    wake_until: Option<Instant>,
    wake_resets: u8,
    canary: Option<PathBuf>,
    restored_at: Option<Instant>,
}

impl<K: Karabiner> Backend<K> {
    pub(crate) fn new(karabiner: K) -> Self {
        Self {
            karabiner,
            state: State::Unknown,
            said: HashSet::new(),
            toasted: HashSet::new(),
            falling_back_since: None,
            hotkeys: Hotkeys::default(),
            checked: None,
            wake_until: None,
            wake_resets: 0,
            canary: None,
            restored_at: None,
        }
    }

    pub(crate) fn set_canary(&mut self, endpoint: Option<PathBuf>) {
        self.canary = endpoint;
    }

    pub(crate) fn restore(&mut self, config: &ResolvedConfig) {
        self.restore_at(config, Instant::now());
    }

    fn restore_at(&mut self, config: &ResolvedConfig, now: Instant) {
        if !matches!(self.state, State::Active { .. }) {
            return;
        }
        if self
            .restored_at
            .is_some_and(|then| now.saturating_duration_since(then) < RESTORE_GAP)
        {
            return;
        }
        self.restored_at = Some(now);
        log::info!("Karabiner-Elements lost the Key Remap variables; setting them again");
        let result = self.karabiner.reset_variables(config.enabled);
        if result.is_ok() {
            if let State::Active { enabled, .. } = &mut self.state {
                *enabled = config.enabled;
            }
        }
        self.report("restoring", result);
    }

    pub(crate) fn apply(
        &mut self,
        choice: KeyBackendChoice,
        config: &ResolvedConfig,
        layout: &LayoutSnapshot,
        input: &InputState,
    ) {
        if choice != KeyBackendChoice::KarabinerElements {
            self.release(input);
            return;
        }
        match self.state {
            State::Active { .. } => self.refresh(config, layout),
            _ => self.try_activate(config, layout, input, Instant::now()),
        }
    }

    pub(crate) fn idle(
        &mut self,
        config: &ResolvedConfig,
        layout: &LayoutSnapshot,
        input: &InputState,
    ) {
        self.idle_at(config, layout, input, Instant::now(), SystemTime::now());
    }

    fn idle_at(
        &mut self,
        config: &ResolvedConfig,
        layout: &LayoutSnapshot,
        input: &InputState,
        now: Instant,
        wall: SystemTime,
    ) {
        let woke = self.notice_wake(now, wall);
        let (stale, due) = match &self.state {
            State::Waiting { next_probe } => (false, woke || now >= *next_probe),
            State::Active {
                layout: compiled_for,
                next_probe,
                enabled,
                ..
            } => (
                *compiled_for != layout.id || *enabled != config.enabled,
                woke || now >= *next_probe,
            ),
            State::Unknown | State::Off => return,
        };
        if matches!(self.state, State::Waiting { .. }) {
            if due {
                self.try_activate(config, layout, input, now);
            }
            return;
        }
        if stale {
            self.refresh(config, layout);
        }
        if due {
            self.check_service(config, input, now);
            self.follow_system_keys(config, layout);
        }
    }

    fn notice_wake(&mut self, now: Instant, wall: SystemTime) -> bool {
        let Some((then, then_wall)) = self.checked.replace((now, wall)) else {
            return false;
        };
        if !slept(then, then_wall, now, wall) {
            return false;
        }
        log::info!("the Mac woke from sleep; resetting the Key Remap variables");
        self.wake_until = Some(now + WAKE_WINDOW);
        self.wake_resets = WAKE_RESETS;
        true
    }

    pub(crate) fn follow_hotkeys(
        &mut self,
        hotkeys: Hotkeys,
        config: &ResolvedConfig,
        layout: &LayoutSnapshot,
    ) {
        if self.hotkeys == hotkeys {
            return;
        }
        self.hotkeys = hotkeys;
        if matches!(self.state, State::Active { .. }) {
            log::info!("qol hotkeys changed; updating Karabiner-Elements");
            self.refresh(config, layout);
        }
    }

    pub(crate) fn lease(&self, physical: PhysicalLayout) -> Option<(PathBuf, HotkeyLease)> {
        let armed = matches!(self.state, State::Active { enabled: true, .. });
        self.hotkeys.lease(physical, armed)
    }

    fn follow_system_keys(&mut self, config: &ResolvedConfig, layout: &LayoutSnapshot) {
        let State::Active { system_keys, .. } = &self.state else {
            return;
        };
        if self.karabiner.system_modifier_keys() != *system_keys {
            log::info!("System Settings modifier keys changed; updating Karabiner-Elements");
            self.refresh(config, layout);
        }
    }

    fn compile(&self, config: &ResolvedConfig, layout: &LayoutSnapshot) -> Compiled {
        compile::compile(config, layout)
            .with_system_modifier_keys(self.karabiner.system_modifier_keys())
            .with_hotkeys(&self.hotkeys, layout.physical)
            .with_canary(self.canary.as_deref())
    }

    pub(crate) fn stop(&mut self) {
        match self.state {
            State::Active { .. } => self.report("turning off", self.karabiner.set_active(false)),
            State::Waiting { .. } => self.turn_off_if_running(self.karabiner.probe().core_pid),
            State::Unknown | State::Off => {}
        }
        self.forget_fallback();
        self.state = State::Off;
    }

    fn turn_off_if_running(&self, core_pid: Option<u32>) {
        if core_pid.is_none() {
            return;
        }
        if let Err(error) = self.karabiner.set_active(false) {
            log::debug!("could not turn the Key Remap variable off: {error:#}");
        }
    }

    fn try_activate(
        &mut self,
        config: &ResolvedConfig,
        layout: &LayoutSnapshot,
        input: &InputState,
        now: Instant,
    ) {
        let probe = self.karabiner.probe();
        if let Availability::Missing { what, fix } = &probe.availability {
            self.fall_back(
                format!("Karabiner-Elements is chosen but needs {what}, so the event tap remaps keys: {fix}"),
                now,
            );
            self.state = State::Waiting {
                next_probe: now + PROBE_INTERVAL,
            };
            return;
        }
        let compiled = self.compile(config, layout);
        if !self.write(&compiled) {
            self.state = State::Waiting {
                next_probe: now + PROBE_INTERVAL,
            };
            return;
        }
        input.backend.set(BackendId::KarabinerElements);
        if let Err(error) = self.karabiner.set_active(config.enabled) {
            input.backend.set(BackendId::EventTap);
            self.fall_back(
                format!("could not set the Key Remap variable in Karabiner-Elements, so the event tap remaps keys: {error:#}"),
                now,
            );
            self.state = State::Waiting {
                next_probe: now + PROBE_INTERVAL,
            };
            return;
        }
        log::info!("key backend: karabiner_elements");
        self.said.clear();
        self.forget_fallback();
        self.state = State::Active {
            core_pid: probe.core_pid,
            layout: layout.id.clone(),
            enabled: config.enabled,
            system_keys: compiled.device_modifications,
            set_after: None,
            next_probe: now + PROBE_INTERVAL,
        };
    }

    fn refresh(&mut self, config: &ResolvedConfig, layout: &LayoutSnapshot) {
        let compiled = self.compile(config, layout);
        let written = self.write(&compiled);
        let result = self.karabiner.set_active(config.enabled);
        let set = result.is_ok();
        self.report("updating", result);
        if let State::Active {
            layout: compiled_for,
            enabled,
            system_keys,
            ..
        } = &mut self.state
        {
            if written {
                *compiled_for = layout.id.clone();
                *system_keys = compiled.device_modifications;
            }
            if set {
                *enabled = config.enabled;
            }
        }
    }

    fn check_service(&mut self, config: &ResolvedConfig, input: &InputState, now: Instant) {
        let probe = self.karabiner.probe();
        if let Availability::Missing { what, fix } = probe.availability {
            self.turn_off_if_running(probe.core_pid);
            input.backend.set(BackendId::EventTap);
            self.fall_back(
                format!("Karabiner-Elements needs {what}, so the event tap remaps keys until it is back: {fix}"),
                now,
            );
            self.state = State::Waiting {
                next_probe: now + PROBE_INTERVAL,
            };
            return;
        }
        let modified = self.karabiner.config_modified();
        let waking = self.wake_until.is_some_and(|until| now < until);
        if !waking {
            self.wake_until = None;
            self.wake_resets = 0;
        }
        let clearing = waking && self.wake_resets > 0;
        self.wake_resets = self.wake_resets.saturating_sub(1);
        let State::Active {
            core_pid,
            enabled,
            set_after,
            next_probe,
            ..
        } = &mut self.state
        else {
            return;
        };
        *next_probe = now + PROBE_INTERVAL;
        let restarted = probe.core_pid != *core_pid;
        if !restarted && !waking && modified == *set_after {
            return;
        }
        if restarted {
            log::info!("Karabiner-Elements restarted; setting the Key Remap variable again");
        }
        *core_pid = probe.core_pid;
        let set = if clearing {
            self.karabiner.reset_variables(config.enabled)
        } else {
            self.karabiner.set_active(config.enabled)
        };
        match set {
            Ok(()) => {
                *enabled = config.enabled;
                if modified.is_none_or(settled) {
                    *set_after = modified;
                }
            }
            Err(error) => {
                *enabled = !config.enabled;
                self.report("turning on", Err(error));
            }
        }
    }

    fn release(&mut self, input: &InputState) {
        match self.state {
            State::Off => return,
            State::Active { .. } => {
                self.report("turning off", self.karabiner.set_active(false));
                input.backend.set(BackendId::EventTap);
                self.report("removing the rules", self.karabiner.remove());
                log::info!("key backend: left karabiner_elements");
            }
            State::Unknown | State::Waiting { .. } => {
                self.turn_off_if_running(self.karabiner.probe().core_pid);
                if let Err(error) = self.karabiner.remove() {
                    log::debug!("no Karabiner-Elements rules to clean up: {error:#}");
                }
            }
        }
        self.forget_fallback();
        self.state = State::Off;
    }

    fn write(&mut self, compiled: &Compiled) -> bool {
        match self.karabiner.sync(compiled) {
            Ok(synced) => {
                if synced.edited_by_hand {
                    log::warn!("the Key Remap block in karabiner.json had been edited in Karabiner-Elements; it was replaced");
                }
                for key in &synced.conflicts {
                    self.say(format!(
                        "karabiner.json already changes {key}, so Key Remap's modifier key change for {key} is not applied"
                    ));
                }
                for gap in &compiled.gaps {
                    self.say(format!(
                        "not compiled for Karabiner-Elements: {}: {}",
                        gap.rule, gap.reason
                    ));
                }
                true
            }
            Err(error) => {
                self.say(format!(
                    "could not write the Key Remap rules into karabiner.json: {error:#}"
                ));
                false
            }
        }
    }

    fn report(&mut self, doing: &str, result: Result<()>) {
        if let Err(error) = result {
            self.say(format!(
                "Karabiner-Elements: {doing} the Key Remap variable failed: {error:#}"
            ));
        }
    }

    fn fall_back(&mut self, message: String, now: Instant) {
        self.say(message.clone());
        let since = *self.falling_back_since.get_or_insert(now);
        if now.saturating_duration_since(since) >= FALLBACK_GRACE
            && self.toasted.insert(message.clone())
        {
            self.karabiner.notify(FALLBACK_TITLE, &message);
        }
    }

    fn forget_fallback(&mut self) {
        self.toasted.clear();
        self.falling_back_since = None;
    }

    fn say(&mut self, message: String) {
        if self.said.insert(message.clone()) {
            log::warn!("{message}");
        }
    }
}

fn settled(modified: SystemTime) -> bool {
    SystemTime::now()
        .duration_since(modified)
        .is_ok_and(|age| age >= RELOAD_SETTLE)
}

fn slept(then: Instant, then_wall: SystemTime, now: Instant, wall: SystemTime) -> bool {
    let awake = now.saturating_duration_since(then);
    let passed = wall.duration_since(then_wall).unwrap_or_default();
    passed > awake + WAKE_GAP
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use qol_hotkeys::macos_keycode::PhysicalLayout;
    use serde_json::json;

    use super::*;
    use crate::config::RemapConfig;
    use crate::platform::engine::remap;
    use crate::platform::macos::layout::CharTable;

    #[derive(Clone, Default)]
    struct Fake {
        calls: Rc<RefCell<Vec<String>>>,
        probe: Rc<RefCell<Option<Probe>>>,
        cli_fails: Rc<std::cell::Cell<bool>>,
        system_keys: Rc<RefCell<Vec<DeviceModifiers>>>,
        modified: Rc<std::cell::Cell<Option<SystemTime>>>,
        notified: Rc<RefCell<Vec<String>>>,
    }

    impl Fake {
        fn ready(&self, pid: u32) {
            *self.probe.borrow_mut() = Some(Probe {
                availability: Availability::Ready,
                core_pid: Some(pid),
            });
        }

        fn missing(&self) {
            self.missing_with(None);
        }

        fn missing_with(&self, core_pid: Option<u32>) {
            *self.probe.borrow_mut() = Some(Probe {
                availability: Availability::Missing {
                    what: "Karabiner-Elements running".to_string(),
                    fix: "open it".to_string(),
                },
                core_pid,
            });
        }

        fn take(&self) -> Vec<String> {
            std::mem::take(&mut *self.calls.borrow_mut())
        }
    }

    impl Karabiner for Fake {
        fn probe(&self) -> Probe {
            self.probe.borrow().clone().expect("set a probe first")
        }

        fn sync(&self, compiled: &Compiled) -> Result<Synced> {
            let count = compiled.rule["manipulators"].as_array().map_or(0, Vec::len);
            self.calls.borrow_mut().push(format!("sync {count}"));
            Ok(Synced {
                document: json!({}),
                sidecar: Default::default(),
                profile: "Default profile".to_string(),
                changed: true,
                edited_by_hand: false,
                conflicts: Vec::new(),
            })
        }

        fn remove(&self) -> Result<()> {
            self.calls.borrow_mut().push("remove".to_string());
            Ok(())
        }

        fn set_active(&self, active: bool) -> Result<()> {
            self.calls.borrow_mut().push(format!("active {active}"));
            if self.cli_fails.get() {
                anyhow::bail!("karabiner_cli failed");
            }
            Ok(())
        }

        fn reset_variables(&self, active: bool) -> Result<()> {
            self.calls.borrow_mut().push(format!("reset {active}"));
            Ok(())
        }

        fn system_modifier_keys(&self) -> Vec<DeviceModifiers> {
            self.system_keys.borrow().clone()
        }

        fn config_modified(&self) -> Option<SystemTime> {
            self.modified.get()
        }

        fn notify(&self, title: &str, body: &str) {
            self.notified.borrow_mut().push(format!("{title}: {body}"));
        }
    }

    fn config(enabled: bool) -> ResolvedConfig {
        let raw: RemapConfig = serde_json::from_value(json!({
            "enabled": enabled,
            "key_rules": [{ "from_mods": ["ctrl"], "from_key": "c", "to_mods": ["cmd"], "to_key": "c" }]
        }))
        .unwrap();
        remap::resolve(&raw)
    }

    fn layout(id: &str) -> LayoutSnapshot {
        LayoutSnapshot {
            id: id.to_string(),
            table: CharTable::from_translation(|_, _, _| None),
            physical: PhysicalLayout::Ansi,
        }
    }

    const CHOSEN: KeyBackendChoice = KeyBackendChoice::KarabinerElements;

    #[test]
    fn choosing_karabiner_writes_the_rules_then_owns_the_keys_then_turns_them_on() {
        let fake = Fake::default();
        fake.ready(10);
        let input = InputState::default();
        let mut backend = Backend::new(fake.clone());

        backend.apply(CHOSEN, &config(true), &layout("us"), &input);

        assert_eq!(fake.take(), vec!["sync 1", "active true"]);
        assert_eq!(input.backend.get(), BackendId::KarabinerElements);
    }

    #[test]
    fn toggling_off_keeps_the_rules_and_turns_the_variable_off() {
        let fake = Fake::default();
        fake.ready(10);
        let input = InputState::default();
        let mut backend = Backend::new(fake.clone());
        backend.apply(CHOSEN, &config(true), &layout("us"), &input);
        fake.take();

        backend.apply(CHOSEN, &config(false), &layout("us"), &input);

        assert_eq!(fake.take(), vec!["sync 1", "active false"]);
        assert_eq!(input.backend.get(), BackendId::KarabinerElements);
    }

    #[test]
    fn switching_away_turns_off_before_handing_keys_back_then_removes() {
        let fake = Fake::default();
        fake.ready(10);
        let input = InputState::default();
        let mut backend = Backend::new(fake.clone());
        backend.apply(CHOSEN, &config(true), &layout("us"), &input);
        fake.take();

        backend.apply(
            KeyBackendChoice::EventTap,
            &config(true),
            &layout("us"),
            &input,
        );

        assert_eq!(fake.take(), vec!["active false", "remove"]);
        assert_eq!(input.backend.get(), BackendId::EventTap);
        backend.apply(
            KeyBackendChoice::EventTap,
            &config(true),
            &layout("us"),
            &input,
        );
        assert!(fake.take().is_empty());
    }

    #[test]
    fn a_daemon_started_on_another_backend_cleans_up_once() {
        let fake = Fake::default();
        fake.ready(10);
        let input = InputState::default();
        let mut backend = Backend::new(fake.clone());

        backend.apply(KeyBackendChoice::Auto, &config(true), &layout("us"), &input);
        backend.apply(KeyBackendChoice::Auto, &config(true), &layout("us"), &input);

        assert_eq!(fake.take(), vec!["active false", "remove"]);
        assert_eq!(input.backend.get(), BackendId::EventTap);
    }

    #[test]
    fn a_missing_karabiner_leaves_keys_on_the_tap_and_retries() {
        let fake = Fake::default();
        fake.missing();
        let input = InputState::default();
        let mut backend = Backend::new(fake.clone());
        let start = Instant::now();

        backend.apply(CHOSEN, &config(true), &layout("us"), &input);
        assert!(fake.take().is_empty());
        assert_eq!(input.backend.get(), BackendId::EventTap);

        fake.ready(10);
        backend.idle_at(
            &config(true),
            &layout("us"),
            &input,
            start,
            SystemTime::now(),
        );
        assert!(fake.take().is_empty(), "waits for the retry interval");
        backend.idle_at(
            &config(true),
            &layout("us"),
            &input,
            start + PROBE_INTERVAL * 2,
            SystemTime::now(),
        );
        assert_eq!(fake.take(), vec!["sync 1", "active true"]);
        assert_eq!(input.backend.get(), BackendId::KarabinerElements);
    }

    #[test]
    fn a_chosen_karabiner_that_stays_missing_toasts_once_after_the_grace() {
        let fake = Fake::default();
        fake.missing();
        let input = InputState::default();
        let mut backend = Backend::new(fake.clone());
        let start = Instant::now();
        backend.apply(CHOSEN, &config(true), &layout("us"), &input);

        let mut at = start;
        let mut toasts_by = Vec::new();
        while at < start + FALLBACK_GRACE * 3 {
            at += PROBE_INTERVAL;
            backend.idle_at(&config(true), &layout("us"), &input, at, SystemTime::now());
            toasts_by.push(fake.notified.borrow().len());
        }

        let grace_probes = (FALLBACK_GRACE.as_secs() / PROBE_INTERVAL.as_secs()) as usize;
        assert!(
            toasts_by[..grace_probes - 1]
                .iter()
                .all(|count| *count == 0),
            "{toasts_by:?}"
        );
        assert_eq!(toasts_by.last(), Some(&1), "{toasts_by:?}");
        let toast = fake.notified.borrow()[0].clone();
        assert!(toast.starts_with(FALLBACK_TITLE), "{toast}");
        assert!(toast.contains("open it"), "{toast}");
        assert_eq!(input.backend.get(), BackendId::EventTap);
    }

    #[test]
    fn karabiner_back_within_the_grace_never_toasts_and_a_later_loss_can() {
        let fake = Fake::default();
        fake.missing();
        let input = InputState::default();
        let mut backend = Backend::new(fake.clone());
        let start = Instant::now();
        backend.apply(CHOSEN, &config(true), &layout("us"), &input);
        fake.ready(10);
        backend.idle_at(
            &config(true),
            &layout("us"),
            &input,
            start + PROBE_INTERVAL * 2,
            SystemTime::now(),
        );
        assert_eq!(input.backend.get(), BackendId::KarabinerElements);
        assert!(fake.notified.borrow().is_empty());

        fake.missing();
        let lost = start + PROBE_INTERVAL * 4;
        backend.idle_at(
            &config(true),
            &layout("us"),
            &input,
            lost,
            SystemTime::now(),
        );
        assert!(fake.notified.borrow().is_empty());
        backend.idle_at(
            &config(true),
            &layout("us"),
            &input,
            lost + FALLBACK_GRACE + PROBE_INTERVAL,
            SystemTime::now(),
        );
        assert_eq!(fake.notified.borrow().len(), 1);
    }

    #[test]
    fn choosing_karabiner_again_starts_a_new_grace_and_can_toast_again() {
        let fake = Fake::default();
        fake.missing();
        let input = InputState::default();
        let mut backend = Backend::new(fake.clone());
        let start = Instant::now();
        backend.apply(CHOSEN, &config(true), &layout("us"), &input);
        let first = start + FALLBACK_GRACE + PROBE_INTERVAL * 2;
        backend.idle_at(
            &config(true),
            &layout("us"),
            &input,
            first,
            SystemTime::now(),
        );
        assert_eq!(fake.notified.borrow().len(), 1);

        backend.apply(
            KeyBackendChoice::EventTap,
            &config(true),
            &layout("us"),
            &input,
        );
        backend.apply(CHOSEN, &config(true), &layout("us"), &input);
        assert_eq!(
            fake.notified.borrow().len(),
            1,
            "no toast before the new grace"
        );

        let again = first + FALLBACK_GRACE + PROBE_INTERVAL * 2;
        backend.idle_at(
            &config(true),
            &layout("us"),
            &input,
            again,
            SystemTime::now(),
        );
        assert_eq!(fake.notified.borrow().len(), 2);
    }

    #[test]
    fn a_core_service_restart_sets_the_variable_again() {
        let fake = Fake::default();
        fake.ready(10);
        let input = InputState::default();
        let mut backend = Backend::new(fake.clone());
        let start = Instant::now();
        backend.apply(CHOSEN, &config(true), &layout("us"), &input);
        fake.take();

        fake.ready(11);
        backend.idle_at(
            &config(true),
            &layout("us"),
            &input,
            start + PROBE_INTERVAL * 2,
            SystemTime::now(),
        );
        assert_eq!(fake.take(), vec!["active true"]);
        backend.idle_at(
            &config(true),
            &layout("us"),
            &input,
            start + PROBE_INTERVAL * 4,
            SystemTime::now(),
        );
        assert!(fake.take().is_empty());
    }

    #[test]
    fn karabiner_going_away_hands_keys_back_to_the_tap() {
        let fake = Fake::default();
        fake.ready(10);
        let input = InputState::default();
        let mut backend = Backend::new(fake.clone());
        let start = Instant::now();
        backend.apply(CHOSEN, &config(true), &layout("us"), &input);
        fake.take();

        fake.missing();
        backend.idle_at(
            &config(true),
            &layout("us"),
            &input,
            start + PROBE_INTERVAL * 2,
            SystemTime::now(),
        );
        assert_eq!(input.backend.get(), BackendId::EventTap);
        assert!(fake.take().is_empty());
    }

    #[test]
    fn qol_hotkeys_are_written_while_active_and_kept_for_the_next_activation() {
        let fake = Fake::default();
        fake.ready(10);
        let input = InputState::default();
        let mut backend = Backend::new(fake.clone());
        let hotkeys = Hotkeys {
            relay: Some(std::path::PathBuf::from("/run/qol/relay.sock")),
            combos: vec![qol_runtime::hotkey_relay::HotkeyCombo {
                mods: vec![qol_runtime::hotkey_relay::HotkeyModifier::Alt],
                mac_keycode: qol_hotkeys::macos_keycode::TAB,
            }],
        };

        backend.follow_hotkeys(hotkeys.clone(), &config(true), &layout("us"));
        assert!(
            fake.take().is_empty(),
            "nothing is written before Karabiner-Elements is chosen"
        );

        backend.apply(CHOSEN, &config(true), &layout("us"), &input);
        assert_eq!(fake.take(), vec!["sync 11", "active true"]);

        backend.follow_hotkeys(hotkeys, &config(true), &layout("us"));
        assert!(fake.take().is_empty(), "unchanged hotkeys rewrite nothing");

        backend.follow_hotkeys(Hotkeys::default(), &config(true), &layout("us"));
        assert_eq!(fake.take(), vec!["sync 1", "active true"]);
    }

    #[test]
    fn the_relay_holds_the_hotkey_lease_only_while_karabiner_remaps_with_the_variable_on() {
        let fake = Fake::default();
        fake.ready(10);
        let input = InputState::default();
        let mut backend = Backend::new(fake.clone());
        let relay = std::path::PathBuf::from("/run/qol/relay.sock");
        let alt_tab = qol_runtime::hotkey_relay::HotkeyCombo {
            mods: vec![qol_runtime::hotkey_relay::HotkeyModifier::Alt],
            mac_keycode: qol_hotkeys::macos_keycode::TAB,
        };
        backend.follow_hotkeys(
            Hotkeys {
                relay: Some(relay.clone()),
                combos: vec![alt_tab],
            },
            &config(true),
            &layout("us"),
        );
        let leased = |backend: &Backend<Fake>| {
            backend
                .lease(PhysicalLayout::Ansi)
                .map(|(path, lease)| (path, lease.lease, lease.unrelayed))
        };

        assert_eq!(leased(&backend), Some((relay.clone(), false, Vec::new())));

        backend.apply(CHOSEN, &config(true), &layout("us"), &input);
        assert_eq!(leased(&backend), Some((relay.clone(), true, Vec::new())));

        backend.apply(CHOSEN, &config(false), &layout("us"), &input);
        assert_eq!(leased(&backend), Some((relay.clone(), false, Vec::new())));

        backend.stop();
        assert_eq!(leased(&backend), Some((relay, false, Vec::new())));

        backend.follow_hotkeys(Hotkeys::default(), &config(true), &layout("us"));
        assert_eq!(leased(&backend), None);
    }

    #[test]
    fn a_layout_change_recompiles() {
        let fake = Fake::default();
        fake.ready(10);
        let input = InputState::default();
        let mut backend = Backend::new(fake.clone());
        let start = Instant::now();
        backend.apply(CHOSEN, &config(true), &layout("us"), &input);
        fake.take();

        backend.idle_at(
            &config(true),
            &layout("danish"),
            &input,
            start,
            SystemTime::now(),
        );
        assert_eq!(fake.take(), vec!["sync 1", "active true"]);
        backend.idle_at(
            &config(true),
            &layout("danish"),
            &input,
            start,
            SystemTime::now(),
        );
        assert!(fake.take().is_empty());
    }

    #[test]
    fn stopping_the_daemon_turns_the_variable_off() {
        let fake = Fake::default();
        fake.ready(10);
        let input = InputState::default();
        let mut backend = Backend::new(fake.clone());
        backend.apply(CHOSEN, &config(true), &layout("us"), &input);
        fake.take();

        backend.stop();
        assert_eq!(fake.take(), vec!["active false"]);
    }

    #[test]
    fn karabiner_still_running_but_not_ready_turns_the_variable_off_on_fallback() {
        let fake = Fake::default();
        fake.ready(10);
        let input = InputState::default();
        let mut backend = Backend::new(fake.clone());
        let start = Instant::now();
        backend.apply(CHOSEN, &config(true), &layout("us"), &input);
        fake.take();

        fake.missing_with(Some(10));
        backend.idle_at(
            &config(true),
            &layout("us"),
            &input,
            start + PROBE_INTERVAL * 2,
            SystemTime::now(),
        );
        assert_eq!(fake.take(), vec!["active false"]);
        assert_eq!(input.backend.get(), BackendId::EventTap);

        backend.apply(
            KeyBackendChoice::EventTap,
            &config(true),
            &layout("us"),
            &input,
        );
        assert_eq!(fake.take(), vec!["active false", "remove"]);
    }

    #[test]
    fn a_failed_variable_keeps_keys_on_the_tap_and_retries() {
        let fake = Fake::default();
        fake.ready(10);
        fake.cli_fails.set(true);
        let input = InputState::default();
        let mut backend = Backend::new(fake.clone());
        let start = Instant::now();

        backend.apply(CHOSEN, &config(true), &layout("us"), &input);
        assert_eq!(fake.take(), vec!["sync 1", "active true"]);
        assert_eq!(input.backend.get(), BackendId::EventTap);

        fake.cli_fails.set(false);
        backend.idle_at(
            &config(true),
            &layout("us"),
            &input,
            start + PROBE_INTERVAL * 2,
            SystemTime::now(),
        );
        assert_eq!(fake.take(), vec!["sync 1", "active true"]);
        assert_eq!(input.backend.get(), BackendId::KarabinerElements);
    }

    #[test]
    fn a_failed_toggle_is_retried_on_the_next_idle() {
        let fake = Fake::default();
        fake.ready(10);
        let input = InputState::default();
        let mut backend = Backend::new(fake.clone());
        let start = Instant::now();
        backend.apply(CHOSEN, &config(true), &layout("us"), &input);
        fake.take();

        fake.cli_fails.set(true);
        backend.apply(CHOSEN, &config(false), &layout("us"), &input);
        fake.take();
        fake.cli_fails.set(false);
        backend.idle_at(
            &config(false),
            &layout("us"),
            &input,
            start,
            SystemTime::now(),
        );
        assert_eq!(fake.take(), vec!["sync 1", "active false"]);
        backend.idle_at(
            &config(false),
            &layout("us"),
            &input,
            start,
            SystemTime::now(),
        );
        assert!(fake.take().is_empty());
    }

    #[test]
    fn changed_system_settings_modifier_keys_are_written_again() {
        let fake = Fake::default();
        fake.ready(10);
        let input = InputState::default();
        let mut backend = Backend::new(fake.clone());
        let start = Instant::now();
        backend.apply(CHOSEN, &config(true), &layout("us"), &input);
        fake.take();

        backend.idle_at(
            &config(true),
            &layout("us"),
            &input,
            start + PROBE_INTERVAL * 2,
            SystemTime::now(),
        );
        assert!(fake.take().is_empty());

        *fake.system_keys.borrow_mut() = vec![DeviceModifiers {
            identifiers: json!({ "is_keyboard": true }),
            simple_modifications: vec![json!({
                "from": { "key_code": "left_command" },
                "to": [{ "key_code": "left_option" }]
            })],
        }];
        backend.idle_at(
            &config(true),
            &layout("us"),
            &input,
            start + PROBE_INTERVAL * 4,
            SystemTime::now(),
        );
        assert_eq!(fake.take(), vec!["sync 1", "active true"]);
        backend.idle_at(
            &config(true),
            &layout("us"),
            &input,
            start + PROBE_INTERVAL * 6,
            SystemTime::now(),
        );
        assert!(fake.take().is_empty());
    }

    #[test]
    fn a_karabiner_json_reload_gets_the_variable_set_again_once_it_settles() {
        let fake = Fake::default();
        fake.ready(10);
        let input = InputState::default();
        let mut backend = Backend::new(fake.clone());
        let start = Instant::now();
        let tick = |backend: &mut Backend<Fake>, n: u32| {
            backend.idle_at(
                &config(true),
                &layout("us"),
                &input,
                start + PROBE_INTERVAL * n,
                SystemTime::now(),
            );
        };
        backend.apply(CHOSEN, &config(true), &layout("us"), &input);
        fake.take();

        fake.modified
            .set(Some(SystemTime::now() + Duration::from_secs(3600)));
        tick(&mut backend, 2);
        assert_eq!(fake.take(), vec!["active true"]);
        tick(&mut backend, 4);
        assert_eq!(
            fake.take(),
            vec!["active true"],
            "not settled yet, so it is set again"
        );

        fake.modified.set(Some(SystemTime::UNIX_EPOCH));
        tick(&mut backend, 6);
        assert_eq!(fake.take(), vec!["active true"]);
        tick(&mut backend, 8);
        assert!(fake.take().is_empty());
    }

    #[test]
    fn waking_from_sleep_sets_the_active_variable_on_every_probe_of_the_wake_window() {
        let fake = Fake::default();
        fake.ready(10);
        let input = InputState::default();
        let mut backend = Backend::new(fake.clone());
        let start = Instant::now();
        let wall = SystemTime::now();
        let tick = |backend: &mut Backend<Fake>, n: u32, slept: Duration| {
            backend.idle_at(
                &config(true),
                &layout("us"),
                &input,
                start + PROBE_INTERVAL * n,
                wall + PROBE_INTERVAL * n + slept,
            );
        };
        backend.apply(CHOSEN, &config(true), &layout("us"), &input);
        fake.take();

        tick(&mut backend, 1, Duration::ZERO);
        tick(&mut backend, 2, Duration::ZERO);
        assert!(fake.take().is_empty());

        let night = Duration::from_secs(8 * 3600);
        let window = WAKE_WINDOW.as_secs() as u32 / PROBE_INTERVAL.as_secs() as u32;
        tick(&mut backend, 2, night);
        assert_eq!(fake.take(), vec!["reset true"], "reset right at wake");
        for n in 3..2 + window {
            tick(&mut backend, n, night);
        }
        let mut expected = vec!["reset true"; WAKE_RESETS as usize - 1];
        expected.resize(window as usize - 1, "active true");
        assert_eq!(
            fake.take(),
            expected,
            "held keys are cleared only at first, the active variable until the window closes"
        );
        tick(&mut backend, 2 + window, night);
        tick(&mut backend, 3 + window, night);
        assert!(fake.take().is_empty());
    }

    #[test]
    fn a_dark_wake_before_the_real_wake_leaves_the_real_wake_its_own_window() {
        let fake = Fake::default();
        fake.ready(10);
        let input = InputState::default();
        let mut backend = Backend::new(fake.clone());
        let start = Instant::now();
        let wall = SystemTime::now();
        backend.apply(CHOSEN, &config(true), &layout("us"), &input);
        let at = |backend: &mut Backend<Fake>, awake: Duration, asleep: Duration| {
            backend.idle_at(
                &config(true),
                &layout("us"),
                &input,
                start + awake,
                wall + awake + asleep,
            );
        };
        at(&mut backend, PROBE_INTERVAL, Duration::ZERO);
        fake.take();

        let dark = Duration::from_secs(8 * 3600);
        let mut awake = PROBE_INTERVAL;
        while awake < PROBE_INTERVAL + WAKE_WINDOW + PROBE_INTERVAL * 2 {
            awake += PROBE_INTERVAL;
            at(&mut backend, awake, dark);
        }
        assert!(!fake.take().is_empty(), "the dark wake resets too");
        at(&mut backend, awake + PROBE_INTERVAL, dark);
        assert!(fake.take().is_empty(), "the dark wake window closed");

        let real = dark + Duration::from_secs(120);
        at(&mut backend, awake + PROBE_INTERVAL * 2, real);
        assert_eq!(
            fake.take(),
            vec!["reset true"],
            "the real wake resets again"
        );
        at(&mut backend, awake + PROBE_INTERVAL * 3, real);
        assert_eq!(fake.take(), vec!["reset true"]);
    }

    #[test]
    fn only_a_wall_clock_far_ahead_of_uptime_counts_as_sleep() {
        let then = Instant::now();
        let wall = SystemTime::now();
        let later = then + Duration::from_secs(60);
        assert!(!slept(then, wall, later, wall + Duration::from_secs(60)));
        assert!(!slept(then, wall, later, wall + Duration::from_secs(65)));
        assert!(!slept(then, wall, later, wall - Duration::from_secs(3600)));
        assert!(slept(then, wall, later, wall + Duration::from_secs(600)));
        assert!(slept(then, wall, then, wall + Duration::from_secs(11)));
    }

    #[test]
    fn a_canary_report_while_active_sets_the_variables_again() {
        let fake = Fake::default();
        fake.ready(10);
        let input = InputState::default();
        let mut backend = Backend::new(fake.clone());
        backend.apply(CHOSEN, &config(true), &layout("us"), &input);
        fake.take();
        let start = Instant::now();

        backend.restore_at(&config(true), start);
        assert_eq!(fake.take(), vec!["reset true"]);

        backend.restore_at(&config(true), start + RESTORE_GAP / 2);
        assert!(fake.take().is_empty(), "a burst of reports restores once");

        backend.restore_at(&config(true), start + RESTORE_GAP);
        assert_eq!(fake.take(), vec!["reset true"], "a later report retries");
    }

    #[test]
    fn a_canary_report_is_ignored_unless_karabiner_is_active() {
        let fake = Fake::default();
        fake.missing();
        let input = InputState::default();
        let mut backend = Backend::new(fake.clone());

        backend.restore_at(&config(true), Instant::now());
        backend.apply(CHOSEN, &config(true), &layout("us"), &input);
        fake.take();
        backend.restore_at(&config(true), Instant::now());

        assert!(fake.take().is_empty());
    }

    #[test]
    fn the_canary_rules_go_first_when_the_backend_has_an_endpoint() {
        let fake = Fake::default();
        fake.ready(10);
        let mut backend = Backend::new(fake.clone());
        assert!(!rules_mention_canary(&backend));
        backend.set_canary(Some(PathBuf::from("/run/qol/canary.sock")));
        assert!(rules_mention_canary(&backend));
    }

    fn rules_mention_canary(backend: &Backend<Fake>) -> bool {
        let compiled = backend.compile(&config(true), &layout("us"));
        compiled.rule["manipulators"][0]["conditions"][0]["name"] == compile::KNOWN_VARIABLE
    }
}
