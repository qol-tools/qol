use anyhow::{bail, Result};

use super::action_name::{action_name, parts, GLIDES, STEPS, SWITCHES};
use super::{ActionCatalog, ActionDeclaration, ActionType, DeclaredVerb, PluginManifest, Verb};

pub fn check_action_names(manifest: &PluginManifest) -> Result<()> {
    for (id, action) in &manifest.actions {
        check_parts(id, action)?;
        check_held_key(id, action)?;
        check_label(&manifest.actions, id, action)?;
    }
    Ok(())
}

fn is_side(verb: Verb) -> bool {
    SWITCHES
        .into_iter()
        .any(|(_, on, off)| on == verb || off == verb)
}

fn check_parts(id: &str, action: &ActionDeclaration) -> Result<()> {
    if action.verb.is_none() && action.thing.is_none() {
        return Ok(());
    }
    if let Some(DeclaredVerb::Unlisted(verb)) = &action.verb {
        bail!("action {id:?} has the verb {verb:?}, which Verb in libs/plugin-api does not list");
    }
    let Some((verb, _)) = parts(action) else {
        bail!("action {id:?} needs both a verb and a thing");
    };
    let flips = action.switch.is_some() || action.kind == ActionType::ToggleConfig;
    if flips != verb.sides().is_some() {
        bail!("action {id:?} has the verb {verb:?}: a switch, and nothing else, takes toggle or toggle-mute");
    }
    if is_side(verb) && action.hotkey {
        bail!("action {id:?} has the verb {verb:?}, so it needs a switch action that names it");
    }
    Ok(())
}

fn check_held_key(id: &str, action: &ActionDeclaration) -> Result<()> {
    let Some((verb, _)) = parts(action) else {
        return Ok(());
    };
    let glides = GLIDES.contains(&verb);
    if action.while_held != glides {
        bail!("action {id:?} has the verb {verb:?}: a glide, and nothing else, is while_held");
    }
    if action.continuous != (glides || STEPS.contains(&verb)) {
        bail!("action {id:?} has the verb {verb:?}: a step up or down or a glide, and nothing else, is continuous");
    }
    Ok(())
}

fn check_label(actions: &ActionCatalog, id: &str, action: &ActionDeclaration) -> Result<()> {
    let Some(name) = action_name(actions, id) else {
        return Ok(());
    };
    if action.label == name {
        return Ok(());
    }
    bail!(
        "action {id:?} is labelled {:?}, but its verb and thing read {name:?}",
        action.label
    )
}
