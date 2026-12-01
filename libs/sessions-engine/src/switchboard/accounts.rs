use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::paths;

pub(super) const ACCOUNTS: &str = "accounts";
pub(super) const NEW_FORKS_ACCOUNT: &str = "new-forks-account";
const NEW_FORKS_RECORD: &str = "new-forks-account";
const CLAUDE_HARNESS: &str = "claude";
const PURPOSE_SUFFIX: &str = " account";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(super) struct Account {
    pub(super) name: String,
    pub(super) label: String,
    pub(super) config_dir: PathBuf,
}

#[derive(Deserialize)]
struct SetupFile {
    version: Option<u64>,
    #[serde(default)]
    accounts: BTreeMap<String, SetupEntry>,
}

#[derive(Deserialize)]
struct SetupEntry {
    harness: Option<String>,
    home: Option<String>,
    purpose: Option<String>,
}

pub(super) fn all() -> Result<Vec<Account>> {
    let path = qol_agent_launch::setup::path().ok_or_else(|| {
        anyhow!("the qol config folder is not known, so agent-setup.json cannot be found")
    })?;
    read_accounts(&path, &user_home()?)
}

pub(super) fn find(name: &str) -> Result<Account> {
    find_in(all()?, name)
}

fn user_home() -> Result<PathBuf> {
    std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .or_else(|| std::env::var_os("USERPROFILE").filter(|home| !home.is_empty()))
        .map(PathBuf::from)
        .ok_or_else(|| anyhow!("the user's home folder is not known"))
}

fn read_accounts(path: &Path, user_home: &Path) -> Result<Vec<Account>> {
    let encoded = std::fs::read_to_string(path).with_context(|| {
        format!(
            "failed to read {}; `qol agents setup-path` names this file",
            path.display()
        )
    })?;
    let file: SetupFile = serde_json::from_str(&encoded)
        .with_context(|| format!("{} is not a valid agent setup file", path.display()))?;
    match file.version {
        Some(qol_agent_launch::setup::VERSION) => {}
        Some(version) => bail!(
            "{} is version {version}, and this qol reads version {}",
            path.display(),
            qol_agent_launch::setup::VERSION
        ),
        None => bail!("{} has no version", path.display()),
    }
    Ok(file
        .accounts
        .into_iter()
        .filter(|(_, entry)| entry.harness.as_deref() == Some(CLAUDE_HARNESS))
        .filter_map(|(name, entry)| {
            let home = entry.home.filter(|home| !home.trim().is_empty())?;
            Some(Account {
                label: label(&name, entry.purpose.as_deref()),
                config_dir: PathBuf::from(qol_agent_homes::normalize(&home, user_home)),
                name,
            })
        })
        .collect())
}

fn label(name: &str, purpose: Option<&str>) -> String {
    let purpose = purpose.map(str::trim).unwrap_or_default();
    let label = purpose
        .strip_suffix(PURPOSE_SUFFIX)
        .unwrap_or(purpose)
        .trim();
    if label.is_empty() {
        name.to_owned()
    } else {
        label.to_owned()
    }
}

fn find_in(accounts: Vec<Account>, name: &str) -> Result<Account> {
    let known: Vec<String> = accounts
        .iter()
        .map(|account| account.name.clone())
        .collect();
    accounts
        .into_iter()
        .find(|account| account.name == name)
        .ok_or_else(|| {
            anyhow!(
                "`{name}` is not a Claude account; the known accounts are {}",
                if known.is_empty() {
                    "none".to_owned()
                } else {
                    known.join(", ")
                }
            )
        })
}

fn same_dir(left: &Path, right: &Path, user_home: &Path) -> bool {
    let normal = |dir: &Path| {
        PathBuf::from(qol_agent_homes::normalize(
            &dir.to_string_lossy(),
            user_home,
        ))
    };
    normal(left) == normal(right)
}

fn own_config_dir(switchboard: &Path, user_home: &Path) -> PathBuf {
    paths::caller_config_dir()
        .or_else(|| paths::config_dir(switchboard, None, &mut |_| {}))
        .unwrap_or_else(|| user_home.join(".claude"))
}

fn own_account<'a>(
    accounts: &'a [Account],
    own_dir: &Path,
    user_home: &Path,
) -> Option<&'a Account> {
    accounts
        .iter()
        .find(|account| same_dir(&account.config_dir, own_dir, user_home))
}

