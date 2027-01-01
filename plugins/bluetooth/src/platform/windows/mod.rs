use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use qol_audio::bluetooth::BluetoothEndpoint;
use qol_headless::DoctorCheckResult;
use qol_platform::native::wide::from_wide;
use qol_plugin_daemon::notification::send_failure;
use qol_runtime::protocol::DaemonRequest;
use qol_runtime::NotHere;
use windows::core::{Owned, GUID, HRESULT, PCWSTR};
use windows::Devices::Radios::{Radio, RadioAccessStatus, RadioKind, RadioState};
use windows::Win32::Devices::Bluetooth::{
    BluetoothAuthenticateDeviceEx, BluetoothEnumerateInstalledServices, BluetoothFindFirstDevice,
    BluetoothFindFirstRadio, BluetoothFindNextDevice, BluetoothGetDeviceInfo,
    BluetoothGetRadioInfo, BluetoothRemoveDevice, BluetoothSetServiceState,
    MITMProtectionNotDefined, BLUETOOTH_ADDRESS, BLUETOOTH_ADDRESS_0, BLUETOOTH_DEVICE_INFO,
    BLUETOOTH_DEVICE_SEARCH_PARAMS, BLUETOOTH_FIND_RADIO_PARAMS, BLUETOOTH_RADIO_INFO,
    BLUETOOTH_SERVICE_DISABLE, BLUETOOTH_SERVICE_ENABLE, GUID_BLUETOOTHLE_DEVICE_INTERFACE,
};
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    SetupDiEnumDeviceInfo, SetupDiGetClassDevsW, SetupDiGetDevicePropertyW, DIGCF_DEVICEINTERFACE,
    DIGCF_PRESENT, HDEVINFO, SP_DEVINFO_DATA,
};
use windows::Win32::Devices::Properties::{
    DEVPKEY_Device_DevNodeStatus, DEVPKEY_Device_FriendlyName, DEVPKEY_Device_InstanceId,
    DEVPROPTYPE, DEVPROP_TYPE_STRING, DEVPROP_TYPE_UINT32,
};
use windows::Win32::Foundation::{
    DEVPROPKEY, ERROR_ACCESS_DENIED, ERROR_INVALID_HANDLE, ERROR_NO_MORE_ITEMS, ERROR_SUCCESS,
    HANDLE,
};

use crate::bluetooth::{
    connection_ready, normalize_address, AdapterHealth, BackendCapabilities, DaemonAction,
    DaemonHooks, DaemonReply, DeviceInfo, Pairing, ReconnectReport, ReconnectSelection,
};
use crate::config::ReconnectConfig;

use super::input_service::{self, Journal};
use super::low_energy;
use super::paired::{self, PairedStack};
pub use super::paired::{open_settings, search_status_snapshot, DaemonCommand};

pub const CAPABILITIES: BackendCapabilities = BackendCapabilities {
    separate_trust_flag: false,
    audio_reclaim: crate::audio_claim::RECLAIM_SUPPORTED,
    settings_pairing: None,
    settings_pane: None,
    pairs_low_energy: false,
};

const TRUST_UNSUPPORTED: NotHere = NotHere::new(
    &["trust_device", "untrust_device"],
    "Windows pairs and trusts in one step, so there is no separate trust to change",
);
const SEARCH_TIMEOUT_MULTIPLIER: u8 = 8;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const POWER_TIMEOUT: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_millis(250);
const RETRY_SPACING: Duration = Duration::from_secs(2);
const HID_SERVICE: GUID = GUID::from_u128(0x00001124_0000_1000_8000_00805f9b34fb);

struct WindowsStack;

impl PairedStack for WindowsStack {
    const TRUST_REFUSAL: NotHere = TRUST_UNSUPPORTED;
    const RETRY_SPACING: Duration = RETRY_SPACING;

