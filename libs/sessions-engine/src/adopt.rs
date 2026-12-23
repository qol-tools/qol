use std::fs::{self, File, OpenOptions};
use std::path::{Path, PathBuf};

use qol_terminal_sessions::cli::{CliSessionInterpreter, GENERIC_TOOL_ID};
use qol_terminal_sessions::{
    SessionBinding, SessionFacts, SessionInventory, SpawnIdentity, SpawnKey, SpawnSurface,
    TerminalSessionService,
};

pub(super) const RESERVED_KEYS: [&str; 3] = [
    super::switchboard::SWITCHBOARD_KEY,
    super::mailbox::PARENT_ALIAS,
    super::mailbox::USER_SENDER,
];

pub(super) const LOCK_FILE: &str = "adopt.lock";

struct AdoptLock {
    _file: File,
}

impl AdoptLock {
    fn acquire(path: &Path) -> Result<Self, String> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)
                .map_err(|error| format!("cannot create {}: {error}", dir.display()))?;
        }
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(path)
            .map_err(|error| format!("cannot open {}: {error}", path.display()))?;
        file.lock()
            .map_err(|error| format!("cannot lock {}: {error}", path.display()))?;
        Ok(Self { _file: file })
    }
}

pub(super) struct Adoption<'a> {
    pub(super) terminals: &'a TerminalSessionService,
    pub(super) records: &'a super::record::RecordStore,
    pub(super) mail: &'a super::mailbox::MailboxStore,
    pub(super) lineage: &'a super::lineage::LineageStore,
    pub(super) parked_dir: &'a Path,
    pub(super) lock: PathBuf,
}

impl Adoption<'_> {
    pub(super) fn terminal_keys(&self) -> Result<Vec<String>, String> {
        let facts = self
            .terminals
            .discover()
            .map_err(|error| format!("discovery failed: {error}"))?;
        Ok(super::contract::spawn_keys(facts))
    }

    pub(super) fn live_keys(&self) -> Result<Vec<String>, String> {
        let mut keys = self.terminal_keys()?;
        let forks = self
            .records
            .open(&keys)
            .map_err(|error| format!("failed to read the session records: {error}"))?;
        keys.extend(forks.into_iter().map(|record| record.key));
        Ok(keys)
    }

    pub(super) fn run<T>(
        &self,
        adopt: impl FnOnce(&dyn Fn(&str) -> bool) -> Result<T, String>,
    ) -> Result<T, String> {
        let _lock = AdoptLock::acquire(&self.lock)?;
        let live = self.live_keys()?;
        let claimed = |key: &str| {
            RESERVED_KEYS.contains(&key)
                || live.iter().any(|live| live == key)
                || self.mail.exists(key)
                || self.lineage.knows(key)
                || qol_terminal_sessions::park::wakeable(self.parked_dir, key).is_some()
        };
        adopt(&claimed)
    }

    pub(super) fn fork_parent(
        &self,
        interpreter: &CliSessionInterpreter,
        parent: Option<&str>,
        fork_key: &str,
    ) -> Option<String> {
        let binding = parent?.parse::<SessionBinding>().ok()?;
        let facts = super::bridge::resolve_target(self.terminals, &binding).ok()?;
        if let Some(identity) = &facts.spawn_identity {
            return Some(identity.key.as_str().to_owned());
        }
        if interpreter.describe(&facts).tool.id.as_str() == GENERIC_TOOL_ID {
            return None;
        }
        self.run(|claimed| {
            let facts = super::bridge::resolve_target(self.terminals, &binding)
                .map_err(|error| error.to_string())?;
            key_session(self.terminals, interpreter, &facts, &|key| {
                key == fork_key || claimed(key)
            })
        })
        .inspect_err(|error| {
            qol_runtime::probe!(
                "CLI_SESSION_FORK",
                "event=parent_not_keyed parent={} error={}",
                binding,
                error
            );
        })
        .ok()
    }
}

