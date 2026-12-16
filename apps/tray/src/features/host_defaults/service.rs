use super::catalog::{self, Declaration, InstalledPlugin};
use super::claim::{self, Env};
use super::held;
use super::intent::IntentStore;
use super::slot::LiveSlots;
use super::store;
use crate::hotkeys::HotkeyLayers;
use anyhow::{bail, Context, Result};
use qol_host_defaults::{
    host, row_text, HostDefaults, Ledger, Lifetime, ReleaseOutcome, Report, Role, RowControl,
};

pub(crate) const ROW_QUERY: &str = "host_default";
pub(crate) const ROW_ACTION: &str = "host_default_toggle";

#[derive(Clone, Debug)]
pub(crate) struct PluginRow {
    pub label: String,
    pub description: String,
    pub control: RowControl,
}

pub(crate) fn row_for_plugin(plugin_id: &str) -> Option<PluginRow> {
    let plugin = catalog::load_plugin(plugin_id)?;
    let declaration = plugin.main_declaration()?;
    let host = host();
    let ledger = store::ledger().ok();
    let held = is_held(&host, ledger.as_ref(), &declaration);
    let lifetime = store::lifetime_for_role(declaration.role);
    let companions: Vec<(Report, Lifetime)> = plugin
        .companions_of(declaration.role)
        .iter()
        .map(|companion| {
            (
                host.probe(companion.role),
                store::lifetime_for_role(companion.role),
            )
        })
        .collect();
    let report = host
        .probe(declaration.role)
        .with_companions(lifetime, &companions);
    let text = row_text(&report, held, lifetime)?;
    Some(PluginRow {
        label: text.label,
        description: text.description,
        control: text.control,
    })
}

pub(crate) fn toggle_for_plugin(plugin_id: &str) -> Result<Option<PluginRow>> {
    let Some(plugin) = catalog::load_plugin(plugin_id) else {
        return Ok(None);
    };
    let Some(declaration) = plugin.main_declaration() else {
        return Ok(None);
    };
    let companions = plugin.companions_of(declaration.role);
    let host = host();
    let ledger = store::ledger().ok();
    if is_held(&host, ledger.as_ref(), &declaration) {
        release_with_companions(
            declaration.role,
            &companions,
            |companion| is_held(&host, ledger.as_ref(), companion),
            release_role,
        )?;
    } else {
        claim_with_companions(
            &declaration,
            &companions,
            |companion| {
                host.probe(companion.role)
                    .admits(store::lifetime_for_role(companion.role))
            },
            claim_declared,
            claim_on_host,
        )?;
    }
    Ok(row_for_plugin(plugin_id))
}

fn claim_with_companions(
    declaration: &Declaration,
    companions: &[Declaration],
    admits: impl Fn(&Declaration) -> bool,
    claim_main: impl FnOnce(&Declaration) -> Result<()>,
    claim_companion: impl Fn(&Declaration) -> Result<()>,
) -> Result<()> {
    claim_main(declaration)?;
    let refused: Vec<String> = companions
        .iter()
        .filter(|companion| admits(companion))
        .filter_map(|companion| {
            claim_companion(companion)
                .err()
                .map(|error| format!("{}: {error:#}", companion.role.id()))
        })
        .collect();
    if refused.is_empty() {
        return Ok(());
    }
    bail!(
        "{} was taken, but not {}",
        declaration.role.id(),
        refused.join("; ")
    )
}

fn release_with_companions(
    role: Role,
    companions: &[Declaration],
    holds: impl Fn(&Declaration) -> bool,
    release: impl Fn(Role) -> Result<ReleaseOutcome>,
) -> Result<()> {
    for companion in companions.iter().filter(|companion| holds(companion)) {
        release(companion.role)?;
    }
    release(role).map(drop)
}

pub(super) fn claim_declared(declaration: &Declaration) -> Result<()> {
    let intents = IntentStore::active()?;
    remember_claim(&intents, declaration, claim_on_host)
}

pub(super) fn release_role(role: Role) -> Result<ReleaseOutcome> {
    let intents = IntentStore::active()?;
    forget_release(&intents, role, release_on_host)
}

fn remember_claim(
    intents: &IntentStore,
    declaration: &Declaration,
    claim: impl FnOnce(&Declaration) -> Result<()>,
) -> Result<()> {
    claim(declaration)?;
    intents
        .set(declaration.role, &declaration.plugin_id)
        .context("the host changed but your choice could not be saved to the profile")
}