    fn paired_devices() -> Vec<DeviceInfo> {
        list_devices().unwrap_or_else(|error| {
            log::warn!("Bluetooth devices could not be listed: {error:#}");
            Vec::new()
        })
    }

    fn adapter_health() -> Result<AdapterHealth> {
        adapter_health()
    }

    fn set_adapter_powered(powered: bool) -> Result<AdapterHealth> {
        set_adapter_powered(powered)
    }

    fn connect_device(address: &str, power_on_adapter: bool) -> Result<DeviceInfo> {
        connect_device(address, power_on_adapter)
    }

    fn reconnect_device(address: &str, power_on_adapter: bool) -> Result<DeviceInfo> {
        connect(address, power_on_adapter, false)
    }

    fn disconnect_device(address: &str) -> Result<DeviceInfo> {
        disconnect_device(address)
    }

    fn pair_device(address: &str, power_on_adapter: bool) -> Result<DeviceInfo> {
        pair_device(address, power_on_adapter)
    }

    fn remove_device(address: &str) -> Result<()> {
        remove_device(address)
    }

    fn search_devices(config: &ReconnectConfig) -> Result<Vec<DeviceInfo>> {
        search_devices(config)
    }

    fn pause(slice: Duration) {
        std::thread::sleep(slice);
    }

    fn on_stop_request(stop: impl FnOnce() + Send + 'static) {
        let listener = std::thread::Builder::new()
            .name("bluetooth-stop".into())
            .spawn(move || match qol_process::wait_for_stop_request() {
                Ok(()) => stop(),
                Err(error) => log::warn!("stop request listener unavailable: {error}"),
            });
        if let Err(error) = listener {
            log::warn!("stop request listener thread failed: {error}");
        }
    }
}

fn wait_until(timeout: Duration, mut satisfied: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if satisfied() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(POLL);
    }
}

fn win32_reason(code: u32) -> String {
    if code == ERROR_ACCESS_DENIED.0 {
        return format!("error {code}: Windows lets only an administrator change this");
    }
    format!("error {code}")
}

fn address_text(raw: u64) -> String {
    raw.to_be_bytes()[2..]
        .iter()
        .map(|byte| format!("{byte:02X}"))
        .collect::<Vec<_>>()
        .join(":")
}

fn address_value(address: &str) -> Result<u64> {
    let normalized = normalize_address(address)?;
    u64::from_str_radix(&normalized.replace(':', ""), 16)
        .with_context(|| format!("{normalized} is not a Bluetooth address"))
}

fn name_text(units: &[u16]) -> String {
    from_wide(units).trim().to_owned()
}

fn uuid_text(value: u128) -> String {
    let hex = format!("{value:032x}");
    format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    )
}

fn audio_state(address: &str, endpoints: &[BluetoothEndpoint]) -> Option<bool> {
    let mut matching = endpoints
        .iter()
        .filter(|endpoint| endpoint.address == address)
        .peekable();
    matching.peek()?;
    Some(matching.any(|endpoint| endpoint.active))
}

fn audio_endpoints() -> Vec<BluetoothEndpoint> {
    qol_audio::bluetooth::endpoints().unwrap_or_else(|error| {
        log::debug!("Bluetooth audio endpoints could not be read: {error}");
        Vec::new()
    })
}

fn blank_record() -> BLUETOOTH_DEVICE_INFO {
    BLUETOOTH_DEVICE_INFO {
        dwSize: size_of::<BLUETOOTH_DEVICE_INFO>() as u32,
        ..Default::default()
    }
}

fn search_params(inquiry: bool) -> BLUETOOTH_DEVICE_SEARCH_PARAMS {
    BLUETOOTH_DEVICE_SEARCH_PARAMS {
        dwSize: size_of::<BLUETOOTH_DEVICE_SEARCH_PARAMS>() as u32,
        fReturnAuthenticated: true.into(),
        fReturnRemembered: true.into(),
        fReturnUnknown: inquiry.into(),
        fReturnConnected: true.into(),
        fIssueInquiry: inquiry.into(),
        cTimeoutMultiplier: if inquiry {
            SEARCH_TIMEOUT_MULTIPLIER
        } else {
            0
        },
        hRadio: HANDLE::default(),
    }
}