pub(super) fn key_slug(name: &str) -> Option<String> {
    let mut slug = String::new();
    for character in name.chars().flat_map(char::to_lowercase) {
        if character.is_ascii_alphanumeric() || matches!(character, '.' | '_' | '-') {
            slug.push(character);
        } else if !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let slug = slug.trim_matches('-');
    (!slug.is_empty()).then(|| slug.to_owned())
}

fn top_level_slug(slug: &str) -> &str {
    let max = super::lineage::TOP_LEVEL_MAX;
    if slug.len() <= max {
        return slug;
    }
    let cut = &slug[..max];
    let whole_words = match cut.rfind('-') {
        Some(at) if !slug[max..].starts_with('-') => &cut[..at],
        _ => cut,
    };
    whole_words.trim_end_matches('-')
}

pub(super) fn unique_key(base: &str, claimed: &dyn Fn(&str) -> bool) -> String {
    if !claimed(base) {
        return base.to_owned();
    }
    let mut suffix = 2;
    loop {
        let candidate = format!("{base}-{suffix}");
        if !claimed(&candidate) {
            return candidate;
        }
        suffix += 1;
    }
}

fn session_name(session: &SessionFacts, interpreter: &CliSessionInterpreter) -> String {
    interpreter
        .describe(session)
        .display_name
        .unwrap_or_else(|| session.title.clone())
}

fn tag(
    terminals: &TerminalSessionService,
    interpreter: &CliSessionInterpreter,
    session: &SessionFacts,
    key: String,
) -> Result<String, String> {
    let binding = session
        .binding()
        .map_err(|error| format!("the terminal has no usable identity: {error}"))?;
    let identity = SpawnIdentity {
        key: SpawnKey::new(key.clone()).map_err(|error| error.to_string())?,
        tool: interpreter.describe(session).tool.id,
        surface: SpawnSurface::Tab,
    };
    terminals
        .tag_identity(&binding, &identity)
        .map_err(|error| format!("the terminal could not be given the key `{key}`: {error}"))?;
    Ok(key)
}

fn key_session(
    terminals: &TerminalSessionService,
    interpreter: &CliSessionInterpreter,
    session: &SessionFacts,
    claimed: &dyn Fn(&str) -> bool,
) -> Result<String, String> {
    if let Some(identity) = &session.spawn_identity {
        return Ok(identity.key.as_str().to_owned());
    }
    let name = session_name(session, interpreter);
    let slug = key_slug(&name).ok_or_else(|| {
        format!("the terminal's name `{name}` has no letters or digits to make a key from")
    })?;
    let key = unique_key(top_level_slug(&slug), claimed);
    tag(terminals, interpreter, session, key)
}

pub(super) fn adopt_caller(
    terminals: &TerminalSessionService,
    interpreter: &CliSessionInterpreter,
    claimed: &dyn Fn(&str) -> bool,
) -> Result<String, String> {
    let sessions = terminals
        .discover()
        .map_err(|error| format!("discovery failed: {error}"))?;
    let caller = sessions
        .iter()
        .find(|session| {
            session
                .binding()
                .is_ok_and(|binding| terminals.is_current(&binding).unwrap_or(false))
        })
        .ok_or_else(|| "this call does not come from a terminal sessions_list shows".to_owned())?;
    key_session(terminals, interpreter, caller, claimed)
}

pub(super) fn adopt_recipient(
    terminals: &TerminalSessionService,
    interpreter: &CliSessionInterpreter,
    to: &str,
    claimed: &dyn Fn(&str) -> bool,
) -> Result<Option<String>, String> {
    if claimed(to) {
        return Ok(None);
    }
    let sessions = terminals
        .discover()
        .map_err(|error| format!("discovery failed: {error}"))?;
    let named = sessions
        .iter()
        .filter(|session| session.spawn_identity.is_none())
        .filter(|session| interpreter.describe(session).tool.id.as_str() != GENERIC_TOOL_ID)
        .filter(|session| key_slug(&session_name(session, interpreter)).as_deref() == Some(to))
        .collect::<Vec<_>>();
    match named.as_slice() {
        [] => Ok(None),
        [session] => tag(terminals, interpreter, session, to.to_owned()).map(Some),
        several => Err(format!(
            "`{to}` names {} terminals without a key ({}); give one of them another name first",
            several.len(),
            several
                .iter()
                .map(|session| session.title.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_becomes_a_lowercase_key_without_glyphs_or_spaces() {
        assert_eq!(key_slug("Soul Gambit").as_deref(), Some("soul-gambit"));
        assert_eq!(key_slug("◐ soul-gambit").as_deref(), Some("soul-gambit"));
        assert_eq!(
            key_slug("  Fix: the  map!  ").as_deref(),
            Some("fix-the-map")
        );
        assert_eq!(key_slug("v2.1_build").as_deref(), Some("v2.1_build"));
        assert_eq!(key_slug("✳ ◐"), None);
        assert_eq!(key_slug(""), None);
    }

    #[test]
    fn a_long_name_is_cut_at_a_whole_word_so_keys_fit_under_it() {
        for (slug, cut) in [
            ("wow-stuff", "wow-stuff"),
            ("exactly-twenty-four-long", "exactly-twenty-four-long"),
            ("exactly-twenty-four-long-tail", "exactly-twenty-four-long"),
            (
                "auto-close-gap-for-hand-opened-tabs",
                "auto-close-gap-for-hand",
            ),
            ("abcdefghijklmnopqrstuvwxyz0123", "abcdefghijklmnopqrstuvwx"),
        ] {
            assert_eq!(top_level_slug(slug), cut, "{slug}");
        }
    }

    #[test]
    fn a_taken_key_gets_the_next_free_number() {
        let taken = |key: &str| matches!(key, "soul-gambit" | "soul-gambit-2");
        assert_eq!(unique_key("soul-gambit", &taken), "soul-gambit-3");
        assert_eq!(unique_key("map", &taken), "map");
    }

    #[test]
    fn a_reserved_name_is_never_a_free_key() {
        let claimed = |key: &str| RESERVED_KEYS.contains(&key);
        assert_eq!(unique_key("switchboard", &claimed), "switchboard-2");
        assert_eq!(unique_key("parent", &claimed), "parent-2");
        assert_eq!(unique_key("user", &claimed), "user-2");
    }
}