fn forget_release(
    intents: &IntentStore,
    role: Role,
    release: impl FnOnce(Role) -> Result<ReleaseOutcome>,
) -> Result<ReleaseOutcome> {
    let outcome = release(role)?;
    intents
        .clear(role)
        .context("the host changed back but your choice could not be cleared in the profile")?;
    Ok(outcome)
}

pub(super) fn claim_on_host(declaration: &Declaration) -> Result<()> {
    let host = host();
    let ledger = store::ledger()?;
    let layers = HotkeyLayers::active()?;
    let env = Env {
        host: &host,
        ledger: &ledger,
        layers: &layers,
        slots: &LiveSlots,
        exec: crate::installer::stand_in::recorded_binary()
            .context("locating the qol-tray binary")?,
        lifetime: store::lifetime_for_role(declaration.role),
    };
    claim::claim(&env, declaration)
}

fn release_on_host(role: Role) -> Result<ReleaseOutcome> {
    let host = host();
    let ledger = store::ledger()?;
    let layers = HotkeyLayers::active()?;
    let env = Env {
        host: &host,
        ledger: &ledger,
        layers: &layers,
        slots: &LiveSlots,
        exec: std::path::PathBuf::new(),
        lifetime: store::lifetime_for_role(role),
    };
    claim::release(&env, role, &declarations_for(role, &catalog::installed()))
}

pub(super) fn declarations_for(role: Role, plugins: &[InstalledPlugin]) -> Vec<Declaration> {
    plugins
        .iter()
        .filter_map(|plugin| plugin.declaration_for(role))
        .collect()
}

pub(crate) fn row_json(row: &PluginRow) -> serde_json::Value {
    let (control, on, button) = match &row.control {
        RowControl::Switch { on } => ("switch", *on, None),
        RowControl::Button { label } => ("button", false, Some(label.as_str())),
        RowControl::ReadOnly => ("read_only", false, None),
    };
    serde_json::json!({
        "label": row.label,
        "description": row.description,
        "on": on,
        "control": control,
        "button": button,
    })
}

pub(super) fn is_held(
    host: &impl HostDefaults,
    ledger: Option<&Ledger>,
    declaration: &Declaration,
) -> bool {
    let holder = ledger.and_then(|ledger| match ledger.holder(declaration.role) {
        Ok(holder) => holder,
        Err(error) => {
            log::warn!("host defaults: ledger unreadable: {error:#}");
            None
        }
    });
    held::is_held(
        holder.as_deref(),
        &declaration.plugin_id,
        || declaration.role.is_slot() && slot_is_bound(host, declaration),
        || slot_is_shadowed(host, declaration),
    )
}

fn slot_keys(host: &impl HostDefaults, declaration: &Declaration) -> Vec<String> {
    host.slot_route(declaration.role)
        .map(|route| route.keys)
        .unwrap_or_default()
}

fn slot_is_bound(host: &impl HostDefaults, declaration: &Declaration) -> bool {
    let keys = slot_keys(host, declaration);
    let bindings = HotkeyLayers::active()
        .and_then(|layers| layers.load())
        .map(|config| config.hotkeys);
    let Ok(bindings) = bindings else {
        return false;
    };
    held::bound_on_every_key(
        &keys,
        &bindings,
        &declaration.uid,
        &declaration.action,
        crate::doctor::normalize_combo,
    )
}