fn find_records(inquiry: bool) -> Result<Vec<BLUETOOTH_DEVICE_INFO>> {
    let params = search_params(inquiry);
    let mut first = blank_record();
    let find = match unsafe { BluetoothFindFirstDevice(&params, &mut first) } {
        Ok(find) => unsafe { Owned::new(find) },
        Err(error) if error.code() == HRESULT::from_win32(ERROR_NO_MORE_ITEMS.0) => {
            return Ok(Vec::new())
        }
        Err(error)
            if error.code() == HRESULT::from_win32(ERROR_INVALID_HANDLE.0)
                && radio_info().is_none() =>
        {
            return Ok(Vec::new())
        }
        Err(error) => bail!("Windows could not list Bluetooth devices: {error}"),
    };
    let mut records = vec![first];
    loop {
        let mut next = blank_record();
        if unsafe { BluetoothFindNextDevice(*find, &mut next) }.is_err() {
            return Ok(records);
        }
        records.push(next);
    }
}

fn record(address: &str) -> Result<BLUETOOTH_DEVICE_INFO> {
    let mut record = blank_record();
    record.Address = BLUETOOTH_ADDRESS {
        Anonymous: BLUETOOTH_ADDRESS_0 {
            ullLong: address_value(address)?,
        },
    };
    let status = unsafe { BluetoothGetDeviceInfo(None, &mut record) };
    if status != ERROR_SUCCESS.0 {
        return Err(classic_only(
            address,
            format!(
                "Windows knows no Bluetooth device at {address} ({})",
                win32_reason(status)
            ),
        ));
    }
    Ok(record)
}

fn device_property(
    set: HDEVINFO,
    device: &SP_DEVINFO_DATA,
    key: &DEVPROPKEY,
    kind: DEVPROPTYPE,
) -> Option<Vec<u8>> {
    let mut found = DEVPROPTYPE::default();
    let mut size = 0u32;
    let mut read = |buffer: Option<&mut [u8]>, required: Option<*mut u32>| unsafe {
        SetupDiGetDevicePropertyW(set, device, key, &mut found, buffer, required, 0)
    };
    let _ = read(None, Some(&raw mut size));
    if size == 0 {
        return None;
    }
    let mut buffer = vec![0u8; size as usize];
    read(Some(&mut buffer), None).ok()?;
    (found == kind).then_some(buffer)
}

fn string_property(set: HDEVINFO, device: &SP_DEVINFO_DATA, key: &DEVPROPKEY) -> Option<String> {
    device_property(set, device, key, DEVPROP_TYPE_STRING)
        .map(|bytes| qol_platform::utf16::from_le_bytes(&bytes))
}

fn node_status(set: HDEVINFO, device: &SP_DEVINFO_DATA) -> Option<u32> {
    let key = &DEVPKEY_Device_DevNodeStatus;
    let bytes = device_property(set, device, key, DEVPROP_TYPE_UINT32)?;
    Some(u32::from_le_bytes(bytes.get(..4)?.try_into().ok()?))
}

fn low_energy_records(endpoints: &[BluetoothEndpoint]) -> Result<Vec<DeviceInfo>> {
    let interface = &GUID_BLUETOOTHLE_DEVICE_INTERFACE as *const GUID;
    let flags = DIGCF_PRESENT | DIGCF_DEVICEINTERFACE;
    let set = unsafe { SetupDiGetClassDevsW(Some(interface), PCWSTR::null(), None, flags) }
        .context("Windows could not list Bluetooth LE devices")?;
    let set = unsafe { Owned::new(set) };
    let mut devices = Vec::new();
    for index in 0.. {
        let mut data = SP_DEVINFO_DATA {
            cbSize: size_of::<SP_DEVINFO_DATA>() as u32,
            ..Default::default()
        };
        if unsafe { SetupDiEnumDeviceInfo(*set, index, &mut data) }.is_err() {
            break;
        }
        let Some(raw) = string_property(*set, &data, &DEVPKEY_Device_InstanceId)
            .and_then(|id| low_energy::address(&id))
        else {
            continue;
        };
        let address = address_text(raw);
        let name = string_property(*set, &data, &DEVPKEY_Device_FriendlyName).unwrap_or_default();
        let connected = low_energy::connected(node_status(*set, &data));
        let audio = audio_state(&address, endpoints);
        devices.push(low_energy::device(address, &name, connected, audio));
    }
    Ok(devices)
}

