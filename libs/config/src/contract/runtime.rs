pub use qol_conventions::operations::is_valid_runable_name;

use super::peer::{PeerExposure, PeerReplay};
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug)]
pub enum ParseRuntimeSpecError {
    Io(std::io::Error),
    Toml(toml::de::Error),
    Validation(String),
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct RuntimeSpec {
    pub schema_version: u32,
    #[serde(default, rename = "action")]
    pub actions: IndexMap<String, ActionSpec>,
    #[serde(default, rename = "query")]
    pub queries: IndexMap<String, QuerySpec>,
    #[serde(default, rename = "stream")]
    pub streams: IndexMap<String, StreamSpec>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct ActionSpec {
    pub description: String,
    #[serde(default)]
    pub confirm: Option<String>,
    #[serde(default)]
    pub input: Option<IndexMap<String, String>>,
    #[serde(default)]
    pub agent_tool: bool,
    #[serde(default)]
    pub tool_description: Option<String>,
    #[serde(default)]
    pub peer: Option<PeerExposure>,
}

impl ActionSpec {
    pub fn tool_description(&self) -> &str {
        match self.tool_description.as_deref() {
            Some(text) if !text.trim().is_empty() => text,
            _ => &self.description,
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct QuerySpec {
    pub description: String,
    pub poll_interval_ms: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pushed_on: Vec<qol_platform::Os>,
    #[serde(default)]
    pub agent_tool: bool,
    #[serde(default)]
    pub tool_description: Option<String>,
    #[serde(default)]
    pub input: Option<IndexMap<String, String>>,
    #[serde(default)]
    pub peer: Option<PeerExposure>,
}

impl QuerySpec {
    pub fn is_pushed_here(&self) -> bool {
        qol_platform::Os::includes_current(Some(&self.pushed_on))
    }

    pub fn tool_description(&self) -> &str {
        match self.tool_description.as_deref() {
            Some(text) if !text.trim().is_empty() => text,
            _ => &self.description,
        }
    }
}

const STREAM_THROTTLE_MIN: u64 = 16;
const STREAM_THROTTLE_MAX: u64 = 1000;

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct StreamSpec {
    pub description: String,
    #[serde(deserialize_with = "deserialize_throttle_ms")]
    pub throttle_ms: u64,
    #[serde(default)]
    pub initial_query: Option<String>,
    #[serde(default)]
    pub peer: Option<PeerExposure>,
}

fn deserialize_throttle_ms<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
    let raw = u64::deserialize(d)?;
    Ok(raw.clamp(STREAM_THROTTLE_MIN, STREAM_THROTTLE_MAX))
}

pub fn validate_runtime_spec(spec: &RuntimeSpec) -> Result<(), ParseRuntimeSpecError> {
    let mut all_names = IndexMap::<&str, &str>::new();
    validate_names(&spec.actions, "action", &mut all_names)?;
    validate_names(&spec.queries, "query", &mut all_names)?;
    validate_names(&spec.streams, "stream", &mut all_names)?;
    validate_initial_queries(spec)?;
    validate_agent_tools(spec)?;
    validate_peer_exposure(spec)
}

fn validate_names<'a, V>(
    map: &'a IndexMap<String, V>,
    kind: &'static str,
    all_names: &mut IndexMap<&'a str, &'static str>,
) -> Result<(), ParseRuntimeSpecError> {
    for name in map.keys() {
        if !is_valid_runable_name(name) {
            return Err(ParseRuntimeSpecError::Validation(format!(
                "invalid {kind} name: {name}"
            )));
        }
        if let Some(existing) = all_names.get(name.as_str()) {
            return Err(ParseRuntimeSpecError::Validation(format!(
                "name collision between {existing} and {kind}: {name}"
            )));
        }
        all_names.insert(name.as_str(), kind);
    }
    Ok(())
}

fn validate_initial_queries(spec: &RuntimeSpec) -> Result<(), ParseRuntimeSpecError> {
    for (name, stream) in &spec.streams {
        let Some(ref qname) = stream.initial_query else {
            continue;
        };
        if !spec.queries.contains_key(qname) {
            return Err(ParseRuntimeSpecError::Validation(format!(
                "stream {name} initial_query references undeclared query: {qname}"
            )));
        }
    }
    Ok(())
}

fn validate_agent_tools(spec: &RuntimeSpec) -> Result<(), ParseRuntimeSpecError> {
    for (name, action) in &spec.actions {
        validate_agent_tool_entry(
            "action",
            name,
            action.agent_tool,
            action.tool_description(),
            action.input.as_ref(),
        )?;
    }
    for (name, query) in &spec.queries {
        validate_agent_tool_entry(
            "query",
            name,
            query.agent_tool,
            query.tool_description(),
            query.input.as_ref(),
        )?;
    }
    Ok(())
}

fn validate_peer_exposure(spec: &RuntimeSpec) -> Result<(), ParseRuntimeSpecError> {
    for (name, query) in &spec.queries {
        validate_read_peer_exposure("query", name, query.peer.as_ref())?;
    }
    Ok(())
}

fn validate_read_peer_exposure(
    kind: &str,
    name: &str,
    peer: Option<&PeerExposure>,
) -> Result<(), ParseRuntimeSpecError> {
    let Some(peer) = peer else {
        return Ok(());
    };
    if peer.replay == PeerReplay::Idempotent {
        return Ok(());
    }
    Err(ParseRuntimeSpecError::Validation(format!(
        "peer-exposed {kind} {name} is a read and must declare replay = \"idempotent\""
    )))
}

fn validate_agent_tool_entry(
    kind: &str,
    name: &str,
    agent_tool: bool,
    description: &str,
    input: Option<&IndexMap<String, String>>,
) -> Result<(), ParseRuntimeSpecError> {
    if !agent_tool {
        return Ok(());
    }
    if description.trim().is_empty() {
        return Err(ParseRuntimeSpecError::Validation(format!(
            "agent tool {kind} {name} needs a description"
        )));
    }
    if let Some(input) = input {
        for param in input.keys() {
            if !is_valid_runable_name(param) {
                return Err(ParseRuntimeSpecError::Validation(format!(
                    "agent tool {kind} {name} has invalid input name: {param}"
                )));
            }
        }
    }
    Ok(())
}

pub fn parse_runtime_spec(path: impl AsRef<Path>) -> Result<RuntimeSpec, ParseRuntimeSpecError> {
    let raw = std::fs::read_to_string(path).map_err(ParseRuntimeSpecError::Io)?;
    parse_runtime_spec_str(&raw)
}

pub fn parse_runtime_spec_str(input: &str) -> Result<RuntimeSpec, ParseRuntimeSpecError> {
    let spec: RuntimeSpec = toml::from_str(input).map_err(ParseRuntimeSpecError::Toml)?;
    validate_runtime_spec(&spec)?;
    Ok(spec)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_runtime_with_actions_and_queries() {
        let input = r#"
schema_version = 1

[action.pair_device]
description = "Pair a Zigbee device"
confirm = "Start pairing mode?"

[action.remove_device]
description = "Remove a paired device"

[query.list_devices]
description = "List all paired devices"
poll_interval_ms = 2000

[query.connection_status]
description = "Current coordinator state"
poll_interval_ms = 1000
"#;
        let spec = parse_runtime_spec_str(input).expect("parse");
        assert_eq!(spec.schema_version, 1);
        assert_eq!(spec.actions.len(), 2, "two actions");
        assert_eq!(spec.queries.len(), 2, "two queries");
        let pair = spec
            .actions
            .get("pair_device")
            .expect("pair_device present");
        assert_eq!(pair.description, "Pair a Zigbee device");
        assert_eq!(pair.confirm.as_deref(), Some("Start pairing mode?"));
        let list = spec
            .queries
            .get("list_devices")
            .expect("list_devices present");
        assert_eq!(list.poll_interval_ms, 2000);
    }

    #[test]
    fn pushed_on_accepts_only_known_operating_systems() {
        for (pushed_on, accepted) in [
            ("[]", true),
            ("[\"macos\"]", true),
            ("[\"linux\", \"windows\"]", true),
            ("[\"darwin\"]", false),
        ] {
            let source = format!(
                "schema_version = 1\n[query.volume]\ndescription = \"Volume\"\npoll_interval_ms = 2000\npushed_on = {pushed_on}\n"
            );
            assert_eq!(
                parse_runtime_spec_str(&source).is_ok(),
                accepted,
                "{pushed_on}"
            );
        }
    }

    #[test]
    fn a_query_is_pushed_here_only_when_this_os_is_named() {
        let spec = parse_runtime_spec_str(
            "schema_version = 1\n[query.volume]\ndescription = \"Volume\"\npoll_interval_ms = 2000\npushed_on = [\"macos\"]\n[query.levels]\ndescription = \"Levels\"\npoll_interval_ms = 100\n",
        )
        .expect("parse");
        assert_eq!(spec.queries["volume"].pushed_on, [qol_platform::Os::Macos]);
        assert_eq!(
            spec.queries["volume"].is_pushed_here(),
            qol_platform::Os::Macos.is_current()
        );
        assert!(!spec.queries["levels"].is_pushed_here());
    }

    #[test]
    fn parses_empty_runtime() {
        let input = "schema_version = 1\n";
        let spec = parse_runtime_spec_str(input).expect("parse");
        assert_eq!(spec.schema_version, 1);
        assert!(spec.actions.is_empty(), "no actions");
        assert!(spec.queries.is_empty(), "no queries");
    }

    #[test]
    fn rejects_invalid_action_names() {
        let cases = [
            ("has-dash", "dash not allowed"),
            ("InvalidCase", "uppercase not allowed"),
            ("1starts_with_digit", "cannot start with digit"),
        ];
        for (name, why) in cases {
            let input = format!("schema_version = 1\n\n[action.{name}]\ndescription = \"test\"\n");
            let result = parse_runtime_spec_str(&input);
            assert!(result.is_err(), "should reject {name}: {why}");
        }
    }

    #[test]
    fn accepts_valid_action_names() {
        let cases = ["pair_device", "a", "snake_case_name", "abc123"];
        for name in cases {
            let input = format!("schema_version = 1\n\n[action.{name}]\ndescription = \"test\"\n");
            let spec = parse_runtime_spec_str(&input).expect("parse");
            assert!(spec.actions.contains_key(name), "{name} should parse");
        }
    }

    #[test]
    fn parses_streams() {
        let input = r#"
schema_version = 1

[stream.live_color]
description = "Real-time color control"
throttle_ms = 100

[query.current_color]
description = "Current color"
poll_interval_ms = 1000

[stream.motor]
description = "Motor position"
throttle_ms = 50
initial_query = "current_color"
"#;
        let spec = parse_runtime_spec_str(input).expect("parse");
        assert_eq!(spec.streams.len(), 2, "two streams");
        let color = &spec.streams["live_color"];
        assert_eq!(color.throttle_ms, 100);
        assert!(color.initial_query.is_none());
        let motor = &spec.streams["motor"];
        assert_eq!(motor.throttle_ms, 50);
        assert_eq!(motor.initial_query.as_deref(), Some("current_color"));
    }

    #[test]
    fn clamps_throttle_ms() {
        let cases = [
            (0, 16, "below min"),
            (5, 16, "below min"),
            (2000, 1000, "above max"),
            (500, 500, "in range"),
        ];
        for (input_ms, expected, label) in cases {
            let input = format!(
                "schema_version = 1\n\n[stream.s]\ndescription = \"test\"\nthrottle_ms = {input_ms}\n"
            );
            let spec = parse_runtime_spec_str(&input).expect("parse");
            assert_eq!(spec.streams["s"].throttle_ms, expected, "{label}");
        }
    }

    #[test]
    fn rejects_stream_name_collision_with_action() {
        let input = r#"
schema_version = 1

[action.foo]
description = "action"

[stream.foo]
description = "stream"
throttle_ms = 100
"#;
        let result = parse_runtime_spec_str(input);
        assert!(
            result.is_err(),
            "stream-action collision should be rejected"
        );
    }

    #[test]
    fn rejects_stream_with_dangling_initial_query() {
        let input = r#"
schema_version = 1

[stream.s]
description = "test"
throttle_ms = 100
initial_query = "nonexistent"
"#;
        let result = parse_runtime_spec_str(input);
        assert!(result.is_err(), "dangling initial_query should be rejected");
    }

    #[test]
    fn parses_action_with_input() {
        let input = r#"
schema_version = 1

[action.remove_device]
description = "Remove a device"
input = { ieee = "string" }
"#;
        let spec = parse_runtime_spec_str(input).expect("parse");
        let action = &spec.actions["remove_device"];
        let input_schema = action.input.as_ref().expect("input present");
        assert_eq!(input_schema["ieee"], "string");
    }

    #[test]
    fn rejects_name_collision_between_action_and_query() {
        let input = r#"
schema_version = 1

[action.foo]
description = "action foo"

[query.foo]
description = "query foo"
poll_interval_ms = 1000
"#;
        let result = parse_runtime_spec_str(input);
        assert!(
            result.is_err(),
            "same name in action and query should be rejected"
        );
    }

    #[test]
    fn parses_flagged_agent_query_with_input() {
        let input = r#"
schema_version = 1

[query.list_devices]
description = "List all paired devices"
poll_interval_ms = 2000
agent_tool = true
tool_description = "List paired devices by name"
input = { name = "device name filter", ieee = "device IEEE address" }
"#;
        let spec = parse_runtime_spec_str(input).expect("parse");
        let query = &spec.queries["list_devices"];
        assert!(query.agent_tool, "agent_tool flag set");
        assert_eq!(
            query.tool_description.as_deref(),
            Some("List paired devices by name")
        );
        let input_map = query.input.as_ref().expect("input present");
        assert_eq!(input_map.len(), 2, "two inputs");
        assert_eq!(input_map["name"], "device name filter");
        assert_eq!(input_map["ieee"], "device IEEE address");
    }

    #[test]
    fn rejects_flagged_agent_query_without_description() {
        let input = r#"
schema_version = 1

[query.list_devices]
description = ""
poll_interval_ms = 2000
agent_tool = true
tool_description = ""
"#;
        match parse_runtime_spec_str(input) {
            Err(ParseRuntimeSpecError::Validation(message)) => {
                assert_eq!(message, "agent tool query list_devices needs a description");
            }
            other => panic!("expected validation error, got {other:?}"),
        }
    }

    #[test]
    fn rejects_flagged_agent_action_with_invalid_input_name() {
        let input = r#"
schema_version = 1

[action.remove_device]
description = "Remove a device"
agent_tool = true
input = { "Bad-Name" = "device id" }
"#;
        match parse_runtime_spec_str(input) {
            Err(ParseRuntimeSpecError::Validation(message)) => {
                assert_eq!(
                    message,
                    "agent tool action remove_device has invalid input name: Bad-Name"
                );
            }
            other => panic!("expected validation error, got {other:?}"),
        }
    }

    #[test]
    fn parses_query_without_agent_tool_keys() {
        let input = r#"
schema_version = 1

[query.list_devices]
description = "List all paired devices"
poll_interval_ms = 2000
"#;
        let spec = parse_runtime_spec_str(input).expect("parse");
        let query = &spec.queries["list_devices"];
        assert!(!query.agent_tool, "agent_tool defaults to false");
        assert!(query.tool_description.is_none(), "no tool_description");
        assert!(query.input.is_none(), "no input");
    }

    #[test]
    fn parses_peer_exposure_on_actions_and_reads() {
        let input = r#"
schema_version = 1

[action.reconnect]
description = "Reconnect devices"
peer = { replay = "idempotent" }

[action.restart]
description = "Restart the daemon"
peer = { replay = "never" }

[query.devices]
description = "Device inventory"
poll_interval_ms = 1000
peer = { replay = "idempotent" }

[stream.live]
description = "Live state"
throttle_ms = 100
peer = { replay = "idempotent" }
"#;
        let spec = parse_runtime_spec_str(input).expect("parse");
        assert_eq!(
            spec.actions["reconnect"].peer,
            Some(PeerExposure {
                replay: PeerReplay::Idempotent,
            })
        );
        assert_eq!(
            spec.actions["restart"].peer,
            Some(PeerExposure {
                replay: PeerReplay::Never,
            })
        );
        assert_eq!(
            spec.queries["devices"].peer,
            Some(PeerExposure {
                replay: PeerReplay::Idempotent,
            })
        );
        assert_eq!(
            spec.streams["live"].peer,
            Some(PeerExposure {
                replay: PeerReplay::Idempotent,
            })
        );
    }

    #[test]
    fn defaults_peer_exposure_to_absent() {
        let input = r#"
schema_version = 1

[action.reconnect]
description = "Reconnect devices"

[query.devices]
description = "Device inventory"
poll_interval_ms = 1000

[stream.live]
description = "Live state"
throttle_ms = 100
"#;
        let spec = parse_runtime_spec_str(input).expect("parse");
        assert_eq!(spec.actions["reconnect"].peer, None);
        assert_eq!(spec.queries["devices"].peer, None);
        assert_eq!(spec.streams["live"].peer, None);
    }

    #[test]
    fn rejects_action_peer_exposure_without_replay() {
        let input = r#"
schema_version = 1

[action.reconnect]
description = "Reconnect devices"
peer = {}
"#;
        assert!(
            parse_runtime_spec_str(input).is_err(),
            "an exposed action must state its replay contract"
        );
    }

    #[test]
    fn queries_require_idempotency_but_mutating_streams_do_not() {
        for (kind, fields, allowed) in [
            ("query", "poll_interval_ms = 1000", false),
            ("stream", "throttle_ms = 100", true),
        ] {
            let source = format!(
                "schema_version = 1\n[{kind}.live]\ndescription = \"Live\"\n{fields}\npeer = {{ replay = \"never\" }}\n"
            );
            assert_eq!(parse_runtime_spec_str(&source).is_ok(), allowed, "{kind}");
        }
    }

    #[test]
    fn tool_description_prefers_override_and_falls_back_to_description() {
        let with_override = parse_runtime_spec_str(
            r#"
schema_version = 1

[action.remove_device]
description = "remove base"
tool_description = "Remove a paired device"

[query.list_devices]
description = "list base"
poll_interval_ms = 1000
tool_description = "List paired devices"
"#,
        )
        .expect("parse");
        assert_eq!(
            with_override.actions["remove_device"].tool_description(),
            "Remove a paired device"
        );
        assert_eq!(
            with_override.queries["list_devices"].tool_description(),
            "List paired devices"
        );
        let without_override = parse_runtime_spec_str(
            r#"
schema_version = 1

[action.remove_device]
description = "remove base"

[query.list_devices]
description = "list base"
poll_interval_ms = 1000
"#,
        )
        .expect("parse");
        assert_eq!(
            without_override.actions["remove_device"].tool_description(),
            "remove base"
        );
        assert_eq!(
            without_override.queries["list_devices"].tool_description(),
            "list base"
        );
    }
}

#[cfg(test)]
mod property_tests {
    use super::*;
    use proptest::prelude::*;

    fn valid_name_strategy() -> impl Strategy<Value = String> {
        "[a-z][a-z0-9_]{0,31}".prop_map(String::from)
    }

    proptest! {
        #[test]
        fn valid_names_always_parse_as_actions(name in valid_name_strategy()) {
            let input = format!(
                "schema_version = 1\n\n[action.{name}]\ndescription = \"test\"\n"
            );
            let result = parse_runtime_spec_str(&input);
            prop_assert!(result.is_ok(), "valid name {name} should parse: {:?}", result);
            let spec = result.unwrap();
            prop_assert!(spec.actions.contains_key(&name));
        }

        #[test]
        fn is_valid_runable_name_matches_regex(name in "[a-zA-Z0-9_ ]{0,32}") {
            let valid = is_valid_runable_name(&name);
            let expected = !name.is_empty()
                && name.chars().next().is_some_and(|c| c.is_ascii_lowercase())
                && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
            prop_assert_eq!(valid, expected, "mismatch on {:?}", name);
        }
    }
}
