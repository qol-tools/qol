use qol_terminal_sessions::cli::{CliSessionInterpreter, GENERIC_TOOL_ID};
use qol_terminal_sessions::{
    SessionFacts, SessionInventory, SpawnIdentity, SpawnKey, SpawnSurface, TerminalSessionService,
};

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

pub(super) fn unique_key(base: &str, taken: &[String]) -> String {
    let free = |candidate: &String| !taken.contains(candidate);
    let first = base.to_owned();
    if free(&first) {
        return first;
    }
    let mut suffix = 2;
    loop {
        let candidate = format!("{base}-{suffix}");
        if free(&candidate) {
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

pub(super) fn adopt_caller(
    terminals: &TerminalSessionService,
    interpreter: &CliSessionInterpreter,
    taken: &[String],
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
    if let Some(identity) = &caller.spawn_identity {
        return Ok(identity.key.as_str().to_owned());
    }
    let name = session_name(caller, interpreter);
    let base = key_slug(&name).ok_or_else(|| {
        format!("the terminal's name `{name}` has no letters or digits to make a key from")
    })?;
    tag(terminals, interpreter, caller, unique_key(&base, taken))
}

pub(super) fn adopt_recipient(
    terminals: &TerminalSessionService,
    interpreter: &CliSessionInterpreter,
    to: &str,
) -> Result<Option<String>, String> {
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
    fn a_taken_key_gets_the_next_free_number() {
        let taken = ["soul-gambit".to_owned(), "soul-gambit-2".to_owned()];
        assert_eq!(unique_key("soul-gambit", &taken), "soul-gambit-3");
        assert_eq!(unique_key("map", &taken), "map");
    }
}
