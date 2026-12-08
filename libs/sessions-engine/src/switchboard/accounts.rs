use std::ffi::OsString;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context, Result};
use qol_agent_launch::defaults::{self, Resolved, Role, Scope, Source};
use serde::Serialize;
use serde_json::json;

use super::limits::{self, Limits};
use super::paths;

pub(super) const ACCOUNTS: &str = "accounts";
pub(super) const NEW_FORKS_ACCOUNT: &str = "new-forks-account";
const NEW_FORKS_RECORD: &str = "new-forks-account";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(super) struct Account {
    pub(super) name: String,
    pub(super) config_dir: PathBuf,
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
    let homes = qol_agent_launch::setup::claude_account_homes(path, user_home)?;
    Ok(homes
        .into_iter()
        .map(|account| Account {
            config_dir: account.home,
            name: account.name,
        })
        .collect())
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

fn recorded_name(switchboard: &Path) -> Option<String> {
    let text = std::fs::read_to_string(switchboard.join(NEW_FORKS_RECORD)).ok()?;
    let name = text.trim();
    (!name.is_empty()).then(|| name.to_owned())
}

fn seed_recorded_forks(switchboard: &Path, accounts: &[Account]) -> Result<()> {
    let record = switchboard.join(NEW_FORKS_RECORD);
    if let Some(name) = recorded_name(switchboard) {
        let forks = defaults::resolve(Role::Forks, None)?;
        if forks.source != Source::ThisPc && accounts.iter().any(|account| account.name == name) {
            defaults::set(Role::Forks, Some(&name), Scope::ThisPc)?;
        }
    }
    match std::fs::remove_file(&record) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error).with_context(|| format!("failed to remove {}", record.display())),
    }
}