fn slot_is_shadowed(host: &impl HostDefaults, declaration: &Declaration) -> bool {
    let keys = slot_keys(host, declaration);
    !crate::doctor::shadowed_combos(&keys).is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugins::PluginUid;
    use qol_host_defaults::{Owner, Restore, State};
    use std::cell::RefCell;

    fn declaration() -> Declaration {
        Declaration {
            plugin_id: "qol-shot".to_string(),
            uid: PluginUid::new("uid-shot"),
            role: Role::SlotScreenshot,
            action: "screenshot".to_string(),
        }
    }

    fn intent_store(dir: &tempfile::TempDir) -> IntentStore {
        IntentStore::at(dir.path().join("core").join("default-roles.json"))
    }

    fn remembered(store: &IntentStore) -> Vec<(String, String)> {
        store.load().expect("load").roles.into_iter().collect()
    }

    #[test]
    fn a_successful_claim_writes_the_intent() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = intent_store(&dir);

        remember_claim(&store, &declaration(), |_| Ok(())).expect("claim");

        assert_eq!(
            remembered(&store),
            vec![("slot.screenshot".to_string(), "qol-shot".to_string())]
        );
    }

    #[test]
    fn a_refused_claim_writes_no_intent() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = intent_store(&dir);

        let result = remember_claim(&store, &declaration(), |_| {
            Err(anyhow::anyhow!("the system keeps a binding"))
        });

        assert!(result.is_err());
        assert!(remembered(&store).is_empty());
    }

    #[test]
    fn a_successful_release_clears_the_intent() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = intent_store(&dir);
        remember_claim(&store, &declaration(), |_| Ok(())).expect("claim");

        let outcome = forget_release(&store, Role::SlotScreenshot, |_| {
            Ok(ReleaseOutcome::Restored)
        })
        .expect("release");

        assert_eq!(outcome, ReleaseOutcome::Restored);
        assert!(remembered(&store).is_empty());
    }

    #[test]
    fn a_failed_release_keeps_the_intent() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = intent_store(&dir);
        remember_claim(&store, &declaration(), |_| Ok(())).expect("claim");

        let result = forget_release(&store, Role::SlotScreenshot, |_| {
            Err(anyhow::anyhow!("dconf is gone"))
        });

        assert!(result.is_err());
        assert_eq!(remembered(&store).len(), 1);
    }

    #[test]
    fn a_slot_row_on_a_resident_host_says_it_goes_back() {
        let report = Report {
            role: Role::SlotWindowSwitcher,
            state: State::Silent,
            owner: Owner::Named("Cinnamon".to_string()),
            triggers: vec!["Alt+Tab".to_string()],
            kept: Vec::new(),
            restore: Restore::Exact,
            lifetimes: vec![Lifetime::PortableSession],
        };
        let lifetime = store::lifetime_for_role(report.role);

        let row = row_text(&report, false, lifetime).expect("row");

        assert_eq!(row.control, RowControl::Switch { on: false });
        assert_eq!(
            row.description,
            "Takes over: Alt+Tab. Goes back when qol stops."
        );
    }

    fn plugin_declaring(id: &str, roles: &[&str]) -> InstalledPlugin {
        let declared: String = roles
            .iter()
            .map(|role| format!("\n[[default_for]]\nrole = \"{role}\"\naction = \"go\"\n"))
            .collect();
        let text = format!(
            "[plugin]\nid = \"{id}\"\nname = \"{id}\"\ndescription = \"\"\nversion = \"1.0.0\"\n\n[menu]\nlabel = \"{id}\"\nitems = []\n\n[action.go]\nlabel = \"Go\"\nargs = [\"go\"]\n{declared}"
        );
        InstalledPlugin {
            id: id.to_string(),
            root: std::path::PathBuf::new(),
            manifest: toml::from_str(&text).expect("manifest"),
        }
    }

    #[test]
    fn only_plugins_declaring_the_role_are_released_with_it() {
        let plugins = [
            plugin_declaring("qol-shot", &["slot.screenshot"]),
            plugin_declaring("qol-launcher", &["slot.launcher"]),
            plugin_declaring("qol-both", &["slot.launcher", "slot.screenshot"]),
            plugin_declaring("qol-none", &[]),
        ];

        let declared = declarations_for(Role::SlotScreenshot, &plugins);

        let ids: Vec<&str> = declared.iter().map(|d| d.plugin_id.as_str()).collect();
        assert_eq!(ids, vec!["qol-shot", "qol-both"]);
        assert!(declared.iter().all(|d| d.role == Role::SlotScreenshot));
        assert!(declarations_for(Role::SlotDictation, &plugins).is_empty());
    }

    fn explorer(role: Role) -> Declaration {
        Declaration {
            plugin_id: "qol-x".to_string(),
            uid: PluginUid::new("uid-x"),
            role,
            action: "open".to_string(),
        }
    }

    #[test]
    fn turning_a_row_on_claims_the_main_role_then_every_admitted_companion() {
        let main = explorer(Role::FolderOpen);
        let companions = [
            explorer(Role::SlotFileManager),
            explorer(Role::SlotLauncher),
        ];
        let cases: [(&str, bool, &[Role], Option<&str>); 4] = [
            ("every companion admitted and taken", false, &[], None),
            ("a companion the host refuses is skipped", true, &[], None),
            (
                "a companion that cannot be taken is named",
                false,
                &[Role::SlotFileManager],
                Some("folder.open was taken, but not slot.file_manager: Super+E is held"),
            ),
            (
                "the error lists only the refused companions",
                false,
                &[Role::SlotFileManager, Role::SlotLauncher],
                Some("slot.file_manager: Super+E is held; slot.launcher: Super+E is held"),
            ),
        ];
        for (label, launcher_refused, failing, error) in cases {
            let claimed = RefCell::new(Vec::new());
            let result = claim_with_companions(
                &main,
                &companions,
                |companion| !(launcher_refused && companion.role == Role::SlotLauncher),
                |declaration| {
                    claimed.borrow_mut().push(declaration.role);
                    Ok(())
                },
                |companion| {
                    claimed.borrow_mut().push(companion.role);
                    if failing.contains(&companion.role) {
                        anyhow::bail!("Super+E is held");
                    }
                    Ok(())
                },
            );
            let mut expected = vec![Role::FolderOpen, Role::SlotFileManager];
            if !launcher_refused {
                expected.push(Role::SlotLauncher);
            }
            assert_eq!(claimed.into_inner(), expected, "case: {label}");
            match error {
                None => assert!(result.is_ok(), "case: {label}"),
                Some(text) => {
                    let message = format!("{:#}", result.expect_err(label));
                    assert!(message.contains(text), "case: {label}: {message}");
                }
            }
        }
    }

    #[test]
    fn a_refused_main_role_takes_no_companion() {
        let claimed = RefCell::new(Vec::new());
        let result = claim_with_companions(
            &explorer(Role::FolderOpen),
            &[explorer(Role::SlotFileManager)],
            |_| true,
            |_| Err(anyhow::anyhow!("no home folder")),
            |companion| {
                claimed.borrow_mut().push(companion.role);
                Ok(())
            },
        );
        assert!(result.is_err());
        assert!(claimed.into_inner().is_empty());
    }

    #[test]
    fn turning_a_row_off_releases_held_companions_before_the_main_role() {
        let cases: [(&str, &[Role], Vec<Role>); 3] = [
            (
                "a held companion goes first",
                &[Role::SlotFileManager],
                vec![Role::SlotFileManager, Role::FolderOpen],
            ),
            (
                "a companion not held is left alone",
                &[],
                vec![Role::FolderOpen],
            ),
            (
                "every held companion is released",
                &[Role::SlotFileManager, Role::SlotLauncher],
                vec![Role::SlotFileManager, Role::SlotLauncher, Role::FolderOpen],
            ),
        ];
        for (label, held, expected) in cases {
            let released = RefCell::new(Vec::new());
            release_with_companions(
                Role::FolderOpen,
                &[
                    explorer(Role::SlotFileManager),
                    explorer(Role::SlotLauncher),
                ],
                |companion| held.contains(&companion.role),
                |role| {
                    released.borrow_mut().push(role);
                    Ok(ReleaseOutcome::Restored)
                },
            )
            .expect(label);
            assert_eq!(released.into_inner(), expected, "case: {label}");
        }
    }

    #[test]
    fn a_failed_companion_release_keeps_the_main_role() {
        let released = RefCell::new(Vec::new());
        let result = release_with_companions(
            Role::FolderOpen,
            &[explorer(Role::SlotFileManager)],
            |_| true,
            |role| {
                released.borrow_mut().push(role);
                if role == Role::SlotFileManager {
                    anyhow::bail!("dconf is gone");
                }
                Ok(ReleaseOutcome::Restored)
            },
        );
        assert!(result.is_err());
        assert_eq!(released.into_inner(), vec![Role::SlotFileManager]);
    }

    #[test]
    fn json_shape_for_each_control() {
        let cases = [
            (
                RowControl::Switch { on: true },
                serde_json::json!({"label": "L", "description": "D", "on": true, "control": "switch", "button": null}),
            ),
            (
                RowControl::Button {
                    label: "Allow".to_string(),
                },
                serde_json::json!({"label": "L", "description": "D", "on": false, "control": "button", "button": "Allow"}),
            ),
            (
                RowControl::ReadOnly,
                serde_json::json!({"label": "L", "description": "D", "on": false, "control": "read_only", "button": null}),
            ),
        ];
        for (control, expected) in cases {
            let row = PluginRow {
                label: "L".to_string(),
                description: "D".to_string(),
                control,
            };
            assert_eq!(row_json(&row), expected);
        }
    }

    #[test]
    fn the_settings_contract_names_are_stable() {
        assert_eq!(ROW_QUERY, "host_default");
        assert_eq!(ROW_ACTION, "host_default_toggle");
    }
}
