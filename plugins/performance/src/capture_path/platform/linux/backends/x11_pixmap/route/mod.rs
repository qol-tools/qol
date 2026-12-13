use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use qol_host_defaults::xdg::XdgDirs;
use qol_host_session::{Residency, SessionStore};

use crate::capture_path::{PathError, Refusal};

use super::portal::BUS_NAME;

mod config;
mod host;
mod ownership;
mod plan;
mod record;
#[cfg(test)]
mod tests;

use host::{Host, Offer, Systemd, Wait};
use ownership::Ownership;
use plan::PORTAL_DIR_VARIABLE;
use record::{Entry, OnDisk, Record, RouteClaim, RECORD_ID};

const RUNTIME_VARIABLE: &str = "XDG_RUNTIME_DIR";
const HOME_VARIABLE: &str = "HOME";
const LEDGER: &str = "host-session";
const LOCK: &str = "route.lock";
const ROUTE: &str = "portals";
const DROPIN: &str = "systemd/user/xdg-desktop-portal.service.d";
const PROOF_OF_CONCEPT_DROPIN: &str = "systemd/user/xdg-desktop-portal.service.d/xcast.conf";
const SYSTEM_PORTALS: &str = "/usr/share/xdg-desktop-portal/portals";
const SYSCONF_CONFIG: &str = "/etc/xdg-desktop-portal";
const DATADIR_CONFIG: &str = "/usr/share/xdg-desktop-portal";
const CURSOR_MODES: u32 = 3;
const MONITOR_SOURCE: u32 = 1;
const OWNER_WAIT: Duration = Duration::from_secs(10);
const OWNER_POLL: Duration = Duration::from_millis(100);

static OWNED: qol_sync::Mutex<Option<Ownership>> = qol_sync::Mutex::new(None);

struct Layout {
    runtime: PathBuf,
    route: PathBuf,
    dropin: PathBuf,
    system_portals: PathBuf,
    sysconf_config: PathBuf,
    datadir_config: PathBuf,
    proof_of_concept: PathBuf,
    lock: PathBuf,
    home: Option<String>,
}

impl Layout {
    fn current() -> Result<Self, PathError> {
        let runtime = std::env::var_os(RUNTIME_VARIABLE)
            .map(PathBuf::from)
            .filter(|path| path.has_root())
            .ok_or(PathError::Refused(Refusal::NoRuntimeFolder))?;
        let dirs = XdgDirs::from_env()
            .ok_or_else(|| PathError::Route("the home folder is not set".into()))?;
        let lock = qol_config::runtime_dir()
            .ok_or_else(|| PathError::Route("there is no qol runtime folder".into()))?
            .join(crate::PLUGIN_ID)
            .join(LOCK);
        Ok(Self {
            route: runtime.join(crate::PLUGIN_ID).join(ROUTE),
            dropin: runtime
                .join(DROPIN)
                .join(format!("{}.conf", crate::PLUGIN_ID)),
            runtime,
            system_portals: PathBuf::from(SYSTEM_PORTALS),
            sysconf_config: PathBuf::from(SYSCONF_CONFIG),
            datadir_config: PathBuf::from(DATADIR_CONFIG),
            proof_of_concept: dirs.config_home.join(PROOF_OF_CONCEPT_DROPIN),
            lock,
            home: std::env::var(HOME_VARIABLE).ok(),
        })
    }
}

struct Context<'a> {
    layout: Layout,
    host: &'a dyn Host,
    store: SessionStore,
    pid: u32,
}

impl Context<'_> {
    fn records(&self) -> SessionStore {
        self.store.owner_store(crate::PLUGIN_ID)
    }

    fn load(&self) -> Result<Option<Record>, PathError> {
        load(&self.store)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Claim,
    Put(usize),
    Reload,
    AwaitBackend,
    Restart,
    AwaitFrontend,
    Complete,
}

pub(crate) fn own() -> Result<(), PathError> {
    let layout = Layout::current()?;
    take_ownership(&OWNED, &layout.lock)
}

pub(crate) fn apply() -> Result<(), PathError> {
    own()?;
    with_context(apply_in)
}

pub(crate) fn verify() -> Result<(), PathError> {
    own()?;
    with_context(verify_in)
}

pub(crate) fn restore() -> Result<(), PathError> {
    own()?;
    with_context(restore_in)
}

pub(crate) fn claimed() -> Result<bool, PathError> {
    claimed_by(&ledger()?, std::process::id(), is_alive)
}

pub(crate) fn refusal() -> Option<Refusal> {
    match with_context(refusal_in) {
        Ok(found) => found,
        Err(PathError::Refused(refusal)) => Some(refusal),
        Err(error) => Some(Refusal::Unreadable(error.to_string())),
    }
}