fn low_energy_devices(endpoints: &[BluetoothEndpoint]) -> Vec<DeviceInfo> {
    low_energy_records(endpoints).unwrap_or_else(|error| {
        log::warn!("Bluetooth LE devices could not be listed: {error:#}");
        Vec::new()
    })
}

fn low_energy_device(address: &str) -> Option<DeviceInfo> {
    let address = normalize_address(address).ok()?;
    low_energy_devices(&audio_endpoints())
        .into_iter()
        .find(|device| device.address == address)
}

fn classic_only(address: &str, error: String) -> anyhow::Error {
    match low_energy_device(address) {
        Some(device) => anyhow!(low_energy::refusal(&device.alias)),
        None => anyhow!(error),
    }
}

fn settled_low_energy(
    address: &str,
    error: anyhow::Error,
    settled: impl Fn(&DeviceInfo) -> bool,
) -> Result<DeviceInfo> {
    low_energy_device(address).filter(settled).ok_or(error)
}

fn installed_services(record: &BLUETOOTH_DEVICE_INFO) -> Vec<GUID> {
    let mut count = 0u32;
    unsafe { BluetoothEnumerateInstalledServices(None, record, &mut count, None) };
    if count == 0 {
        return Vec::new();
    }
    let mut services = vec![GUID::zeroed(); count as usize];
    let status = unsafe {
        BluetoothEnumerateInstalledServices(None, record, &mut count, Some(services.as_mut_ptr()))
    };
    if status != ERROR_SUCCESS.0 {
        return Vec::new();
    }
    services.truncate(count as usize);
    services
}

fn device_info(record: &BLUETOOTH_DEVICE_INFO, endpoints: &[BluetoothEndpoint]) -> DeviceInfo {
    let address = address_text(unsafe { record.Address.Anonymous.ullLong });
    let name = name_text(&record.szName);
    let uuids = installed_services(record)
        .iter()
        .map(|service| uuid_text(service.to_u128()))
        .collect::<Vec<_>>();
    let paired = record.fAuthenticated.as_bool() || record.fRemembered.as_bool();
    DeviceInfo {
        alias: if name.is_empty() {
            address.clone()
        } else {
            name
        },
        paired,
        trusted: paired,
        connected: record.fConnected.as_bool(),
        audio_connected: audio_state(&address, endpoints),
        services_resolved: !uuids.is_empty(),
        icon: None,
        class: Some(record.ulClassofDevice),
        uuids,
        rssi: None,
        pairing: Pairing::Backend,
        address,
    }
}

fn device(address: &str) -> Result<DeviceInfo> {
    Ok(device_info(&record(address)?, &audio_endpoints()))
}

fn bluetooth_radio() -> Result<Option<Radio>> {
    for radio in Radio::GetRadiosAsync()?.get()? {
        if radio.Kind()? == RadioKind::Bluetooth {
            return Ok(Some(radio));
        }
    }
    Ok(None)
}

