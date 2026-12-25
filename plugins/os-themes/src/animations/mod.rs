mod platform;
#[cfg(test)]
mod tests;

use std::marker::PhantomData;

use anyhow::{bail, Result};
use qol_host_session::{
    HostMutation, Lifetime, MutationId, Residency, SessionSnapshot, SessionStore,
};
use serde::{Deserialize, Serialize};

pub(crate) use platform::Platform;

const OWNER: &str = "host";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Switch {
    pub group: &'static str,
    pub name: &'static str,
    pub off: &'static str,
}

impl Switch {
    fn id(&self) -> String {
        format!("{}@{}", self.group, self.name)
    }
}

pub(crate) trait AnimationHost {
    fn switches() -> Result<&'static [Switch]>;
    fn read(group: &str, name: &str) -> Result<String>;
    fn write(group: &str, name: &str, value: &str) -> Result<()>;
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum State {
    Untouched,
    Unrestored(Vec<String>),
    Off,
    Animating(Vec<String>),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SwitchSnapshot {
    schema_version: u32,
    id: String,
    group: String,
    name: String,
    value: String,
}

impl SessionSnapshot for SwitchSnapshot {
    const SCHEMA_VERSION: u32 = 1;
    const SUBDIR: &'static str = "system-animations";

    fn id(&self) -> &str {
        &self.id
    }

    fn schema_version(&self) -> u32 {
        self.schema_version
    }
}

struct Silence<H> {
    switch: Switch,
    host: PhantomData<H>,
}

impl<H: AnimationHost> HostMutation for Silence<H> {
    type Snapshot = SwitchSnapshot;

    fn owner(&self) -> &str {
        OWNER
    }

    fn id(&self) -> MutationId {
        self.switch.id()
    }

    fn lifetime(&self) -> Lifetime {
        Lifetime::PortableSession
    }

    fn capture(&self) -> Result<SwitchSnapshot> {
        Ok(SwitchSnapshot {
            schema_version: SwitchSnapshot::SCHEMA_VERSION,
            id: self.switch.id(),
            group: self.switch.group.to_string(),
            name: self.switch.name.to_string(),
            value: H::read(self.switch.group, self.switch.name)?,
        })
    }

    fn restore(snapshot: SwitchSnapshot) -> Result<()> {
        H::write(&snapshot.group, &snapshot.name, &snapshot.value)
    }
}

pub(crate) fn apply(turn_off: bool) {
    if let Err(error) = reconcile::<Platform>(&store(), turn_off) {
        log::warn!("system animations: {error:#}");
    }
}

pub(crate) fn release_on_exit() {
    let report = store().release_session::<Silence<Platform>>(OWNER, Residency::Portable);
    if report.restored > 0 || report.failed > 0 {
        log::info!(
            "animation exit restore: restored={} failed={}",
            report.restored,
            report.failed
        );
    }
}

pub(crate) fn inspect(turn_off: bool) -> Result<State> {
    let recorded =
        crate::platform::session_store::session_path(SwitchSnapshot::SUBDIR).map(SessionStore::new);
    state::<Platform>(recorded.as_ref(), turn_off)
}

pub(crate) fn store() -> SessionStore {
    SessionStore::new(crate::platform::session_store::session_subdir(
        SwitchSnapshot::SUBDIR,
    ))
}

fn reconcile<H: AnimationHost>(store: &SessionStore, turn_off: bool) -> Result<()> {
    if !turn_off {
        return restore::<H>(store);
    }
    let failures = H::switches()?
        .iter()
        .filter_map(|switch| {
            let error = silence::<H>(store, *switch).err()?;
            Some(format!("{}: {error:#}", switch.id()))
        })
        .collect::<Vec<_>>();
    if failures.is_empty() {
        return Ok(());
    }
    bail!("could not turn off {}", failures.join("; "))
}

pub(crate) fn silence<H: AnimationHost>(store: &SessionStore, switch: Switch) -> Result<()> {
    if H::read(switch.group, switch.name)? == switch.off {
        return Ok(());
    }
    store.claim(&Silence::<H> {
        switch,
        host: PhantomData,
    })?;
    H::write(switch.group, switch.name, switch.off)
}

fn restore<H: AnimationHost>(store: &SessionStore) -> Result<()> {
    let report = store.release_residency::<Silence<H>>(OWNER);
    if report.failed == 0 && report.unreadable == 0 {
        return Ok(());
    }
    bail!(
        "{} values could not be restored and {} records could not be read",
        report.failed,
        report.unreadable
    )
}

fn state<H: AnimationHost>(recorded: Option<&SessionStore>, turn_off: bool) -> Result<State> {
    if !turn_off {
        return unrestored(recorded);
    }
    let mut animating = Vec::new();
    for switch in H::switches()? {
        if H::read(switch.group, switch.name)? != switch.off {
            animating.push(switch.id());
        }
    }
    if animating.is_empty() {
        return Ok(State::Off);
    }
    Ok(State::Animating(animating))
}

fn unrestored(recorded: Option<&SessionStore>) -> Result<State> {
    let Some(store) = recorded else {
        return Ok(State::Untouched);
    };
    let mut ids = store.owner_store(OWNER).ids::<SwitchSnapshot>()?;
    if ids.is_empty() {
        return Ok(State::Untouched);
    }
    ids.sort();
    Ok(State::Unrestored(ids))
}