fn with_context<T>(
    work: impl FnOnce(&Context<'_>) -> Result<T, PathError>,
) -> Result<T, PathError> {
    let context = Context {
        layout: Layout::current()?,
        host: &Systemd,
        store: ledger()?,
        pid: std::process::id(),
    };
    work(&context)
}

fn ledger() -> Result<SessionStore, PathError> {
    qol_config::data_subdir(LEDGER)
        .map(SessionStore::new)
        .ok_or_else(|| PathError::Route("there is no qol data folder to record it in".into()))
}

fn is_alive(pid: u32) -> bool {
    !qol_process::is_pid_gone(pid)
}

fn take_ownership(slot: &qol_sync::Mutex<Option<Ownership>>, lock: &Path) -> Result<(), PathError> {
    let mut held = slot.lock();
    if held.is_some() {
        return Ok(());
    }
    match Ownership::take(lock).map_err(PathError::Route)? {
        Some(ownership) => {
            *held = Some(ownership);
            Ok(())
        }
        None => Err(PathError::Refused(Refusal::Owned)),
    }
}

fn load(store: &SessionStore) -> Result<Option<Record>, PathError> {
    store
        .owner_store(crate::PLUGIN_ID)
        .load::<Record>(RECORD_ID)
        .map_err(|error| PathError::Route(format!("its record could not be read: {error:#}")))
}

fn claimed_by(store: &SessionStore, pid: u32, alive: fn(u32) -> bool) -> Result<bool, PathError> {
    Ok(load(store)?.is_some_and(|record| {
        record.complete && (record.owner_pid == pid || alive(record.owner_pid))
    }))
}

fn refusal_in(context: &Context<'_>) -> Result<Option<Refusal>, PathError> {
    let proof_of_concept = &context.layout.proof_of_concept;
    if proof_of_concept.symlink_metadata().is_ok() {
        return Ok(Some(Refusal::ProofOfConcept(proof_of_concept.clone())));
    }
    let manager = host::parse_environment(
        &context
            .host
            .manager_environment()
            .map_err(PathError::Route)?,
    );
    if let Some(value) = manager.get(PORTAL_DIR_VARIABLE) {
        return Ok(Some(Refusal::PortalDirSet(value.clone())));
    }
    let own_route = context.layout.route.display().to_string();
    let unit = host::unit_assignments(
        &context
            .host
            .frontend_environment()
            .map_err(PathError::Route)?,
    );
    Ok(unit
        .into_iter()
        .find(|(name, value)| name == PORTAL_DIR_VARIABLE && *value != own_route)
        .map(|(_, value)| Refusal::PortalDirSet(value)))
}

fn apply_in(context: &Context<'_>) -> Result<(), PathError> {
    let manager = host::parse_environment(
        &context
            .host
            .manager_environment()
            .map_err(PathError::Route)?,
    );
    if let Some(existing) = context.load()? {
        let planned =
            plan::entries(&context.layout, &manager, BUS_NAME).map_err(PathError::Route)?;
        if existing.adoptable(&planned) {
            return adopt(context, &existing);
        }
        restore_in(context)?;
    }
    let record = prepare(context, &manager)?;
    run_steps(context, &record, steps(&record).len())
}

fn adopt(context: &Context<'_>, existing: &Record) -> Result<(), PathError> {
    if existing.owner_pid == context.pid {
        return Ok(());
    }
    context
        .records()
        .write(&existing.owned_by(context.pid))
        .map_err(|error| PathError::Route(format!("its record could not be written: {error:#}")))
}

fn prepare(context: &Context<'_>, manager: &HashMap<String, String>) -> Result<Record, PathError> {
    let entries = plan::entries(&context.layout, manager, BUS_NAME).map_err(PathError::Route)?;
    if let Some(foreign) = entries
        .iter()
        .find(|entry| !entry.is_folder() && entry.on_disk() == OnDisk::Other)
    {
        return Err(PathError::Route(format!(
            "{} already exists and qol did not write it",
            foreign.path().display()
        )));
    }
    let offered_before = context.host.offered().map_err(PathError::Route)?.interfaces;
    Ok(Record::new(context.pid, offered_before, entries))
}

fn steps(record: &Record) -> Vec<Step> {
    let mut steps = vec![Step::Claim];
    steps.extend((0..record.entries.len()).map(Step::Put));
    steps.extend([
        Step::Reload,
        Step::AwaitBackend,
        Step::Restart,
        Step::AwaitFrontend,
        Step::Complete,
    ]);
    steps
}

fn run_steps(context: &Context<'_>, record: &Record, count: usize) -> Result<(), PathError> {
    for step in steps(record).into_iter().take(count) {
        if let Err(error) = run_step(context, record, step) {
            if step == Step::Claim {
                return Err(error);
            }
            return Err(take_away_after(context, error));
        }
    }
    Ok(())
}

fn run_step(context: &Context<'_>, record: &Record, step: Step) -> Result<(), PathError> {
    match step {
        Step::Claim => context
            .store
            .claim(&RouteClaim(record.clone()))
            .map_err(|error| {
                PathError::Route(format!("its record could not be written: {error:#}"))
            }),
        Step::Put(index) => put(&record.entries[index]),
        Step::Reload => context.host.reload_manager().map_err(PathError::Route),
        Step::AwaitBackend => await_owner(context.host, BUS_NAME),
        Step::Restart => context
            .host
            .restart_frontend(Wait::Blocking)
            .map_err(PathError::Route),
        Step::AwaitFrontend => await_owner(context.host, host::FRONTEND_BUS),
        Step::Complete => context
            .records()
            .write(&record.completed())
            .map_err(|error| {
                PathError::Route(format!("its record could not be written: {error:#}"))
            }),
    }
}

fn put(entry: &Entry) -> Result<(), PathError> {
    match entry.on_disk() {
        OnDisk::Ours => Ok(()),
        OnDisk::Other => Err(PathError::Route(format!(
            "{} already exists and qol did not write it",
            entry.path().display()
        ))),
        OnDisk::Absent => entry.put().map_err(|error| {
            PathError::Route(format!(
                "{} could not be written: {error}",
                entry.path().display()
            ))
        }),
    }
}

fn await_owner(host: &dyn Host, bus_name: &str) -> Result<(), PathError> {
    let attempts = OWNER_WAIT.as_millis() / OWNER_POLL.as_millis();
    for _ in 0..attempts {
        if host.has_owner(bus_name).map_err(PathError::Route)? {
            return Ok(());
        }
        host.pause(OWNER_POLL);
    }
    Err(PathError::Route(format!(
        "{bus_name} did not appear on the session bus within {}s",
        OWNER_WAIT.as_secs()
    )))
}

fn verify_in(context: &Context<'_>) -> Result<(), PathError> {
    let record = match context.load()? {
        Some(record) if record.complete => record,
        Some(_) | None => return Err(PathError::Route("it is not in place".into())),
    };
    context
        .host
        .offered()
        .and_then(|offer| judge(&record.offered_before, &offer))
        .map_err(|failure| take_away_after(context, PathError::Route(failure)))
}

fn judge(offered_before: &[String], offer: &Offer) -> Result<(), String> {
    if !offer.interfaces.iter().any(|name| name == host::SCREENCAST) {
        return Err("the portal frontend does not offer ScreenCast".into());
    }
    if offer.cursor_modes != Some(CURSOR_MODES) {
        return Err(format!(
            "the portal frontend offers cursor modes {}, not {CURSOR_MODES}",
            describe(offer.cursor_modes)
        ));
    }
    if offer
        .source_types
        .is_none_or(|types| types & MONITOR_SOURCE == 0)
    {
        return Err(format!(
            "the portal frontend offers source types {}, without monitors",
            describe(offer.source_types)
        ));
    }
    let lost: Vec<&str> = offered_before
        .iter()
        .filter(|name| !offer.interfaces.contains(*name))
        .map(String::as_str)
        .collect();
    if !lost.is_empty() {
        return Err(format!(
            "the portal frontend no longer offers {}",
            lost.join(", ")
        ));
    }
    Ok(())
}

fn describe(value: Option<u32>) -> String {
    value.map_or_else(|| "none".to_string(), |value| value.to_string())
}

fn take_away_after(context: &Context<'_>, error: PathError) -> PathError {
    match restore_in(context) {
        Ok(()) => PathError::Route(format!("{}; it was taken away again", reason(&error))),
        Err(restore_error) => PathError::Route(format!(
            "{}; taking it away failed too: {}",
            reason(&error),
            reason(&restore_error)
        )),
    }
}

fn reason(error: &PathError) -> String {
    match error {
        PathError::Route(reason) => reason.clone(),
        PathError::NotBuilt(_)
        | PathError::Unsupported(_)
        | PathError::Refused(_)
        | PathError::Shims(_)
        | PathError::Fault(_) => error.to_string(),
    }
}

fn restore_in(context: &Context<'_>) -> Result<(), PathError> {
    let record = match context.load() {
        Ok(Some(record)) => record,
        Ok(None) => return Ok(()),
        Err(error) => return Err(drop_unreadable(context, error)),
    };
    let touched = record.touches_host();
    let report = context
        .store
        .release_session::<RouteClaim>(crate::PLUGIN_ID, Residency::Portable);
    let mut failures: Vec<String> = Vec::new();
    if report.failed + report.unreadable > 0 {
        failures.push("part of it could not be removed".into());
    }
    if touched {
        failures.extend(context.host.reload_manager().err());
        failures.extend(context.host.restart_frontend(Wait::NoBlock).err());
    }
    if failures.is_empty() {
        return Ok(());
    }
    Err(PathError::Route(failures.join("; ")))
}

fn drop_unreadable(context: &Context<'_>, error: PathError) -> PathError {
    log::warn!("the portal route record is dropped, because it cannot be read: {error}");
    match context.records().delete(RECORD_ID) {
        Ok(()) => error,
        Err(delete_error) => PathError::Route(format!(
            "{}; it could not be dropped either: {delete_error:#}",
            reason(&error)
        )),
    }
}