fn radio_info() -> Option<BLUETOOTH_RADIO_INFO> {
    let params = BLUETOOTH_FIND_RADIO_PARAMS {
        dwSize: size_of::<BLUETOOTH_FIND_RADIO_PARAMS>() as u32,
    };
    let mut handle = HANDLE::default();
    let find = unsafe { BluetoothFindFirstRadio(&params, &mut handle) }.ok()?;
    let _find = unsafe { Owned::new(find) };
    let handle = unsafe { Owned::new(handle) };
    let mut info = BLUETOOTH_RADIO_INFO {
        dwSize: size_of::<BLUETOOTH_RADIO_INFO>() as u32,
        ..Default::default()
    };
    (unsafe { BluetoothGetRadioInfo(*handle, &mut info) } == ERROR_SUCCESS.0).then_some(info)
}

fn input_journal() -> Result<Journal> {
    let data_dir = qol_config::data_dir()
        .ok_or_else(|| anyhow!("Windows reported no local app data folder for the journal"))?;
    Ok(Journal::in_data_dir(&data_dir))
}

fn set_input_service(record: &BLUETOOTH_DEVICE_INFO, state: u32) -> std::result::Result<(), u32> {
    let status = unsafe { BluetoothSetServiceState(None, record, &HID_SERVICE, state) };
    if status == ERROR_SUCCESS.0 {
        Ok(())
    } else {
        Err(status)
    }
}

fn restart_input_service(record: &BLUETOOTH_DEVICE_INFO, address: &str, alias: &str) -> Result<()> {
    let journal = input_journal()?;
    let journaled = journal.contains(address)?;
    let input_enabled = installed_services(record).contains(&HID_SERVICE);
    if !input_service::restartable(record.ulClassofDevice, input_enabled, journaled) {
        bail!(
            "Windows has no call that connects {alias}: it has no Bluetooth audio endpoint and no input service, so it has to reconnect itself"
        );
    }
    let cycle = input_service::restart(
        &journal,
        address,
        journaled,
        || set_input_service(record, BLUETOOTH_SERVICE_DISABLE),
        || set_input_service(record, BLUETOOTH_SERVICE_ENABLE),
    )
    .with_context(|| format!("qol did not touch the input service of {alias}"))?;
    service_restart(alias, cycle)
}

fn service_restart(alias: &str, cycle: input_service::Cycle<u32>) -> Result<()> {
    if let Err(enabled) = cycle.enabled {
        bail!(
            "Windows did not turn the input service of {alias} back on ({}); run connect again to retry",
            win32_reason(enabled)
        );
    }
    if let Some(Err(disabled)) = cycle.disabled {
        bail!(
            "Windows refused to restart the input service of {alias} ({})",
            win32_reason(disabled)
        );
    }
    Ok(())
}

fn enable_journaled_input_service(address: &str) -> Result<()> {
    let record = record(address)?;
    set_input_service(&record, BLUETOOTH_SERVICE_ENABLE)
        .map_err(|status| anyhow!(win32_reason(status)))
}

fn restore_input_services() {
    let journal = match input_journal() {
        Ok(journal) => journal,
        Err(error) => {
            log::warn!("Bluetooth input service journal unavailable: {error:#}");
            return;
        }
    };
    let paired = adapter_health()
        .and_then(|_| list_devices())
        .map(|devices| {
            devices
                .into_iter()
                .filter(|device| device.paired)
                .map(|device| device.address)
                .collect::<Vec<_>>()
        })
        .ok();
    let still_paired = |address: &str| {
        paired
            .as_ref()
            .is_none_or(|paired| paired.iter().any(|known| known == address))
    };
    for failure in input_service::restore(&journal, still_paired, enable_journaled_input_service) {
        send_failure(&failure);
    }
}

pub fn required_binaries_check() -> DoctorCheckResult {
    match adapter_health() {
        Ok(health) => DoctorCheckResult::ok(
            "required_binaries",
            "The Windows Bluetooth stack reports a radio",
        )
        .with_details(serde_json::json!({
            "platform": qol_platform::Os::Windows.name(),
            "radio": true,
            "powered": health.powered,
            "executed": false,
        })),
        Err(error) => DoctorCheckResult::fail(
            "required_binaries",
            format!("Windows reported no Bluetooth radio: {error:#}"),
        )
        .with_fix("Check that this PC has a Bluetooth adapter and that its driver is installed and enabled in Device Manager")
        .with_details(serde_json::json!({
            "platform": qol_platform::Os::Windows.name(),
            "radio": false,
            "executed": false,
        })),
    }
}

