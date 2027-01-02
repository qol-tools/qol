use super::action_name::{action_name, action_result, ActionResult, DeclaredResult, DeclaredVerb};
pub use qol_conventions::plugin_id::{PluginId, PluginUid};
pub use qol_platform::Permission;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};

pub type ActionCatalog = indexmap::IndexMap<String, ActionDeclaration>;

const OPEN_ACTION: &str = "open";

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum LauncherKind {
    App,
    Flow,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct LauncherSpec {
    pub kind: LauncherKind,
    pub title: String,
    #[serde(default)]
    pub prompt: Option<String>,
    #[serde(default)]
    pub query: Option<String>,
    #[serde(default)]
    pub row_actions: Vec<qol_config::contract::RowActionSpec>,
    #[serde(default)]
    pub enter: Option<crate::launcher_flows::FlowEnter>,
    #[serde(default)]
    pub panel: Option<crate::launcher_flows::FlowPanel>,
    #[serde(default)]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct PluginManifest {
    #[serde(default = "super::default_manifest_version")]
    pub manifest_version: u32,
    pub plugin: PluginInfo,
    pub menu: MenuConfig,
    #[serde(default)]
    pub daemon: Option<DaemonConfig>,
    #[serde(default)]
    pub dependencies: Option<Dependencies>,
    #[serde(default)]
    pub runtime: Option<RuntimeConfig>,
    #[serde(default, rename = "action")]
    pub actions: ActionCatalog,
    #[serde(default)]
    pub capabilities: Capabilities,
    #[serde(default)]
    pub build: BuildInfo,
    #[serde(default)]
    pub traits: Option<serde_json::Value>,
    #[serde(default)]
    pub config: ConfigDeclarations,
    #[serde(default)]
    pub shortcuts: Vec<ShortcutDeclaration>,
    #[serde(default)]
    pub launcher: Option<LauncherSpec>,
    #[serde(default)]
    pub default_for: Vec<DefaultFor>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeclaredAction {
    pub id: String,
    pub label: String,
    pub kind: ActionType,
    pub picture: Option<String>,
    pub hotkey: bool,
    pub switch: Option<SwitchDeclaration>,
}

impl PluginManifest {
    pub fn executable_actions(&self) -> Vec<DeclaredAction> {
        if !self.actions.is_empty() {
            return self.catalog_executable_actions(ActionDeclaration::runs_here);
        }

        self.legacy_menu_executable_actions()
    }

    pub fn elsewhere_actions(&self) -> Vec<DeclaredAction> {
        self.catalog_executable_actions(|action| !action.runs_here())
    }

    pub fn plugin_actions(&self) -> Vec<DeclaredAction> {
        let flipped_by_tray = |action: &DeclaredAction| {
            action
                .switch
                .as_ref()
                .is_some_and(|switch| switch.state().is_some())
        };
        self.executable_actions()
            .into_iter()
            .filter(|action| !flipped_by_tray(action))
            .collect()
    }

    pub fn executable_action_ids(&self) -> BTreeSet<String> {
        self.executable_actions()
            .into_iter()
            .map(|action| action.id)
            .collect()
    }

    pub fn hotkey_action_ids(&self) -> BTreeSet<String> {
        self.executable_actions()
            .into_iter()
            .filter(|action| action.hotkey)
            .map(|action| action.id)
            .collect()
    }

    pub fn action_result(&self, ran: &str) -> Option<ActionResult> {
        action_result(&self.actions, ran)
    }

    pub fn launcher_actions(&self) -> Vec<DeclaredAction> {
        let only_while_held = |id: &str| {
            self.actions
                .get(id)
                .is_some_and(|declared| declared.while_held)
        };
        let has_own_entry = |id: &str| {
            let exported = self.shortcuts.iter().any(|shortcut| {
                shortcut.enabled && shortcut.export_to_launcher && shortcut.action == id
            });
            exported || (self.launcher.is_some() && id == OPEN_ACTION)
        };
        self.executable_actions()
            .into_iter()
            .filter(|action| action.kind == ActionType::Run && action.hotkey)
            .filter(|action| !only_while_held(&action.id) && !has_own_entry(&action.id))
            .collect()
    }

    pub fn catalog_runtime_args(&self, action_id: &str) -> Option<Vec<String>> {
        let action = self.actions.get(action_id)?;
        if !action.kind.is_executable() {
            return None;
        }

        Some(
            action
                .args
                .clone()
                .unwrap_or_else(|| vec![action_id.to_string()]),
        )
    }

    fn catalog_executable_actions(
        &self,
        wanted: impl Fn(&ActionDeclaration) -> bool,
    ) -> Vec<DeclaredAction> {
        let toggle_picture = |side: &str| {
            self.actions.values().find_map(|toggle| {
                let switch = toggle.switch.as_ref()?;
                let flips = switch.on == side || switch.off == side;
                flips.then(|| toggle.picture.clone())?
            })
        };
        self.actions
            .iter()
            .filter(|(_, action)| action.kind.is_executable() && wanted(action))
            .map(|(id, action)| DeclaredAction {
                id: id.clone(),
                label: action_name(&self.actions, id).unwrap_or_else(|| action.label.clone()),
                kind: action.kind,
                picture: action.picture.clone().or_else(|| toggle_picture(id)),
                hotkey: action.hotkey,
                switch: action.switch.clone(),
            })
            .collect()
    }

    fn legacy_menu_executable_actions(&self) -> Vec<DeclaredAction> {
        let mut actions = Vec::new();
        collect_legacy_menu_executable_actions(&self.menu.items, &mut actions);
        actions
    }
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct ConfigDeclarations {
    #[serde(default)]
    pub default_scope: Option<ConfigScope>,
    #[serde(default)]
    pub scope: HashMap<String, ConfigScope>,
}

impl ConfigDeclarations {
    pub fn scope_for(&self, field: &str) -> ConfigScope {
        self.scope
            .get(field)
            .copied()
            .or_else(|| (field == qol_config::contract::TITLE_BAR_KEY).then_some(ConfigScope::Os))
            .or(self.default_scope)
            .unwrap_or_default()
    }
}

#[derive(Debug, Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum ConfigScope {
    #[default]
    #[serde(alias = "any")]
    Core,
    Os,
    Device,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct BuildInfo {
    #[serde(default)]
    pub commit: Option<String>,
    #[serde(default)]
    pub features: Vec<String>,
    #[serde(default)]
    pub test_platforms: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RuntimeConfig {
    pub command: String,
    #[serde(default)]
    pub actions: Option<HashMap<String, Vec<String>>>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct ActionDeclaration {
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verb: Option<DeclaredVerb>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thing: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<DeclaredResult>,
    #[serde(default = "default_action_kind")]
    pub kind: ActionType,
    #[serde(default)]
    pub continuous: bool,
    #[serde(default)]
    pub while_held: bool,
    #[serde(default)]
    pub args: Option<Vec<String>>,
    #[serde(default)]
    pub config_key: Option<String>,
    #[serde(default)]
    pub checked: bool,
    #[serde(default)]
    pub picture: Option<String>,
    #[serde(default = "default_true")]
    pub hotkey: bool,
    #[serde(default)]
    pub switch: Option<SwitchDeclaration>,
    #[serde(default)]
    pub peer: Option<qol_config::contract::PeerExposure>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platforms: Option<Vec<String>>,
}

impl ActionDeclaration {
    pub fn runs_here(&self) -> bool {
        super::supports_current_platform(&self.platforms)
    }

    pub(super) fn result_fault(&self) -> Option<&'static str> {
        let verb = super::action_name::parts(self).map(|(verb, _)| verb);
        self.result.as_ref()?.fault(verb)
    }

    pub(super) fn systems_fault(&self) -> Option<String> {
        qol_config::platform::platforms_fault(self.platforms.as_deref())
    }

    pub(super) fn shares_systems_with(&self, other: &Self) -> bool {
        qol_config::platform::same_platforms(&self.platforms, &other.platforms)
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct SwitchDeclaration {
    pub on: String,
    pub off: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
}

impl SwitchDeclaration {
    pub fn state(&self) -> Option<(&str, &str)> {
        self.query.as_deref().zip(self.value.as_deref())
    }

    pub fn other_side(&self, answer: &serde_json::Value) -> Option<&str> {
        let (_, value) = self.state()?;
        let on = value
            .split('.')
            .try_fold(answer, |answer, key| answer.get(key))?
            .as_bool()?;
        Some(if on { &self.off } else { &self.on })
    }
}

fn default_action_kind() -> ActionType {
    ActionType::Run
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct DefaultFor {
    pub role: String,
    pub action: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ShortcutDeclaration {
    pub id: String,
    pub name: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_true")]
    pub export_to_launcher: bool,
    #[serde(default = "default_shortcut_action")]
    pub action: String,
    #[serde(default)]
    pub app_window: bool,
}

fn default_true() -> bool {
    true
}

fn default_shortcut_action() -> String {
    OPEN_ACTION.to_string()
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct Dependencies {
    #[serde(default)]
    pub binaries: Vec<BinaryDependency>,
    #[serde(default)]
    pub system: Vec<SystemDependency>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct BinaryDependency {
    pub name: String,
    pub repo: String,
    pub pattern: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct SystemDependency {
    pub name: String,
    pub platforms: Vec<String>,
    pub min_version: String,
    pub license: String,
    pub url: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct PluginInfo {
    #[serde(default)]
    pub id: Option<PluginId>,
    #[serde(default)]
    pub uid: Option<PluginUid>,
    pub name: String,
    pub description: String,
    pub version: String,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub platforms: Option<Vec<String>>,
    #[serde(default)]
    pub icon: Option<String>,
}

impl PluginInfo {
    pub fn supports_current_platform(&self) -> bool {
        super::supports_current_platform(&self.platforms)
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct MenuConfig {
    pub label: String,
    pub items: Vec<MenuItem>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum MenuItem {
    Action {
        id: String,
        label: String,
        action: ActionType,
        #[serde(default)]
        config_key: Option<String>,
    },
    Checkbox {
        id: String,
        label: String,
        #[serde(default)]
        checked: bool,
        action: ActionType,
        #[serde(default)]
        config_key: Option<String>,
    },
    Separator,
    Submenu {
        id: String,
        label: String,
        items: Vec<MenuItem>,
    },
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ActionType {
    Run,
    Settings,
    #[serde(rename = "toggle-config")]
    ToggleConfig,
}

impl ActionType {
    pub fn is_executable(self) -> bool {
        matches!(self, Self::Run | Self::Settings)
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct DaemonConfig {
    pub enabled: bool,
    pub command: String,
    #[serde(default)]
    pub socket: Option<String>,
    #[serde(default)]
    pub port: Option<u16>,
    #[serde(default)]
    pub extra_ports: Vec<NamedPort>,
    #[serde(default)]
    pub inherit_listener: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct NamedPort {
    pub name: String,
    pub port: u16,
    #[serde(default)]
    pub protocol: PortProtocol,
}

#[derive(Debug, Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum PortProtocol {
    #[default]
    Tcp,
    Udp,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct Capabilities {
    #[serde(default)]
    pub serial: bool,
    #[serde(default)]
    pub gpui: bool,
    #[serde(default)]
    pub doctor: bool,
    #[serde(default)]
    pub release_host: bool,
    #[serde(default)]
    pub headless: bool,
    #[serde(default)]
    pub permissions: Vec<Permission>,
    #[serde(default)]
    pub peer_trust: Option<PeerTrust>,
    #[serde(flatten)]
    pub extras: HashMap<String, toml::Value>,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
pub enum PeerTrust {
    #[serde(rename = "pointz-v1")]
    PointzV1,
}

fn collect_legacy_menu_executable_actions(items: &[MenuItem], actions: &mut Vec<DeclaredAction>) {
    for item in items {
        match item {
            MenuItem::Action {
                id, label, action, ..
            } => actions.push(DeclaredAction {
                id: id.clone(),
                label: label.clone(),
                kind: *action,
                picture: None,
                hotkey: true,
                switch: None,
            }),
            MenuItem::Submenu { items, .. } => {
                collect_legacy_menu_executable_actions(items, actions);
            }
            MenuItem::Checkbox { .. } | MenuItem::Separator => {}
        }
    }
}
