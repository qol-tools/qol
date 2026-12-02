use std::path::{Path, PathBuf};

use anyhow::{anyhow, Context, Result};
use serde::Serialize;
use serde_json::{Map, Value};

use crate::setup::{account_homes_in, ClaudeAccountHome};

const DEFAULTS: &str = "defaults";
const CLAUDE: &str = "claude";
const DEVICES: &str = "devices";
const CLAUDE_HOME: &str = ".claude";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Account,
    Forks,
}

impl Role {
    fn key(self) -> &'static str {
        match self {
            Role::Account => "account",
            Role::Forks => "forks",
        }
    }

    fn fallbacks(self) -> &'static [Role] {
        match self {
            Role::Account => &[Role::Account],
            Role::Forks => &[Role::Forks, Role::Account],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Source {
    OneOff,
    ThisPc,
    AllPcs,
    BuiltIn,
}

impl Source {
    pub fn label(self) -> &'static str {
        match self {
            Source::OneOff => "this launch only",
            Source::ThisPc => "this PC",
            Source::AllPcs => "all PCs",
            Source::BuiltIn => "built in",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    ThisPc,
    AllPcs,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Resolved {
    pub name: Option<String>,
    pub purpose: Option<String>,
    pub home: PathBuf,
    pub source: Source,
}

impl Resolved {
    pub fn describe(&self) -> String {
        let account = match (&self.name, self.purpose.as_deref().map(str::trim)) {
            (Some(name), Some(purpose)) if !purpose.is_empty() => format!("{name} ({purpose})"),
            (Some(name), _) => name.clone(),
            (None, _) => format!("the account in {}", self.home.display()),
        };
        format!("{account} · {}", self.source.label())
    }

    pub fn is_default_home(&self, user_home: &Path) -> bool {
        self.home == user_home.join(CLAUDE_HOME)
    }

    pub fn config_dir(&self) -> Option<PathBuf> {
        let is_default = dirs::home_dir().is_some_and(|home| self.is_default_home(&home));
        (!is_default).then(|| self.home.clone())
    }
}

pub fn resolve(role: Role, one_off: Option<&str>) -> Result<Resolved> {
    let place = Place::locate()?;
    let (file, accounts) = place.read()?;
    let device = match crate::device_id() {
        Ok(device) => Some(device),
        Err(error) => {
            log::warn!("this PC's own account defaults are not read: {error:#}");
            None
        }
    };
    resolve_in(
        &accounts,
        &file,
        device.as_deref(),
        role,
        one_off,
        &place.user_home,
    )
}

pub fn set(role: Role, name: Option<&str>, scope: Scope) -> Result<Resolved> {
    let place = Place::locate()?;
    let encoded = std::fs::read_to_string(&place.path).with_context(|| {
        format!(
            "failed to read {}; it lists no Claude accounts yet, so there is none to pick",
            place.path.display()
        )
    })?;
    let accounts = account_homes_in(&encoded, &place.user_home)
        .map_err(|error| anyhow!("{}: {error:#}", place.path.display()))?;
    if let Some(name) = name {
        named(&accounts, name, Source::OneOff)?;
    }
    let mut file: Value = serde_json::from_str(&encoded)
        .with_context(|| format!("{} is not JSON", place.path.display()))?;
    let device = match scope {
        Scope::ThisPc => Some(crate::device_id().context("this PC's id cannot be read")?),
        Scope::AllPcs => None,
    };
    write_pick(&mut file, role, name, device.as_deref())?;
    let mut text = serde_json::to_string_pretty(&file)?;
    text.push('\n');
    qol_fs::atomic_write(&place.path, text.as_bytes())
        .with_context(|| format!("failed to write {}", place.path.display()))?;
    resolve(role, None)
}

struct Place {
    path: PathBuf,
    user_home: PathBuf,
}

impl Place {
    fn locate() -> Result<Self> {
        let path = crate::setup::path().ok_or_else(|| {
            anyhow!("the qol config folder is not known, so agent-setup.json cannot be found")
        })?;
        let user_home =
            dirs::home_dir().ok_or_else(|| anyhow!("the user's home folder is not known"))?;
        Ok(Self { path, user_home })
    }

    fn read(&self) -> Result<(Value, Vec<ClaudeAccountHome>)> {
        let encoded = match std::fs::read_to_string(&self.path) {
            Ok(encoded) => encoded,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok((Value::Null, Vec::new()))
            }
            Err(error) => {
                return Err(error)
                    .with_context(|| format!("failed to read {}", self.path.display()))
            }
        };
        let accounts = account_homes_in(&encoded, &self.user_home)
            .map_err(|error| anyhow!("{}: {error:#}", self.path.display()))?;
        let file = serde_json::from_str(&encoded)
            .with_context(|| format!("{} is not JSON", self.path.display()))?;
        Ok((file, accounts))
    }
}

fn resolve_in(
    accounts: &[ClaudeAccountHome],
    file: &Value,
    device: Option<&str>,
    role: Role,
    one_off: Option<&str>,
    user_home: &Path,
) -> Result<Resolved> {
    if let Some(name) = one_off {
        return named(accounts, name, Source::OneOff);
    }
    for role in role.fallbacks() {
        let this_pc = device.and_then(|device| pick(file, *role, Some(device)));
        let all_pcs = pick(file, *role, None);
        for (name, source) in [(this_pc, Source::ThisPc), (all_pcs, Source::AllPcs)] {
            if let Some(name) = name {
                return named(accounts, &name, source);
            }
        }
    }
    Ok(built_in(accounts, user_home))
}

fn pick(file: &Value, role: Role, device: Option<&str>) -> Option<String> {
    let mut table = file.get(DEFAULTS)?.get(CLAUDE)?;
    if let Some(device) = device {
        table = table.get(DEVICES)?.get(device)?;
    }
    let name = table.get(role.key())?.as_str()?.trim();
    (!name.is_empty()).then(|| name.to_owned())
}

fn named(accounts: &[ClaudeAccountHome], name: &str, source: Source) -> Result<Resolved> {
    let account = accounts
        .iter()
        .find(|account| account.name == name)
        .ok_or_else(|| unknown(accounts, name, source))?;
    Ok(Resolved {
        name: Some(account.name.clone()),
        purpose: account.purpose.clone(),
        home: account.home.clone(),
        source,
    })
}

fn unknown(accounts: &[ClaudeAccountHome], name: &str, source: Source) -> anyhow::Error {
    let known: Vec<&str> = accounts
        .iter()
        .map(|account| account.name.as_str())
        .collect();
    let saved = match source {
        Source::ThisPc => " (the default saved for this PC)",
        Source::AllPcs => " (the default saved for all PCs)",
        Source::OneOff | Source::BuiltIn => "",
    };
    anyhow!(
        "`{name}`{saved} is not a Claude account in agent-setup.json; the Claude accounts are {}. Pick one with `qol agents default <name>`",
        if known.is_empty() {
            "none".to_owned()
        } else {
            known.join(", ")
        }
    )
}

fn built_in(accounts: &[ClaudeAccountHome], user_home: &Path) -> Resolved {
    let home = user_home.join(CLAUDE_HOME);
    let account = accounts.iter().find(|account| account.home == home);
    Resolved {
        name: account.map(|account| account.name.clone()),
        purpose: account.and_then(|account| account.purpose.clone()),
        home,
        source: Source::BuiltIn,
    }
}

fn write_pick(
    file: &mut Value,
    role: Role,
    name: Option<&str>,
    device: Option<&str>,
) -> Result<()> {
    let root = file
        .as_object_mut()
        .ok_or_else(|| anyhow!("agent-setup.json is not a JSON object"))?;
    let mut path = vec![DEFAULTS, CLAUDE];
    if let Some(device) = device {
        path.extend([DEVICES, device]);
    }
    match name {
        Some(name) => {
            table_at(root, &path)?.insert(role.key().to_owned(), Value::String(name.to_owned()));
        }
        None => remove_at(root, &path, role.key()),
    }
    Ok(())
}

fn table_at<'a>(
    table: &'a mut Map<String, Value>,
    path: &[&str],
) -> Result<&'a mut Map<String, Value>> {
    let Some((head, rest)) = path.split_first() else {
        return Ok(table);
    };
    let inner = table
        .entry((*head).to_owned())
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or_else(|| anyhow!("`{head}` in agent-setup.json is not an object"))?;
    table_at(inner, rest)
}