pub fn list_devices() -> Result<Vec<DeviceInfo>> {
    let endpoints = audio_endpoints();
    let classic = find_records(false)?
        .iter()
        .map(|record| device_info(record, &endpoints))
        .collect();
    Ok(low_energy::merge(classic, low_energy_devices(&endpoints)))
}

pub fn adapter_health() -> Result<AdapterHealth> {
    let radio = bluetooth_radio().unwrap_or_else(|error| {
        log::debug!("Windows radio state could not be read: {error}");
        None
    });
    let info = radio_info();
    if radio.is_none() && info.is_none() {
        bail!("this PC has no Bluetooth adapter");
    }
    let powered = match &radio {
        Some(radio) => radio.State()? == RadioState::On,
        None => true,
    };
    let name = info
        .as_ref()
        .map(|info| name_text(&info.szName))
        .filter(|name| !name.is_empty())
        .or_else(|| {
            radio
                .as_ref()
                .and_then(|radio| radio.Name().ok())
                .map(|name| name.to_string())
        })
        .unwrap_or_else(|| "Bluetooth".to_string());
    let address = info
        .map(|info| address_text(unsafe { info.address.Anonymous.ullLong }))
        .unwrap_or_default();
    Ok(AdapterHealth {
        name,
        address,
        powered,
    })
}

fn change_radio_state(powered: bool) -> Result<()> {
    let access = Radio::RequestAccessAsync()?.get()?;
    if access != RadioAccessStatus::Allowed {
        bail!(
            "Windows does not let this app change the Bluetooth radio (access status {})",
            access.0
        );
    }
    let radio = bluetooth_radio()?.ok_or_else(|| anyhow!("Windows reports no Bluetooth radio"))?;
    let target = if powered {
        RadioState::On
    } else {
        RadioState::Off
    };
    let status = radio.SetStateAsync(target)?.get()?;
    if status != RadioAccessStatus::Allowed {
        bail!(
            "Windows refused to change the Bluetooth radio (access status {})",
            status.0
        );
    }
    Ok(())
}

pub fn set_adapter_powered(powered: bool) -> Result<AdapterHealth> {
    let result = change_radio_state(powered);
    let outcome = if result.is_ok() { "ok" } else { "failed" };
    qol_runtime::probe!(
        "BLUETOOTH_ADAPTER_POWER",
        "source=cli powered={powered} outcome={outcome}"
    );
    result?;
    wait_until(POWER_TIMEOUT, || {
        adapter_health().is_ok_and(|health| health.powered == powered)
    });
    adapter_health()
}

pub fn connect_device(address: &str, power_on_adapter: bool) -> Result<DeviceInfo> {
    connect(address, power_on_adapter, true)
}

fn connect(address: &str, power_on_adapter: bool, restart_input: bool) -> Result<DeviceInfo> {
    paired::ensure_powered::<WindowsStack>(power_on_adapter)?;
    let record = match record(address) {
        Ok(record) => record,
        Err(error) => return settled_low_energy(address, error, |known| known.connected),
    };
    let current = device_info(&record, &audio_endpoints());
    if connection_ready(&current) {
        return Ok(current);
    }
    let asked = qol_audio::bluetooth::reconnect(&current.address)
        .with_context(|| format!("Windows could not ask {} to reconnect", current.alias))?;
    if asked == 0 {
        if !restart_input {
            bail!(
                "{} has no Bluetooth audio endpoint, so Windows reconnects it when it wakes up",
                current.alias
            );
        }
        restart_input_service(&record, &current.address, &current.alias)?;
    }
    if !wait_until(CONNECT_TIMEOUT, || {
        device(address).is_ok_and(|device| connection_ready(&device))
    }) {
        bail!("{} did not finish connecting", current.alias);
    }
    device(address)
}