fn report(
    accounts: &[Account],
    limits_of: impl Fn(&str) -> Option<Limits>,
    own: Option<&Resolved>,
    forks: Option<&Resolved>,
    problems: &[String],
) -> Result<String> {
    let listed = accounts
        .iter()
        .map(|account| {
            let config_dir = account.config_dir.to_str().ok_or_else(|| {
                anyhow!("the home of account {} is not valid UTF-8", account.name)
            })?;
            let mut listed = json!({
                "name": account.name,
                "config_dir": config_dir,
            });
            if let Some(limits) = limits_of(&account.name) {
                listed["limits"] = serde_json::to_value(limits)?;
            }
            Ok(listed)
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(json!({
        "switchboard": own.and_then(|own| own.name.as_deref()),
        "switchboard_from": own.map(|own| own.source.label()),
        "new_forks": forks.and_then(|forks| forks.name.as_deref()),
        "new_forks_from": forks.map(|forks| forks.source.label()),
        "accounts": listed,
        "problems": problems,
    })
    .to_string())
}

fn current_report() -> Result<String> {
    let switchboard =
        paths::switchboard_dir().ok_or_else(|| anyhow!("the sessions data folder is not known"))?;
    let accounts = all()?;
    let mut problems = Vec::new();
    if let Err(error) = seed_recorded_forks(&switchboard, &accounts) {
        problems.push(format!("{error:#}"));
    }
    let mut resolved = |role| {
        defaults::resolve(role, None)
            .map_err(|error| problems.push(format!("{error:#}")))
            .ok()
    };
    let own = resolved(Role::Account);
    let forks = resolved(Role::Forks);
    let turns = super::turn::turns_dir().ok();
    let limits_of = |name: &str| turns.as_deref().and_then(|turns| limits::read(turns, name));
    report(
        &accounts,
        limits_of,
        own.as_ref(),
        forks.as_ref(),
        &problems,
    )
}

pub(super) fn run_accounts(args: &[OsString]) -> Result<Vec<String>> {
    if !args.is_empty() {
        bail!("usage: qol sessions switchboard hook {ACCOUNTS}");
    }
    Ok(vec![current_report()?])
}

pub(super) fn run_new_forks_account(args: &[OsString]) -> Result<Vec<String>> {
    let [name] = args else {
        bail!("usage: qol sessions switchboard hook {NEW_FORKS_ACCOUNT} <account>");
    };
    let name = name
        .to_str()
        .ok_or_else(|| anyhow!("the account name must be valid UTF-8"))?;
    let account = find(name)?;
    defaults::set(Role::Forks, Some(&account.name), Scope::ThisPc)?;
    Ok(vec![current_report()?])
}

#[cfg(test)]
mod tests {
    use super::*;

    const SETUP: &str = r#"{
        "version": 1,
        "accounts": {
            "personal": {"harness": "claude", "home": "~/.claude", "purpose": "Personal account"},
            "team": {"harness": "claude", "home": "~/.claude-team/", "purpose": "Team account"},
            "work": {"harness": "claude", "home": "/srv/claude-work"},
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

    fn resolved(name: &str, source: Source) -> Resolved {
        Resolved {
            name: Some(name.to_owned()),
            purpose: None,
            home: PathBuf::from("/unused"),
            source,
        }
    }

    #[test]
    fn claude_accounts_list_in_store_order_with_expanded_homes() {
        let accounts = accounts();

        let names: Vec<&str> = accounts
            .iter()
            .map(|account| account.name.as_str())
            .collect();
        assert_eq!(names, ["personal", "team", "work"]);
        assert_eq!(accounts[0].config_dir, Path::new("/Users/me/.claude"));
        assert_eq!(accounts[1].config_dir, Path::new("/Users/me/.claude-team"));
        assert_eq!(accounts[2].config_dir, Path::new("/srv/claude-work"));
    }

    #[test]
    fn an_account_is_found_only_by_its_exact_name() {
        let error = find_in(accounts(), "nope").unwrap_err().to_string();

        assert!(error.contains("`nope`"), "{error}");
        assert!(error.contains("personal, team, work"), "{error}");
        assert_eq!(find_in(accounts(), "team").unwrap().name, "team");
        assert!(find_in(accounts(), "Team account").is_err());
        assert!(find_in(accounts(), "Team").is_err());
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
    fn the_report_names_both_defaults_with_where_they_came_from_and_every_account_by_name() {
        let text = report(
            &accounts(),
            |_| None,
            Some(&resolved("team", Source::ThisPc)),
            Some(&resolved("personal", Source::AllPcs)),
            &[],
        )
        .unwrap();

        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["switchboard"], "team");
        assert_eq!(value["switchboard_from"], "this PC");
        assert_eq!(value["new_forks"], "personal");
        assert_eq!(value["new_forks_from"], "all PCs");
        let listed = &value["accounts"][1];
        assert_eq!(listed["name"], "team");
        assert_eq!(
            Path::new(listed["config_dir"].as_str().unwrap()),
            Path::new("/Users/me/.claude-team")
        );
        assert_eq!(listed.as_object().unwrap().len(), 2);
        assert_eq!(value["accounts"].as_array().unwrap().len(), 3);
    }

    #[test]
    fn a_default_that_cannot_be_resolved_leaves_the_report_readable_with_the_problem() {
        let problem = "`gone` is not a Claude account".to_owned();
        let text = report(
            &accounts(),
            |_| None,
            None,
            None,
            std::slice::from_ref(&problem),
        )
        .unwrap();

        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert!(value["switchboard"].is_null());
        assert!(value["new_forks"].is_null());
        assert_eq!(value["problems"][0], problem.as_str());
        assert_eq!(value["accounts"].as_array().unwrap().len(), 3);
    }

    #[test]
    fn an_account_with_a_recorded_turn_lists_its_limits_and_the_others_list_none() {
        let reading = Limits {
            at_ms: 1_800_000_000_000,
            periods: vec![limits::Window {
                kind: "seven_day".to_owned(),
                percent_used: 41.0,
                resets_at: Some(1_800_100_000),
            }],
        };
        let text = report(
            &accounts(),
            |name| (name == "team").then(|| reading.clone()),
            None,
            None,
            &[],
        )
        .unwrap();

        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(
            value["accounts"][1]["limits"]["periods"][0]["kind"],
            "seven_day"
        );
        assert_eq!(
            value["accounts"][1]["limits"]["periods"][0]["percent_used"],
            41.0
        );
        assert_eq!(
            value["accounts"][1]["limits"]["at_ms"],
            1_800_000_000_000_u64
        );
        assert!(value["accounts"][0].get("limits").is_none());
    }

    #[test]
    fn the_hooks_refuse_extra_or_missing_arguments() {
        assert!(run_accounts(&[OsString::from("x")]).is_err());
        assert!(run_new_forks_account(&[]).is_err());
        assert!(run_new_forks_account(&[OsString::from("a"), OsString::from("b")]).is_err());
    }
}
