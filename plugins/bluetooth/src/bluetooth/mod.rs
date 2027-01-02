use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use serde::Serialize;

use anyhow::{bail, Result};
use qol_device_kind::DeviceKind;
use qol_runtime::protocol::Told;
use qol_runtime::{could_not, no, CouldNot};

pub mod daemon;
pub mod find;
pub mod retry;

pub use daemon::{DaemonAction, DaemonHooks, DaemonReply};
pub use find::nearby_payload;

pub const SEARCH_WINDOW: Duration = Duration::from_secs(60);

const UUID_GROUP_LENGTHS: [usize; 5] = [8, 4, 4, 4, 12];
const SYSTEM_BLUETOOTH_SETTINGS: &str = "the system Bluetooth settings";
const UNKNOWN_DEVICE_KIND: &str = "Device";

pub fn normalize_address(value: &str) -> Result<String> {
    Ok(qol_bluetooth_control::normalize_address(value)?)
}

pub fn low_energy_identifier(value: &str) -> Option<String> {
    let value = value.trim();
    let grouped = value.split('-').map(str::len).eq(UUID_GROUP_LENGTHS);
    let hex = value
        .chars()
        .all(|character| character == '-' || character.is_ascii_hexdigit());
    (grouped && hex).then(|| value.to_ascii_uppercase())
}

pub fn device_address(value: &str, capabilities: BackendCapabilities) -> Result<String> {
    let error = match normalize_address(value) {
        Ok(address) => return Ok(address),
        Err(error) => error,
    };
    let (Some(settings), Some(identifier)) =
        (capabilities.settings_pairing, low_energy_identifier(value))
    else {
        return Err(error);
    };
    if capabilities.pairs_low_energy {
        bail!(
            "{identifier} is a Bluetooth LE device this computer reports only by identifier, so qol can pair it but not connect or remove it; once paired it is listed by its address"
        )
    }
    bail!(
        "{identifier} is a Bluetooth LE device this computer reports only by identifier, so qol cannot pair, connect or remove it; pair it in {settings}"
    )
}