pub fn disconnect_device(address: &str) -> Result<DeviceInfo> {
    let current = match device(address) {
        Ok(current) => current,
        Err(error) => return settled_low_energy(address, error, |known| !known.connected),
    };
    if !current.connected {
        return Ok(current);
    }
    let asked = qol_audio::bluetooth::disconnect(&current.address)
        .with_context(|| format!("Windows could not ask {} to disconnect", current.alias))?;
    if asked == 0 {
        bail!(
            "Windows has no call that disconnects {} without removing the pairing; it disconnects only Bluetooth audio devices",
            current.alias
        );
    }
    device(address)
}

pub fn pair_device(address: &str, power_on_adapter: bool) -> Result<DeviceInfo> {
    paired::ensure_powered::<WindowsStack>(power_on_adapter)?;
    let mut record = match record(address) {
        Ok(record) => record,
        Err(error) => return settled_low_energy(address, error, |_| true),
    };
    if record.fAuthenticated.as_bool() {
        return Ok(device_info(&record, &audio_endpoints()));
    }
    let status = unsafe {
        BluetoothAuthenticateDeviceEx(None, None, &mut record, None, MITMProtectionNotDefined)
    };
    if status != ERROR_SUCCESS.0 {
        bail!(
            "Windows could not pair with {address} ({})",
            win32_reason(status)
        );
    }
    device(address)
}

pub fn set_device_trusted(_address: &str, _trusted: bool) -> Result<DeviceInfo> {
    bail!(TRUST_UNSUPPORTED)
}

pub fn remove_device(address: &str) -> Result<()> {
    let target = BLUETOOTH_ADDRESS {
        Anonymous: BLUETOOTH_ADDRESS_0 {
            ullLong: address_value(address)?,
        },
    };
    let status = unsafe { BluetoothRemoveDevice(&target) };
    if status != ERROR_SUCCESS.0 {
        return Err(classic_only(
            address,
            format!(
                "Windows refused to remove {address} ({})",
                win32_reason(status)
            ),
        ));
    }
    Ok(())
}

pub fn search_devices(config: &ReconnectConfig) -> Result<Vec<DeviceInfo>> {
    paired::ensure_powered::<WindowsStack>(config.power_on_adapter)?;
    paired::mark_search_starting();
    let records = match find_records(true) {
        Ok(records) => records,
        Err(error) => {
            paired::reset_discovery_state();
            return Err(error);
        }
    };
    let endpoints = audio_endpoints();
    let found = records
        .iter()
        .map(|record| device_info(record, &endpoints))
        .collect::<Vec<_>>();
    if paired::searching() {
        paired::record_discovered_devices(found.clone());
    }
    paired::mark_search_stopped();
    qol_runtime::probe!("BLUETOOTH_SEARCH", "stage=stop found={}", found.len());
    Ok(found)
}

pub fn reconnect_devices(
    config: &ReconnectConfig,
    selection: ReconnectSelection,
) -> Result<ReconnectReport> {
    paired::reconnect_devices::<WindowsStack>(config, selection)
}

pub fn devices_snapshot(managed_devices: &[String]) -> Result<serde_json::Value> {
    paired::devices_snapshot::<WindowsStack>(managed_devices)
}

pub fn set_adapter_source(_source: fn() -> String) {}

pub fn dispatch_request(
    action: DaemonAction,
    request: &DaemonRequest,
    config: impl FnOnce() -> ReconnectConfig,
) -> DaemonReply<DaemonCommand> {
    paired::dispatch_request::<WindowsStack>(action, request, config)
}