fn remove_at(table: &mut Map<String, Value>, path: &[&str], key: &str) {
    let Some((head, rest)) = path.split_first() else {
        table.remove(key);
        return;
    };
    if let Some(Value::Object(inner)) = table.get_mut(*head) {
        remove_at(inner, rest, key);
        if inner.is_empty() {
            table.remove(*head);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEVICE: &str = "device-a";

    fn home() -> PathBuf {
        PathBuf::from("/home/me")
    }

    fn accounts() -> Vec<ClaudeAccountHome> {
        [
            ("personal", ".claude", Some("personal account")),
            ("work", ".claude-work", None),
            ("team", ".claude-team", Some("team seat")),
        ]
        .into_iter()
        .map(|(name, dir, purpose)| ClaudeAccountHome {
            name: name.to_owned(),
            purpose: purpose.map(str::to_owned),
            home: home().join(dir),
        })
        .collect()
    }

    fn resolved(
        file: &Value,
        role: Role,
        one_off: Option<&str>,
    ) -> Result<(Option<String>, Source)> {
        resolve_in(&accounts(), file, Some(DEVICE), role, one_off, &home())
            .map(|resolved| (resolved.name, resolved.source))
    }

    fn named_at(name: &str, source: Source) -> (Option<String>, Source) {
        (Some(name.to_owned()), source)
    }

    #[test]
    fn a_launch_takes_the_one_off_then_this_pc_then_all_pcs_then_the_built_in_home() {
        let both = serde_json::json!({"defaults": {"claude": {
            "account": "work",
            "devices": {DEVICE: {"account": "team"}, "device-b": {"account": "personal"}}
        }}});
        assert_eq!(
            resolved(&both, Role::Account, Some("personal")).unwrap(),
            named_at("personal", Source::OneOff)
        );
        assert_eq!(
            resolved(&both, Role::Account, None).unwrap(),
            named_at("team", Source::ThisPc)
        );
        let all = serde_json::json!({"defaults": {"claude": {"account": "work", "devices": {"device-b": {"account": "team"}}}}});
        assert_eq!(
            resolved(&all, Role::Account, None).unwrap(),
            named_at("work", Source::AllPcs)
        );
        assert_eq!(
            resolved(&Value::Null, Role::Account, None).unwrap(),
            named_at("personal", Source::BuiltIn)
        );
    }

    #[test]
    fn forks_take_their_own_pick_first_and_otherwise_follow_the_account_default() {
        let file = serde_json::json!({"defaults": {"claude": {
            "account": "work", "forks": "team", "devices": {DEVICE: {"account": "personal"}}
        }}});
        assert_eq!(
            resolved(&file, Role::Forks, None).unwrap(),
            named_at("team", Source::AllPcs)
        );
        let unset =
            serde_json::json!({"defaults": {"claude": {"devices": {DEVICE: {"account": "team"}}}}});
        assert_eq!(
            resolved(&unset, Role::Forks, None).unwrap(),
            named_at("team", Source::ThisPc)
        );
    }

    #[test]
    fn an_unknown_name_is_refused_with_where_it_was_saved_and_the_accounts_to_pick_from() {
        let file =
            serde_json::json!({"defaults": {"claude": {"devices": {DEVICE: {"account": "gone"}}}}});
        let error = resolved(&file, Role::Account, None)
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("`gone` (the default saved for this PC)"),
            "{error}"
        );
        assert!(error.contains("personal, work, team"), "{error}");
        assert!(resolved(&Value::Null, Role::Account, Some("Personal")).is_err());
    }

    #[test]
    fn without_a_device_id_only_the_shared_default_counts() {
        let file = serde_json::json!({"defaults": {"claude": {"account": "work", "devices": {DEVICE: {"account": "team"}}}}});
        let resolved = resolve_in(&accounts(), &file, None, Role::Account, None, &home()).unwrap();
        assert_eq!(
            (resolved.name.as_deref(), resolved.source),
            (Some("work"), Source::AllPcs)
        );
    }

    #[test]
    fn with_no_account_at_the_default_home_the_built_in_names_only_the_folder() {
        let resolved = resolve_in(
            &accounts()[1..],
            &Value::Null,
            Some(DEVICE),
            Role::Account,
            None,
            &home(),
        )
        .unwrap();
        assert_eq!(resolved.name, None);
        assert!(resolved.is_default_home(&home()));
        assert_eq!(
            resolved.describe(),
            format!(
                "the account in {} · built in",
                home().join(".claude").display()
            )
        );
    }

    #[test]
    fn a_pick_is_written_under_this_pc_or_all_pcs_and_an_unset_leaves_no_empty_tables() {
        let mut file = serde_json::json!({"version": 1, "accounts": {}, "launch": {"claude": {"args": ["--x"]}}});
        write_pick(&mut file, Role::Account, Some("team"), Some(DEVICE)).unwrap();
        write_pick(&mut file, Role::Forks, Some("work"), None).unwrap();
        assert_eq!(
            file["defaults"],
            serde_json::json!({"claude": {"forks": "work", "devices": {DEVICE: {"account": "team"}}}})
        );
        assert_eq!(
            file["launch"],
            serde_json::json!({"claude": {"args": ["--x"]}})
        );
        write_pick(&mut file, Role::Account, None, Some(DEVICE)).unwrap();
        write_pick(&mut file, Role::Forks, None, None).unwrap();
        assert!(file.get("defaults").is_none(), "{file}");
    }

    #[test]
    fn a_pick_under_a_value_that_is_not_an_object_is_refused() {
        let mut file = serde_json::json!({"defaults": {"claude": "personal"}});
        assert!(write_pick(&mut file, Role::Account, Some("work"), None).is_err());
    }

    #[test]
    fn a_resolution_describes_itself_by_name_purpose_and_where_it_came_from() {
        let file = serde_json::json!({"defaults": {"claude": {"account": "personal"}}});
        let resolved = resolve_in(
            &accounts(),
            &file,
            Some(DEVICE),
            Role::Account,
            None,
            &home(),
        )
        .unwrap();
        assert_eq!(resolved.describe(), "personal (personal account) · all PCs");
    }
}