pub fn pair_address(value: &str, capabilities: BackendCapabilities) -> Result<String> {
    match low_energy_identifier(value) {
        Some(identifier) if capabilities.pairs_low_energy => Ok(identifier),
        _ => device_address(value, capabilities),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Pairing {
    Backend,
    SystemSettings,
}

impl Pairing {
    fn is_backend(&self) -> bool {
        *self == Self::Backend
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DeviceInfo {
    pub address: String,
    pub alias: String,
    pub paired: bool,
    pub trusted: bool,
    pub connected: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio_connected: Option<bool>,
    pub services_resolved: bool,
    pub icon: Option<String>,
    pub class: Option<u32>,
    pub uuids: Vec<String>,
    pub rssi: Option<i16>,
    #[serde(skip_serializing_if = "Pairing::is_backend")]
    pub pairing: Pairing,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DeviceOption {
    pub value: String,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub picture: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BackendCapabilities {
    pub separate_trust_flag: bool,
    pub audio_reclaim: bool,
    pub settings_pairing: Option<&'static str>,
    pub settings_pane: Option<&'static str>,
    pub pairs_low_energy: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdapterInfo {
    pub name: String,
    pub address: String,
    pub paired_count: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceActionState {
    pub address: String,
    pub intent: DeviceIntent,
    pub status: String,
    pub pending: bool,
}

pub fn forget_failed_pair(action: &mut Option<DeviceActionState>) {
    action.take_if(|action| !action.pending && action.intent == DeviceIntent::Pair);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceIntent {
    Pair,
    Connect,
    Disconnect,
    Remove,
    Trust(bool),
}

impl DeviceIntent {
    pub fn pending_status(self) -> &'static str {
        match self {
            Self::Pair => "Pairing",
            Self::Connect => "Connecting",
            Self::Disconnect => "Disconnecting",
            Self::Remove => "Removing",
            Self::Trust(true) => "Trusting",
            Self::Trust(false) => "Removing trust",
        }
    }

    fn reached_by(self, device: &DeviceInfo) -> bool {
        match self {
            Self::Pair => device.paired,
            Self::Connect => device.connected,
            Self::Disconnect => !device.connected,
            Self::Remove => !device.paired && !device.trusted,
            Self::Trust(trusted) => device.trusted == trusted,
        }
    }
}

const AUDIO_MAJOR_CLASS: u32 = 0x0400;
const MAJOR_CLASS_MASK: u32 = 0x1f00;
const AUDIO_SINK_UUID: &str = "0000110b-0000-1000-8000-00805f9b34fb";

pub fn is_audio_device(device: &DeviceInfo) -> bool {
    device
        .icon
        .as_deref()
        .is_some_and(|icon| icon.starts_with("audio-"))
        || has_audio_class(device)
}

pub fn has_audio_class(device: &DeviceInfo) -> bool {
    device
        .class
        .is_some_and(|class| class & MAJOR_CLASS_MASK == AUDIO_MAJOR_CLASS)
}

pub fn supports_audio_sink(device: &DeviceInfo) -> bool {
    device.uuids.iter().any(|uuid| uuid == AUDIO_SINK_UUID)
}

pub fn audio_profile_repairable(device: &DeviceInfo) -> bool {
    device.services_resolved && supports_audio_sink(device)
}

pub fn audio_output_degraded(active_profile: Option<&str>) -> bool {
    active_profile.is_some_and(|profile| !profile.starts_with("a2dp-sink"))
}

pub fn connection_ready(device: &DeviceInfo) -> bool {
    if !device.connected {
        return false;
    }
    if !is_audio_device(device) {
        return true;
    }
    device
        .audio_connected
        .unwrap_or_else(|| supports_audio_sink(device))
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DiscoveryState {
    searching: bool,
    addresses: HashSet<String>,
    devices: HashMap<String, DeviceInfo>,
    claimed: HashSet<String>,
    started: Option<Instant>,
    ended: Option<Instant>,
}

impl DiscoveryState {
    pub fn start(&mut self) {
        self.addresses.clear();
        self.devices.clear();
        self.claimed.clear();
        self.searching = true;
        self.started = Some(Instant::now());
        self.ended = None;
    }

    pub fn request(&mut self) {
        if !self.searching {
            self.started = Some(Instant::now());
            self.ended = None;
        }
        self.searching = true;
    }

    pub fn stop(&mut self) {
        self.finish();
    }

    pub fn reset(&mut self) {
        self.finish();
        self.addresses.clear();
        self.devices.clear();
        self.claimed.clear();
    }

    fn finish(&mut self) {
        if self.searching {
            self.ended = Some(Instant::now());
        }
        self.searching = false;
    }

    pub fn claim(&mut self, address: &str) {
        if self.addresses.contains(address) {
            self.claimed.insert(address.to_string());
        }
    }

    pub fn record(&mut self, address: impl Into<String>) {
        self.addresses.insert(address.into());
    }

    pub fn record_device(&mut self, device: DeviceInfo) {
        self.addresses.insert(device.address.clone());
        self.devices.insert(device.address.clone(), device);
    }

    pub fn replace_devices(&mut self, devices: impl IntoIterator<Item = DeviceInfo>) {
        self.devices = devices
            .into_iter()
            .map(|device| (device.address.clone(), device))
            .collect();
        self.addresses = self.devices.keys().cloned().collect();
    }

    pub fn settle_pairing(&mut self, found_as: &str, paired: DeviceInfo) {
        if let Some(found) = self.devices.get_mut(found_as) {
            *found = DeviceInfo {
                address: found_as.to_string(),
                ..paired
            };
        }
    }

    pub fn remove(&mut self, address: &str) {
        self.addresses.remove(address);
        self.devices.remove(address);
    }

    pub fn searching(&self) -> bool {
        self.searching
    }

    pub fn discovered_count(&self) -> usize {
        self.addresses.len()
    }

    pub fn contains(&self, address: &str) -> bool {
        self.addresses.contains(address)
    }

    pub fn device(&self, address: &str) -> Option<DeviceInfo> {
        self.devices.get(address).cloned()
    }
}

pub(crate) const RECONNECT_ATTEMPT: &str = "reconnect Bluetooth devices";
pub(crate) const SEARCH_ATTEMPT: &str = "search for Bluetooth devices";

pub(crate) fn power_attempt(powered: bool) -> &'static str {
    if powered {
        "turn Bluetooth on"
    } else {
        "turn Bluetooth off"
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReconnectSelection {
    Managed,
    Trusted,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ReconnectFailure {
    pub address: String,
    pub alias: String,
    pub error: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct ReconnectReport {
    pub connected: Vec<DeviceInfo>,
    pub already_connected: Vec<DeviceInfo>,
    pub failures: Vec<ReconnectFailure>,
}

pub(crate) fn search_stopped(was_searching: bool) -> Told {
    if was_searching {
        return Told::done();
    }
    Told::nothing("Bluetooth was not searching")
}

impl ReconnectReport {
    pub(crate) fn ended(&self) -> Result<Told, CouldNot> {
        if let Some(failure) = self.unanswered() {
            return Err(failure);
        }
        if let [device] = self.connected.as_slice() {
            return Ok(Told::says(format!("Reconnected {}", device.alias)));
        }
        if !self.connected.is_empty() {
            let count = self.connected.len();
            return Ok(Told::says(format!("Reconnected {count} devices")));
        }
        if !self.already_connected.is_empty() {
            return Ok(Told::nothing("Already connected"));
        }
        Ok(Told::nothing(no("devices to reconnect").to_string()))
    }

    fn unanswered(&self) -> Option<CouldNot> {
        let answered = !self.connected.is_empty() || !self.already_connected.is_empty();
        if answered || self.failures.is_empty() {
            return None;
        }
        Some(
            could_not(RECONNECT_ATTEMPT)
                .because("No device answered. Check that they are on and nearby"),
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AdapterHealth {
    pub name: String,
    pub address: String,
    pub powered: bool,
}

pub fn device_order(left: &DeviceInfo, right: &DeviceInfo) -> Ordering {
    right
        .connected
        .cmp(&left.connected)
        .then_with(|| right.paired.cmp(&left.paired))
        .then_with(|| right.rssi.cmp(&left.rssi))
        .then_with(|| left.alias.to_lowercase().cmp(&right.alias.to_lowercase()))
        .then_with(|| left.address.cmp(&right.address))
}

fn resting_status(
    device: &DeviceInfo,
    ready: bool,
    audio: bool,
    capabilities: BackendCapabilities,
) -> Cow<'static, str> {
    match device.pairing {
        Pairing::SystemSettings => Cow::Owned(format!(
            "Pair in {}",
            capabilities
                .settings_pairing
                .unwrap_or(SYSTEM_BLUETOOTH_SETTINGS)
        )),
        Pairing::Backend if ready => Cow::Borrowed("Connected"),
        Pairing::Backend if device.connected && audio => Cow::Borrowed("Connected without audio"),
        Pairing::Backend => Cow::Borrowed("Not connected"),
    }
}

pub fn devices_payload(
    devices: &[DeviceInfo],
    managed_devices: &[String],
    discovery: &DiscoveryState,
    action: Option<&DeviceActionState>,
    capabilities: BackendCapabilities,
) -> serde_json::Value {
    let managed = managed_devices
        .iter()
        .filter_map(|address| normalize_address(address).ok())
        .collect::<HashSet<_>>();
    let mut visible = devices
        .iter()
        .filter(|device| device.paired || device.trusted || device.connected)
        .collect::<Vec<_>>();
    visible.sort_by(|left, right| device_order(left, right));
    let connected_count = visible.iter().filter(|device| device.connected).count();
    let ready_count = visible
        .iter()
        .filter(|device| connection_ready(device))
        .count();
    let paired_count = visible.iter().filter(|device| device.paired).count();
    let items = visible
        .iter()
        .map(|device| {
            let ready = connection_ready(device);
            let audio = is_audio_device(device);
            let device_action = action.filter(|action| {
                action.address == device.address
                    && (action.pending || !action.intent.reached_by(device))
            });
            let action_pending = device_action.is_some_and(|action| action.pending);
            let device_status = resting_status(device, ready, audio, capabilities);
            let signal = device
                .rssi
                .map(|rssi| format!("{rssi} dBm"))
                .unwrap_or_else(|| "Signal unknown".into());
            let status = device_action
                .map(|action| action.status.as_str())
                .unwrap_or(device_status.as_ref());
            let action_failed = device_action.is_some_and(|action| !action.pending);
            let accent = if action_failed {
                "danger"
            } else if device.connected && audio && !ready {
                "warning"
            } else if device.connected {
                "success"
            } else if device.paired {
                "accent"
            } else {
                "muted"
            };
            let badge = if action_pending {
                "Working"
            } else if action_failed {
                "Needs attention"
            } else {
                device_status.as_ref()
            };
            let detail = if device_action.is_some() {
                format!("{status} · {signal} · {}", device.address)
            } else {
                format!("{signal} · {}", device.address)
            };
            serde_json::json!({
                "accent": accent,
                "address": device.address,
                "action_pending": action_pending,
                "audio": audio,
                "badge": badge,
                "badge_tone": accent,
                "can_connect": device.paired && !ready,
                "can_disconnect": device.connected,
                "can_pair": !device.paired && device.pairing == Pairing::Backend,
                "can_reclaim": capabilities.audio_reclaim && ready && audio,
                "can_remove": device.paired || device.trusted,
                "can_trust": capabilities.separate_trust_flag && device.paired && !device.trusted,
                "can_untrust": capabilities.separate_trust_flag && device.trusted,
                "connected": device.connected,
                "detail": detail,
                "kind": find::device_kind(device).map_or(UNKNOWN_DEVICE_KIND, DeviceKind::word),
                "managed": managed.contains(&device.address),
                "name": device.alias,
                "paired": device.paired,
                "rssi": device.rssi,
                "ready": ready,
                "services_resolved": device.services_resolved,
                "signal": signal,
                "status": status,
                "trusted": device.trusted,
                "uuids": device.uuids,
            })
        })
        .collect::<Vec<_>>();
    serde_json::json!({
        "connected_count": connected_count,
        "count": items.len(),
        "items": items,
        "paired_count": paired_count,
        "ready_count": ready_count,
        "searching": discovery.searching(),
    })
}

pub fn managed_device_options(devices: &[DeviceInfo]) -> Vec<DeviceOption> {
    let mut paired = devices
        .iter()
        .filter(|device| device.paired)
        .collect::<Vec<_>>();
    paired.sort_by(|left, right| {
        left.alias
            .to_lowercase()
            .cmp(&right.alias.to_lowercase())
            .then_with(|| left.address.cmp(&right.address))
    });
    paired
        .into_iter()
        .map(|device| DeviceOption {
            value: device.address.clone(),
            label: format!("{} · {}", device.alias, device.address),
            picture: find::device_kind(device)
                .and_then(DeviceKind::picture)
                .map(str::to_string),
        })
        .collect()
}

pub fn adapter_options(adapters: &[AdapterInfo]) -> Vec<DeviceOption> {
    let mut sorted = adapters.iter().collect::<Vec<_>>();
    sorted.sort_by(|left, right| {
        left.name
            .cmp(&right.name)
            .then_with(|| left.address.cmp(&right.address))
    });
    let mut options = vec![DeviceOption {
        value: String::new(),
        label: "Automatic · system default".to_string(),
        picture: Some("adapter-auto".to_string()),
    }];
    options.extend(sorted.into_iter().map(|adapter| DeviceOption {
        value: adapter.address.clone(),
        label: format!(
            "{} · {} · {} paired",
            adapter.name, adapter.address, adapter.paired_count
        ),
        picture: Some("adapter-chip".to_string()),
    }));
    options
}

pub fn search_status_payload(discovery: &DiscoveryState) -> serde_json::Value {
    serde_json::json!({
        "discovered_count": discovery.discovered_count(),
        "searching": discovery.searching(),
        "state": if discovery.searching() { "searching" } else { "idle" },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn failed_reconnect() -> ReconnectReport {
        ReconnectReport {
            failures: vec![ReconnectFailure {
                address: "AA:BB:CC:DD:EE:FF".into(),
                alias: "Headphones".into(),
                error: "le-connection-abort-by-local".into(),
            }],
            ..ReconnectReport::default()
        }
    }

    #[test]
    fn a_reconnect_tells_only_when_no_device_answered() {
        let told = failed_reconnect().unanswered().map(|told| told.to_string());
        assert_eq!(
            told.as_deref(),
            Some(
                "Could not reconnect Bluetooth devices. No device answered. \
                 Check that they are on and nearby."
            )
        );
        assert_eq!(ReconnectReport::default().unanswered(), None);
        let partly = ReconnectReport {
            connected: vec![low_energy_device("AA", "Speaker", None)],
            ..failed_reconnect()
        };
        assert_eq!(partly.unanswered(), None);
    }

    const TRUST_CAPABLE: BackendCapabilities = BackendCapabilities {
        separate_trust_flag: true,
        audio_reclaim: false,
        settings_pairing: None,
        settings_pane: None,
        pairs_low_energy: false,
    };
    const TRUST_FREE: BackendCapabilities = BackendCapabilities {
        separate_trust_flag: false,
        audio_reclaim: false,
        settings_pairing: None,
        settings_pane: None,
        pairs_low_energy: false,
    };
    const SETTINGS_PAIRED: BackendCapabilities = BackendCapabilities {
        separate_trust_flag: false,
        audio_reclaim: false,
        settings_pairing: Some("System Settings"),
        settings_pane: None,
        pairs_low_energy: false,
    };
    const LIFT: &str = "31CAE991-2662-5D9B-D7B9-8CE2CD5FF04C";

    #[test]
    fn address_normalization_accepts_only_six_hex_octets() {
        let cases = [
            ("aa:bb:cc:dd:ee:ff", Some("AA:BB:CC:DD:EE:FF")),
            (" 01:23:45:67:89:ab ", Some("01:23:45:67:89:AB")),
            ("AA-BB-CC-DD-EE-FF", None),
            ("AA:BB:CC:DD:EE", None),
            ("AA:BB:CC:DD:EE:GG", None),
            ("A:BB:CC:DD:EE:FF", None),
            ("", None),
        ];
        for (input, expected) in cases {
            assert_eq!(
                normalize_address(input).ok().as_deref(),
                expected,
                "input={input:?}"
            );
        }
    }

    #[test]
    fn devices_payload_keeps_paired_devices_and_leaves_found_ones_to_find_devices() {
        let devices = [
            device("04", "Old Device", false, false, false, None),
            device("03", "Nearby Speaker", false, false, false, Some(-42)),
            device("02", "Luna 2", true, true, false, None),
            device("01", "Alpha", true, true, true, Some(-30)),
        ];
        let mut discovery = DiscoveryState::default();
        discovery.start();
        discovery.record("AA:BB:CC:DD:EE:03");
        let payload = devices_payload(
            &devices,
            &["AA:BB:CC:DD:EE:01".into(), "not-an-address".into()],
            &discovery,
            None,
            TRUST_CAPABLE,
        );
        assert_eq!(
            payload,
            serde_json::json!({
                "connected_count": 1,
                "count": 2,
                "items": [
                    {
                        "accent": "success",
                        "address": "AA:BB:CC:DD:EE:01",
                        "action_pending": false,
                        "audio": false,
                        "badge": "Connected",
                        "badge_tone": "success",
                        "can_connect": false,
                        "can_disconnect": true,
                        "can_pair": false,
                        "can_reclaim": false,
                        "can_remove": true,
                        "can_trust": false,
                        "can_untrust": true,
                        "connected": true,
                        "detail": "-30 dBm · AA:BB:CC:DD:EE:01",
                        "kind": "Device",
                        "managed": true,
                        "name": "Alpha",
                        "paired": true,
                        "ready": true,
                        "rssi": -30,
                        "services_resolved": true,
                        "signal": "-30 dBm",
                        "status": "Connected",
                        "trusted": true,
                        "uuids": [],
                    },
                    {
                        "accent": "accent",
                        "address": "AA:BB:CC:DD:EE:02",
                        "action_pending": false,
                        "audio": false,
                        "badge": "Not connected",
                        "badge_tone": "accent",
                        "can_connect": true,
                        "can_disconnect": false,
                        "can_pair": false,
                        "can_reclaim": false,
                        "can_remove": true,
                        "can_trust": false,
                        "can_untrust": true,
                        "connected": false,
                        "detail": "Signal unknown · AA:BB:CC:DD:EE:02",
                        "kind": "Device",
                        "managed": false,
                        "name": "Luna 2",
                        "paired": true,
                        "ready": false,
                        "rssi": null,
                        "services_resolved": false,
                        "signal": "Signal unknown",
                        "status": "Not connected",
                        "trusted": true,
                        "uuids": [],
                    },
                ],
                "paired_count": 2,
                "ready_count": 1,
                "searching": true,
            })
        );
    }

    #[test]
    fn managed_device_options_include_only_paired_devices() {
        let devices = [
            device("03", "Nearby Speaker", false, false, false, Some(-42)),
            device("02", "Luna 2", true, true, false, None),
            device("01", "Alpha", true, true, true, Some(-30)),
        ];

        assert_eq!(
            managed_device_options(&devices),
            vec![
                DeviceOption {
                    value: "AA:BB:CC:DD:EE:01".into(),
                    label: "Alpha · AA:BB:CC:DD:EE:01".into(),
                    picture: None,
                },
                DeviceOption {
                    value: "AA:BB:CC:DD:EE:02".into(),
                    label: "Luna 2 · AA:BB:CC:DD:EE:02".into(),
                    picture: None,
                },
            ]
        );
    }

    #[test]
    fn adapter_options_lead_with_automatic_and_sort_by_name() {
        let adapters = [
            AdapterInfo {
                name: "hci1".into(),
                address: "AA:BB:CC:DD:EE:02".into(),
                paired_count: 3,
            },
            AdapterInfo {
                name: "hci0".into(),
                address: "AA:BB:CC:DD:EE:01".into(),
                paired_count: 0,
            },
        ];

        assert_eq!(
            adapter_options(&adapters),
            vec![
                DeviceOption {
                    value: "".into(),
                    label: "Automatic · system default".into(),
                    picture: Some("adapter-auto".into()),
                },
                DeviceOption {
                    value: "AA:BB:CC:DD:EE:01".into(),
                    label: "hci0 · AA:BB:CC:DD:EE:01 · 0 paired".into(),
                    picture: Some("adapter-chip".into()),
                },
                DeviceOption {
                    value: "AA:BB:CC:DD:EE:02".into(),
                    label: "hci1 · AA:BB:CC:DD:EE:02 · 3 paired".into(),
                    picture: Some("adapter-chip".into()),
                },
            ]
        );
    }

    #[test]
    fn devices_payload_keeps_a_pending_action_visible_with_its_stable_action_label() {
        let devices = [device("03", "Luna 2", true, true, false, Some(-42))];
        let discovery = DiscoveryState::default();
        let action = DeviceActionState {
            address: "AA:BB:CC:DD:EE:03".into(),
            intent: DeviceIntent::Connect,
            status: "Connecting".into(),
            pending: true,
        };
        let payload = devices_payload(&devices, &[], &discovery, Some(&action), TRUST_CAPABLE);
        let item = &payload["items"][0];
        assert_eq!(item["status"], "Connecting");
        assert_eq!(item["action_pending"], true);
        assert_eq!(item["can_pair"], false);
        assert_eq!(item["can_remove"], true);
    }

    #[test]
    fn devices_payload_drops_a_failure_once_the_device_reached_what_the_action_wanted() {
        let devices = [device("03", "mybuds", true, true, true, None)];
        let failed = |intent| DeviceActionState {
            address: "AA:BB:CC:DD:EE:03".into(),
            intent,
            status: "the device rejected the connection".into(),
            pending: false,
        };
        let badge = |intent| {
            let action = failed(intent);
            let payload = devices_payload(
                &devices,
                &[],
                &DiscoveryState::default(),
                Some(&action),
                TRUST_CAPABLE,
            );
            payload["items"][0]["badge"].clone()
        };

        assert_eq!(badge(DeviceIntent::Connect), "Connected");
        assert_eq!(badge(DeviceIntent::Pair), "Connected");
        assert_eq!(badge(DeviceIntent::Disconnect), "Needs attention");
    }

    #[test]
    fn devices_payload_allows_cleanup_of_a_trusted_unpaired_device() {
        let payload = devices_payload(
            &[device("03", "Old Controller", false, true, false, None)],
            &[],
            &DiscoveryState::default(),
            None,
            TRUST_CAPABLE,
        );
        let item = &payload["items"][0];
        assert_eq!(item["can_connect"], false);
        assert_eq!(item["can_pair"], true);
        assert_eq!(item["can_remove"], true);
        assert_eq!(item["can_untrust"], true);
    }

    #[test]
    fn a_backend_without_a_trust_flag_offers_neither_trust_nor_untrust() {
        let cases = [
            (
                "paired but untrusted",
                device("01", "Alpha", true, false, false, None),
            ),
            (
                "paired and trusted",
                device("02", "Luna 2", true, true, false, None),
            ),
            (
                "trusted but unpaired",
                device("03", "Old Controller", false, true, false, None),
            ),
        ];
        for (label, device) in cases {
            let payload =
                devices_payload(&[device], &[], &DiscoveryState::default(), None, TRUST_FREE);
            let item = &payload["items"][0];
            assert_eq!(item["can_trust"], false, "case: {label}");
            assert_eq!(item["can_untrust"], false, "case: {label}");
            assert_eq!(item["can_remove"], true, "case: {label}");
        }
    }

    #[test]
    fn a_new_search_forgets_only_a_settled_pair() {
        let action = |intent, pending| {
            Some(DeviceActionState {
                address: "AA:BB:CC:DD:EE:01".to_string(),
                intent,
                status: String::new(),
                pending,
            })
        };
        let cases = [
            (action(DeviceIntent::Pair, false), None),
            (
                action(DeviceIntent::Pair, true),
                action(DeviceIntent::Pair, true),
            ),
            (
                action(DeviceIntent::Connect, false),
                action(DeviceIntent::Connect, false),
            ),
            (None, None),
        ];
        for (before, after) in cases {
            let mut state = before.clone();
            forget_failed_pair(&mut state);
            assert_eq!(state, after, "case: {before:?}");
        }
    }

    #[test]
    fn discovery_state_runs_until_stopped_and_retains_results() {
        let mut state = DiscoveryState::default();
        state.record("stale");
        state.start();
        assert!(state.searching());
        assert_eq!(state.discovered_count(), 0);

        state.record("AA:BB:CC:DD:EE:04");
        state.stop();
        assert_eq!(
            search_status_payload(&state),
            serde_json::json!({
                "discovered_count": 1,
                "searching": false,
                "state": "idle",
            })
        );

        state.remove("AA:BB:CC:DD:EE:04");
        assert_eq!(state.discovered_count(), 0);
    }

    #[test]
    fn a_device_missing_from_the_latest_sightings_leaves_the_found_list() {
        let mut state = DiscoveryState::default();
        state.start();
        state.replace_devices([
            device("01", "LIFT", false, false, false, Some(-40)),
            device("02", "LIFT", false, false, false, Some(-60)),
        ]);
        state.replace_devices([device("02", "LIFT", false, false, false, Some(-58))]);
        assert!(!state.contains("AA:BB:CC:DD:EE:01"));
        assert_eq!(state.discovered_count(), 1);
        assert_eq!(
            state
                .device("AA:BB:CC:DD:EE:02")
                .and_then(|found| found.rssi),
            Some(-58)
        );
    }

    #[test]
    fn discovery_reset_discards_results_from_an_invalid_adapter() {
        let mut state = DiscoveryState::default();
        state.start();
        state.record_device(device(
            "04",
            "Vanished Controller",
            false,
            false,
            false,
            None,
        ));

        state.reset();

        assert!(!state.searching());
        assert_eq!(state.discovered_count(), 0);
        assert_eq!(state.device("AA:BB:CC:DD:EE:04"), None);
    }

    #[test]
    fn audio_connection_requires_a_connected_a2dp_sink_profile() {
        let cases = [
            ("BLE-only speaker", audio_device(true, true, &[]), false),
            (
                "A2DP speaker",
                audio_device(true, true, &[AUDIO_SINK_UUID]),
                true,
            ),
            (
                "unresolved A2DP speaker",
                audio_device(true, false, &[AUDIO_SINK_UUID]),
                true,
            ),
            (
                "cached A2DP service without a transport",
                DeviceInfo {
                    audio_connected: Some(false),
                    ..audio_device(true, true, &[AUDIO_SINK_UUID])
                },
                false,
            ),
            (
                "live audio transport with unresolved services",
                DeviceInfo {
                    audio_connected: Some(true),
                    ..audio_device(true, false, &[AUDIO_SINK_UUID])
                },
                true,
            ),
            (
                "disconnected speaker",
                audio_device(false, true, &[AUDIO_SINK_UUID]),
                false,
            ),
            (
                "connected controller",
                device("05", "Controller", true, true, true, None),
                true,
            ),
        ];
        for (label, device, expected) in cases {
            assert_eq!(connection_ready(&device), expected, "case: {label}");
        }
    }

    #[test]
    fn a2dp_repair_waits_for_resolved_services() {
        let cases = [
            (
                "resolved A2DP speaker",
                audio_device(true, true, &[AUDIO_SINK_UUID]),
                true,
            ),
            (
                "unresolved A2DP speaker",
                audio_device(true, false, &[AUDIO_SINK_UUID]),
                false,
            ),
            (
                "resolved BLE-only speaker",
                audio_device(true, true, &[]),
                false,
            ),
        ];
        for (label, device, expected) in cases {
            assert_eq!(audio_profile_repairable(&device), expected, "case: {label}");
        }
    }

    #[test]
    fn ready_audio_device_never_exposes_connect_again() {
        let device = DeviceInfo {
            audio_connected: Some(true),
            ..audio_device(true, false, &[AUDIO_SINK_UUID])
        };
        let payload = devices_payload(
            &[device],
            &[],
            &DiscoveryState::default(),
            None,
            TRUST_CAPABLE,
        );
        let item = &payload["items"][0];
        assert_eq!(item["status"], "Connected");
        assert_eq!(item["can_connect"], false);
        assert_eq!(item["can_disconnect"], true);
        assert_eq!(item["ready"], true);
    }

    #[test]
    fn audio_output_degraded_flags_only_non_a2dp_profiles() {
        let cases = [
            ("a2dp-sink", false),
            ("a2dp-sink-sbc_xq", false),
            ("a2dp-sink-aac", false),
            ("headset-head-unit", true),
            ("headset-head-unit-msbc", true),
            ("off", true),
        ];
        for (profile, expected) in cases {
            assert_eq!(
                audio_output_degraded(Some(profile)),
                expected,
                "profile={profile}"
            );
        }
        assert!(!audio_output_degraded(None));
    }

    #[test]
    fn devices_payload_names_the_kind_and_a_plain_resting_state() {
        let cases = [
            (
                "speaker",
                audio_device(false, false, &[]),
                "Speaker",
                "Not connected",
            ),
            (
                "unknown",
                device("07", "Thing", true, true, false, None),
                "Device",
                "Not connected",
            ),
            (
                "connected",
                DeviceInfo {
                    icon: Some("input-mouse".into()),
                    ..device("08", "Mouse", true, true, true, None)
                },
                "Mouse",
                "Connected",
            ),
        ];
        for (label, device, kind, badge) in cases {
            let payload = devices_payload(
                &[device],
                &[],
                &DiscoveryState::default(),
                None,
                TRUST_CAPABLE,
            );
            assert_eq!(payload["items"][0]["kind"], kind, "case: {label}");
            assert_eq!(payload["items"][0]["badge"], badge, "case: {label}");
        }
    }

    fn audio_device(connected: bool, services_resolved: bool, uuids: &[&str]) -> DeviceInfo {
        DeviceInfo {
            icon: Some("audio-card".into()),
            services_resolved,
            uuids: uuids.iter().map(|uuid| (*uuid).to_string()).collect(),
            ..device("06", "Speaker", true, true, connected, None)
        }
    }

    fn device(
        address_suffix: &str,
        alias: &str,
        paired: bool,
        trusted: bool,
        connected: bool,
        rssi: Option<i16>,
    ) -> DeviceInfo {
        DeviceInfo {
            address: format!("AA:BB:CC:DD:EE:{address_suffix}"),
            alias: alias.into(),
            paired,
            trusted,
            connected,
            audio_connected: None,
            services_resolved: connected,
            icon: None,
            class: None,
            uuids: Vec::new(),
            rssi,
            pairing: Pairing::Backend,
        }
    }

    fn low_energy_device(identifier: &str, alias: &str, rssi: Option<i16>) -> DeviceInfo {
        DeviceInfo {
            address: identifier.into(),
            pairing: Pairing::SystemSettings,
            ..device("00", alias, false, false, false, rssi)
        }
    }

    #[test]
    fn low_energy_identifiers_are_recognised_in_canonical_uuid_form() {
        let cases = [
            (LIFT, Some(LIFT)),
            (
                " 31cae991-2662-5d9b-d7b9-8ce2cd5ff04c ",
                Some("31CAE991-2662-5D9B-D7B9-8CE2CD5FF04C"),
            ),
            ("{31CAE991-2662-5D9B-D7B9-8CE2CD5FF04C}", None),
            ("31CAE99126625D9BD7B98CE2CD5FF04C", None),
            ("31CAE991-2662-5D9B-D7B9-8CE2CD5FF04", None),
            ("31CAE991-2662-5D9B-D7B9-8CE2CD5FF0GG", None),
            ("AA:BB:CC:DD:EE:FF", None),
            ("", None),
        ];
        for (input, expected) in cases {
            assert_eq!(
                low_energy_identifier(input).as_deref(),
                expected,
                "input={input:?}"
            );
        }
    }

    #[test]
    fn a_settings_paired_identifier_is_refused_with_where_to_pair_it() {
        let error = device_address(&LIFT.to_lowercase(), SETTINGS_PAIRED)
            .expect_err("identifiers cannot be paired by qol")
            .to_string();
        assert!(error.starts_with(LIFT), "{error}");
        assert!(error.contains("cannot pair, connect or remove"), "{error}");
        assert!(error.ends_with("pair it in System Settings"), "{error}");
        assert_eq!(
            device_address(" aa:bb:cc:dd:ee:ff ", SETTINGS_PAIRED).unwrap(),
            "AA:BB:CC:DD:EE:FF"
        );
    }

    #[test]
    fn only_pairing_takes_an_identifier_where_the_backend_pairs_bluetooth_le() {
        let pairs = BackendCapabilities {
            pairs_low_energy: true,
            ..SETTINGS_PAIRED
        };
        assert_eq!(pair_address(&LIFT.to_lowercase(), pairs).unwrap(), LIFT);
        let connect = device_address(LIFT, pairs).unwrap_err().to_string();
        assert!(connect.contains("can pair it but not connect"), "{connect}");
        let settings_only = pair_address(LIFT, SETTINGS_PAIRED).unwrap_err().to_string();
        assert!(
            settings_only.ends_with("pair it in System Settings"),
            "{settings_only}"
        );
        assert_eq!(
            pair_address("aa:bb:cc:dd:ee:ff", pairs).unwrap(),
            "AA:BB:CC:DD:EE:FF"
        );
    }

    #[test]
    fn a_paired_find_keeps_its_row_and_shows_paired() {
        let mut state = DiscoveryState::default();
        state.start();
        state.record_device(low_energy_device(LIFT, "LIFT", Some(-40)));
        state.settle_pairing(LIFT, device("7E", "LIFT", true, true, true, None));
        let row = state.device(LIFT).unwrap();
        assert_eq!(row.address, LIFT);
        assert!(row.paired);
        state.settle_pairing(
            "AA:BB:CC:DD:EE:99",
            device("99", "Gone", true, true, true, None),
        );
        assert_eq!(state.discovered_count(), 1);
    }

    #[test]
    fn an_identifier_stays_an_invalid_address_where_the_backend_lists_only_addresses() {
        for capabilities in [TRUST_CAPABLE, TRUST_FREE] {
            let address_error = normalize_address(LIFT).unwrap_err().to_string();
            let error = device_address(LIFT, capabilities).unwrap_err().to_string();
            assert_eq!(error, address_error);
        }
    }

    #[test]
    fn device_facts_mention_settings_pairing_only_for_settings_paired_devices() {
        let classic = serde_json::to_value(device("01", "Alpha", true, true, true, None)).unwrap();
        let low_energy = serde_json::to_value(low_energy_device(LIFT, "LIFT", Some(-58))).unwrap();
        assert_eq!(classic.get("pairing"), None);
        assert_eq!(low_energy["pairing"], "system_settings");
        assert_eq!(low_energy["address"], LIFT);
    }
}