pub fn run_daemon(
    config: ReconnectConfig,
    hooks: DaemonHooks,
    listen: impl FnOnce(std::sync::mpsc::Sender<DaemonCommand>) -> bool,
) -> Result<()> {
    restore_input_services();
    paired::run_daemon::<WindowsStack>(config, hooks, listen)
}

#[cfg(test)]
mod tests {
    use super::*;
    use qol_audio::devices::Direction;

    fn endpoint(address: &str, active: bool) -> BluetoothEndpoint {
        BluetoothEndpoint {
            address: address.to_string(),
            direction: Direction::Output,
            active,
        }
    }

    #[test]
    fn addresses_round_trip_between_windows_and_the_domain() {
        let cases = [
            (0x7468_597f_5fe9_u64, "74:68:59:7F:5F:E9"),
            (0x0000_0000_0001_u64, "00:00:00:00:00:01"),
            (0xffff_ffff_ffff_u64, "FF:FF:FF:FF:FF:FF"),
        ];
        for (raw, text) in cases {
            assert_eq!(address_text(raw), text, "{raw:x}");
            assert_eq!(address_value(text).unwrap(), raw, "{text}");
            assert_eq!(address_value(&text.to_lowercase()).unwrap(), raw, "{text}");
        }
    }

    #[test]
    fn a_device_name_stops_at_the_first_nul() {
        let cases = [
            ("Luna 2\0garbage", "Luna 2"),
            ("  WH-1000XM4 ", "WH-1000XM4"),
            ("", ""),
            ("no terminator", "no terminator"),
        ];
        for (raw, expected) in cases {
            let units = raw.encode_utf16().collect::<Vec<_>>();
            assert_eq!(name_text(&units), expected, "{raw:?}");
        }
    }

    #[test]
    fn service_uuids_read_like_the_other_backends() {
        let cases = [
            (
                0x0000110b_0000_1000_8000_00805f9b34fb_u128,
                "0000110b-0000-1000-8000-00805f9b34fb",
            ),
            (
                HID_SERVICE.to_u128(),
                "00001124-0000-1000-8000-00805f9b34fb",
            ),
        ];
        for (value, text) in cases {
            assert_eq!(uuid_text(value), text);
        }
    }

    #[test]
    fn audio_is_known_only_for_devices_with_an_audio_endpoint() {
        let endpoints = [
            endpoint("74:68:59:7F:5F:E9", false),
            endpoint("74:68:59:7F:5F:E9", true),
            endpoint("04:FF:AA:BB:CC:DD", false),
        ];
        let cases = [
            ("74:68:59:7F:5F:E9", Some(true)),
            ("04:FF:AA:BB:CC:DD", Some(false)),
            ("00:11:22:33:44:55", None),
        ];
        for (address, expected) in cases {
            assert_eq!(audio_state(address, &endpoints), expected, "{address}");
        }
    }

    #[test]
    fn low_energy_devices_are_listed_with_a_bluetooth_address() {
        let devices = low_energy_records(&[]).expect("LE devices");
        for device in devices {
            assert!(normalize_address(&device.address).is_ok(), "{device:?}");
            assert!(device.paired, "{device:?}");
        }
    }

    #[test]
    fn a_service_restart_reports_the_step_that_failed() {
        let denied = ERROR_ACCESS_DENIED.0;
        let cases = [
            (Some(Ok(())), Ok(()), None),
            (None, Ok(()), None),
            (Some(Err(denied)), Ok(()), Some("refused to restart")),
            (Some(Ok(())), Err(87), Some("back on")),
            (None, Err(87), Some("back on")),
            (Some(Err(denied)), Err(denied), Some("administrator")),
        ];
        for (disabled, enabled, expected) in cases {
            let outcome = service_restart("Pad", input_service::Cycle { disabled, enabled });
            match expected {
                None => assert!(outcome.is_ok(), "{disabled:?} {enabled:?}"),
                Some(fragment) => {
                    let message = format!("{:#}", outcome.unwrap_err());
                    assert!(message.contains(fragment), "{message}");
                }
            }
        }
    }
}
