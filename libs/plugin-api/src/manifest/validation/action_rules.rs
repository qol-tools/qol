use crate::manifest::{ActionCatalog, ActionDeclaration, ActionType, PluginUid};
use anyhow::{bail, Result};
use std::collections::BTreeSet;

pub(super) fn validate_action_catalog(
    actions: &ActionCatalog,
    uid: Option<&PluginUid>,
) -> Result<BTreeSet<String>> {
    let mut executable = BTreeSet::new();

    for (action_id, action) in actions {
        validate_action_id(action_id)?;
        validate_action_declaration(action_id, action)?;
        validate_peer_declaration(action_id, action, uid)?;
        validate_switch(action_id, action, actions)?;
        if action.kind.is_executable() {
            executable.insert(action_id.clone());
        }
    }

    Ok(executable)
}

fn validate_peer_declaration(
    action_id: &str,
    action: &ActionDeclaration,
    uid: Option<&PluginUid>,
) -> Result<()> {
    if action.peer.is_none() {
        return Ok(());
    }
    if action.kind != ActionType::Run {
        bail!(
            "action catalog entry {:?} can only declare peer exposure when kind is run",
            action_id
        );
    }
    if uid.is_none() {
        bail!(
            "action catalog entry {:?} cannot declare peer exposure without a frozen [plugin].uid",
            action_id
        );
    }
    Ok(())
}

fn validate_switch(
    action_id: &str,
    action: &ActionDeclaration,
    actions: &ActionCatalog,
) -> Result<()> {
    let Some(switch) = &action.switch else {
        return Ok(());
    };
    if action.kind != ActionType::Run || action.continuous {
        bail!(
            "action catalog entry {:?} can only declare a switch when it runs once",
            action_id
        );
    }
    if switch.query.is_some() != switch.value.is_some() {
        bail!(
            "action catalog entry {:?} must name both the switch query and its value, or neither",
            action_id
        );
    }
    if switch.query.is_some() && action.args.is_some() {
        bail!(
            "action catalog entry {:?} cannot set args when the tray reads its switch",
            action_id
        );
    }
    let sides = [&switch.on, &switch.off];
    if switch.on == switch.off || sides.iter().any(|side| side.as_str() == action_id) {
        bail!(
            "action catalog entry {:?} needs two other actions for on and off",
            action_id
        );
    }
    let runs = |side: &&String| {
        actions
            .get(side.as_str())
            .is_some_and(|action| action.kind == ActionType::Run && action.switch.is_none())
    };
    if let Some(side) = sides.into_iter().find(|side| !runs(side)) {
        bail!(
            "action catalog entry {:?} switches to {:?}, which is not a run action",
            action_id,
            side
        );
    }
    let apart = |side: &&String| !actions[side.as_str()].shares_systems_with(action);
    if let Some(side) = sides.into_iter().find(apart) {
        bail!(
            "action catalog entry {:?} and {:?}, which it switches to, must run on the same systems",
            action_id,
            side
        );
    }
    Ok(())
}

fn validate_action_id(action_id: &str) -> Result<()> {
    if super::command_rules::is_valid_action_id(action_id) {
        return Ok(());
    }

    bail!("action catalog contains invalid action id {:?}", action_id)
}

fn validate_action_declaration(action_id: &str, action: &ActionDeclaration) -> Result<()> {
    if action.label.trim().is_empty() {
        bail!("action catalog entry {:?} has an empty label", action_id);
    }

    if let Some(fault) = action.systems_fault() {
        bail!("action catalog entry {:?} {fault}", action_id);
    }
    if let Some(fault) = action.result_fault() {
        bail!("action catalog entry {:?} {fault}", action_id);
    }
    validate_args(action_id, action.args.as_deref())?;
    validate_kind_contract(action_id, action)
}

fn validate_args(action_id: &str, args: Option<&[String]>) -> Result<()> {
    let Some(args) = args else {
        return Ok(());
    };

    if args.iter().all(|arg| !arg.contains('\0')) {
        return Ok(());
    }

    bail!("action catalog args for {:?} contain null bytes", action_id)
}

fn validate_kind_contract(action_id: &str, action: &ActionDeclaration) -> Result<()> {
    if action.continuous && !action.kind.is_executable() {
        bail!(
            "action catalog entry {:?} cannot be continuous unless it is executable",
            action_id
        );
    }
    if action.while_held && !action.continuous {
        bail!(
            "action catalog entry {:?} cannot set while_held unless it is continuous",
            action_id
        );
    }

    match action.kind {
        ActionType::Run | ActionType::Settings => {
            if action.config_key.is_none() {
                return Ok(());
            }
            bail!(
                "action catalog entry {:?} cannot set config_key unless kind is toggle-config",
                action_id
            )
        }
        ActionType::ToggleConfig => validate_toggle_config(action_id, action),
    }
}

pub(super) fn validate_continuous_action_transport(
    actions: &ActionCatalog,
    daemon: Option<&crate::manifest::DaemonConfig>,
) -> Result<()> {
    if !actions.values().any(|action| action.continuous) {
        return Ok(());
    }

    if daemon.is_some_and(|daemon| daemon.enabled && daemon.socket.is_some()) {
        return Ok(());
    }

    bail!("continuous actions require an enabled daemon with a socket")
}

fn validate_toggle_config(action_id: &str, action: &ActionDeclaration) -> Result<()> {
    if action.args.is_some() {
        bail!(
            "action catalog entry {:?} cannot set args when kind is toggle-config",
            action_id
        );
    }

    if action
        .config_key
        .as_deref()
        .is_some_and(|key| !key.is_empty())
    {
        return Ok(());
    }

    bail!(
        "action catalog entry {:?} must set config_key when kind is toggle-config",
        action_id
    )
}