fn recorded_name(switchboard: &Path) -> Option<String> {
    let text = std::fs::read_to_string(switchboard.join(NEW_FORKS_RECORD)).ok()?;
    let name = text.trim();
    (!name.is_empty()).then(|| name.to_owned())
}

fn record_name(switchboard: &Path, name: &str) -> Result<()> {
    std::fs::create_dir_all(switchboard)
        .with_context(|| format!("failed to create {}", switchboard.display()))?;
    let record = switchboard.join(NEW_FORKS_RECORD);
    qol_fs::atomic_write(&record, name.as_bytes())
        .with_context(|| format!("failed to write {}", record.display()))
}

fn new_forks_name<'a>(
    accounts: &'a [Account],
    own: Option<&'a Account>,
    recorded: Option<&str>,
) -> Option<&'a str> {
    recorded
        .and_then(|name| accounts.iter().find(|account| account.name == name))
        .or(own)
        .map(|account| account.name.as_str())
}

fn report(
    accounts: &[Account],
    switchboard: &Path,
    own_dir: &Path,
    user_home: &Path,
) -> Result<String> {
    let own = own_account(accounts, own_dir, user_home);
    let recorded = recorded_name(switchboard);
    let listed = accounts
        .iter()
        .map(|account| {
            let config_dir = account.config_dir.to_str().ok_or_else(|| {
                anyhow!("the home of account {} is not valid UTF-8", account.name)
            })?;
            Ok(json!({
                "name": account.name,
                "label": account.label,
                "config_dir": config_dir,
            }))
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(json!({
        "switchboard": own.map(|account| account.name.as_str()),
        "new_forks": new_forks_name(accounts, own, recorded.as_deref()),
        "accounts": listed,
    })
    .to_string())
}

fn current_report() -> Result<String> {
    let switchboard =
        paths::switchboard_dir().ok_or_else(|| anyhow!("the sessions data folder is not known"))?;
    let user_home = user_home()?;
    let accounts = all()?;
    let own_dir = own_config_dir(&switchboard, &user_home);
    report(&accounts, &switchboard, &own_dir, &user_home)
}

pub(super) fn run_accounts(args: &[OsString]) -> Result<Vec<String>> {
    if !args.is_empty() {
        bail!("usage: qol sessions switchboard {ACCOUNTS}");
    }
    Ok(vec![current_report()?])
}

pub(super) fn run_new_forks_account(args: &[OsString]) -> Result<Vec<String>> {
    let [name] = args else {
        bail!("usage: qol sessions switchboard {NEW_FORKS_ACCOUNT} <account>");
    };
    let name = name
        .to_str()
        .ok_or_else(|| anyhow!("the account name must be valid UTF-8"))?;
    let account = find(name)?;
    let switchboard =
        paths::switchboard_dir().ok_or_else(|| anyhow!("the sessions data folder is not known"))?;
    record_name(&switchboard, &account.name)?;
    Ok(vec![current_report()?])
}

#[cfg(test)]
mod tests {
    use super::*;

    const SETUP: &str = r#"{
        "version": 1,
        "accounts": {
            "clauded": {"harness": "claude", "home": "~/.claude", "purpose": "Personal account"},
            "claudedd": {"harness": "claude", "home": "~/.claude-deepmind/",
                         "purpose": "DeepMind Teams account"},
            "claudedw": {"harness": "claude", "home": "/srv/claude-work"},
            "homeless": {"harness": "claude", "home": " "},
            "pi": {"harness": "pi", "home": "~/.pi/agent", "purpose": "Pi account"}
        }
    }"#;

    fn setup_file(contents: &str) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("agent-setup.json");
        std::fs::write(&path, contents).unwrap();
        (dir, path)
    }

    fn accounts() -> Vec<Account> {
        let (_dir, path) = setup_file(SETUP);
        read_accounts(&path, Path::new("/Users/me")).unwrap()
    }

    #[test]
    fn claude_accounts_list_in_store_order_with_expanded_homes() {
        let accounts = accounts();

        let names: Vec<&str> = accounts
            .iter()
            .map(|account| account.name.as_str())
            .collect();
        assert_eq!(names, ["clauded", "claudedd", "claudedw"]);
        assert_eq!(accounts[0].config_dir, Path::new("/Users/me/.claude"));
        assert_eq!(
            accounts[1].config_dir,
            Path::new("/Users/me/.claude-deepmind")
        );
        assert_eq!(accounts[2].config_dir, Path::new("/srv/claude-work"));
    }

    #[test]
    fn a_label_is_the_purpose_without_its_trailing_account_word() {
        let accounts = accounts();

        assert_eq!(accounts[0].label, "Personal");
        assert_eq!(accounts[1].label, "DeepMind Teams");
        assert_eq!(label("x", Some("  Billing account  ")), "Billing");
        assert_eq!(label("x", Some("account")), "account");
        assert_eq!(label("x", Some("Accounting")), "Accounting");
    }

    #[test]
    fn an_account_without_a_purpose_is_labelled_by_its_name() {
        let accounts = accounts();

        assert_eq!(accounts[2].label, "claudedw");
        assert_eq!(label("x", Some("   ")), "x");
    }

    #[test]
    fn an_unknown_account_names_the_known_ones() {
        let error = find_in(accounts(), "nope").unwrap_err().to_string();

        assert!(error.contains("`nope`"), "{error}");
        assert!(error.contains("clauded, claudedd, claudedw"), "{error}");
        assert_eq!(
            find_in(accounts(), "claudedd").unwrap().label,
            "DeepMind Teams"
        );
    }

    #[test]
    fn a_missing_or_foreign_version_file_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let home = Path::new("/Users/me");
        assert!(read_accounts(&dir.path().join("none.json"), home).is_err());
        let (_keep, path) = setup_file(r#"{"version": 2, "accounts": {}}"#);
        assert!(read_accounts(&path, home)
            .unwrap_err()
            .to_string()
            .contains("version 2"));
        let (_keep, path) = setup_file(r#"{"accounts": {}}"#);
        assert!(read_accounts(&path, home)
            .unwrap_err()
            .to_string()
            .contains("no version"));
    }

    #[test]
    fn the_switchboards_own_account_is_the_one_on_its_config_dir() {
        let accounts = accounts();
        let home = Path::new("/Users/me");

        let own = own_account(&accounts, Path::new("/Users/me/.claude-deepmind"), home);
        assert_eq!(own.unwrap().name, "claudedd");
        let own = own_account(&accounts, Path::new("/Users/me/.claude/"), home);
        assert_eq!(own.unwrap().name, "clauded");
        assert!(own_account(&accounts, Path::new("/elsewhere"), home).is_none());
    }

    #[test]
    fn new_forks_default_to_the_switchboards_account_until_one_is_recorded() {
        let accounts = accounts();
        let home = Path::new("/Users/me");
        let own = own_account(&accounts, Path::new("/Users/me/.claude-deepmind"), home);
        let switchboard = tempfile::tempdir().unwrap();

        assert_eq!(recorded_name(switchboard.path()), None);
        assert_eq!(new_forks_name(&accounts, own, None), Some("claudedd"));

        record_name(switchboard.path(), "claudedw").unwrap();
        let recorded = recorded_name(switchboard.path());
        assert_eq!(recorded.as_deref(), Some("claudedw"));
        assert_eq!(
            new_forks_name(&accounts, own, recorded.as_deref()),
            Some("claudedw")
        );

        assert_eq!(
            new_forks_name(&accounts, own, Some("removed")),
            Some("claudedd"),
            "a recorded account that left the store is ignored"
        );
        assert_eq!(new_forks_name(&accounts, None, None), None);
    }

    #[test]
    fn the_report_has_the_switchboard_the_new_fork_default_and_every_account() {
        let accounts = accounts();
        let home = Path::new("/Users/me");
        let switchboard = tempfile::tempdir().unwrap();
        record_name(switchboard.path(), "clauded").unwrap();

        let text = report(
            &accounts,
            switchboard.path(),
            Path::new("/Users/me/.claude-deepmind"),
            home,
        )
        .unwrap();

        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["switchboard"], "claudedd");
        assert_eq!(value["new_forks"], "clauded");
        assert_eq!(
            value["accounts"][1],
            json!({
                "name": "claudedd",
                "label": "DeepMind Teams",
                "config_dir": Path::new("/Users/me").join(".claude-deepmind")
            })
        );
        assert_eq!(value["accounts"].as_array().unwrap().len(), 3);
    }

    #[test]
    fn the_hooks_refuse_extra_or_missing_arguments() {
        assert!(run_accounts(&[OsString::from("x")]).is_err());
        assert!(run_new_forks_account(&[]).is_err());
        assert!(run_new_forks_account(&[OsString::from("a"), OsString::from("b")]).is_err());
    }
}
