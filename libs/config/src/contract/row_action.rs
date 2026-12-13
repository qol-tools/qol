use serde_json::{Map, Value};

use super::{RowActionSpec, RowControlSpec, RowSliderSpec, RowToggleConfirmSpec, RowToggleSpec};

const DANGER_TONE: &str = "danger";

#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedRowAction {
    pub action: String,
    pub open: Option<String>,
    pub label: String,
    pub description: Option<String>,
    pub input: Value,
    pub member_of: Option<String>,
    pub member: Option<String>,
    pub danger: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedRowToggle {
    pub on: bool,
    pub turn_on: ResolvedRowAction,
    pub turn_off: ResolvedRowAction,
    pub confirm_on: Option<ResolvedRowConfirm>,
    pub confirm_off: Option<ResolvedRowConfirm>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedRowConfirm {
    pub title: String,
    pub detail: String,
    pub yes: String,
}

impl ResolvedRowToggle {
    pub fn confirm_for(&self, turn_on: bool) -> Option<&ResolvedRowConfirm> {
        if turn_on {
            self.confirm_on.as_ref()
        } else {
            self.confirm_off.as_ref()
        }
    }
}

pub fn resolve_row_actions(
    row_action: Option<&RowActionSpec>,
    row_actions: &[RowActionSpec],
    row: &Value,
) -> Vec<ResolvedRowAction> {
    row_action
        .into_iter()
        .chain(row_actions)
        .filter(|spec| row_action_is_visible(spec, row))
        .map(|spec| ResolvedRowAction {
            action: spec.action.clone(),
            open: spec.open.clone(),
            label: spec.label.clone().unwrap_or_else(|| "Run".into()),
            description: spec.description.clone(),
            input: resolve_input(spec.input.as_ref(), row),
            member_of: spec.member_of.clone(),
            member: spec
                .member
                .as_deref()
                .map(|template| interpolate_row_template(template, row)),
            danger: spec.tone.as_deref() == Some(DANGER_TONE),
        })
        .collect()
}

pub fn resolve_row_toggle(spec: &RowToggleSpec, row: &Value) -> ResolvedRowToggle {
    let resolve = |action: &str| ResolvedRowAction {
        action: action.to_string(),
        open: None,
        label: "Run".into(),
        description: None,
        input: resolve_input(spec.input.as_ref(), row),
        member_of: None,
        member: None,
        danger: false,
    };
    ResolvedRowToggle {
        on: row.get(&spec.active_when).is_some_and(value_is_truthy),
        turn_on: resolve(&spec.action),
        turn_off: resolve(&spec.active_action),
        confirm_on: resolve_confirm(spec.confirm_on.as_ref(), row),
        confirm_off: resolve_confirm(spec.confirm_off.as_ref(), row),
    }
}

fn resolve_confirm(spec: Option<&RowToggleConfirmSpec>, row: &Value) -> Option<ResolvedRowConfirm> {
    spec.map(|spec| ResolvedRowConfirm {
        title: interpolate_row_template(&spec.title, row),
        detail: interpolate_row_template(&spec.detail, row),
        yes: interpolate_row_template(&spec.yes, row),
    })
}

pub fn resolve_row_control_action(
    control: &RowControlSpec,
    row: &Value,
    value: Value,
    turn_off: bool,
) -> ResolvedRowAction {
    let mut merged = row.clone();
    if !merged.is_object() {
        merged = serde_json::json!({});
    }
    merged["value"] = value;
    let action = control
        .active_action
        .as_deref()
        .filter(|_| turn_off)
        .unwrap_or(&control.action);
    ResolvedRowAction {
        action: action.to_string(),
        open: None,
        label: control.label.clone(),
        description: control.description.clone(),
        input: resolve_input(control.input.as_ref(), &merged),
        member_of: None,
        member: None,
        danger: false,
    }
}

pub fn resolve_slider_action(slider: &RowSliderSpec, row: &Value, value: f64) -> ResolvedRowAction {
    let mut merged = row.clone();
    if !merged.is_object() {
        merged = serde_json::json!({});
    }
    merged["value"] = slider_value_json(value);
    ResolvedRowAction {
        action: slider.action.clone(),
        open: None,
        label: "Run".into(),
        description: None,
        input: resolve_input(slider.input.as_ref(), &merged),
        member_of: None,
        member: None,
        danger: false,
    }
}

fn slider_value_json(value: f64) -> Value {
    if value.fract() == 0.0 && value >= i64::MIN as f64 && value <= i64::MAX as f64 {
        serde_json::json!(value as i64)
    } else {
        serde_json::json!(value)
    }
}

fn row_action_is_visible(action: &RowActionSpec, row: &Value) -> bool {
    let Some(key) = action.when.as_deref() else {
        return true;
    };
    row.get(key).is_some_and(value_is_truthy)
}

fn value_is_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(value) => *value,
        Value::Number(value) => value.as_f64().is_some_and(|value| value != 0.0),
        Value::String(value) => !value.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

fn resolve_input(input: Option<&indexmap::IndexMap<String, String>>, row: &Value) -> Value {
    let input = input
        .into_iter()
        .flatten()
        .map(|(key, template)| (key.clone(), interpolate_row_value(template, row)))
        .collect::<Map<_, _>>();
    Value::Object(input)
}

fn interpolate_row_value(template: &str, row: &Value) -> Value {
    if let Some(key) = exact_placeholder(template) {
        return row.get(key).cloned().unwrap_or(Value::Null);
    }
    Value::String(interpolate_row_template(template, row))
}

fn exact_placeholder(template: &str) -> Option<&str> {
    let key = template.strip_prefix('{')?.strip_suffix('}')?;
    placeholder_key(key).then_some(key)
}

fn placeholder_key(key: &str) -> bool {
    !key.is_empty()
        && key
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

pub fn interpolate_row_template(template: &str, row: &Value) -> String {
    let mut rendered = String::new();
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        rendered.push_str(&rest[..open]);
        let tail = &rest[open + 1..];
        let Some(close) = tail.find('}') else {
            rendered.push_str(&rest[open..]);
            return rendered;
        };
        let key = &tail[..close];
        if !placeholder_key(key) {
            rendered.push('{');
            rest = tail;
            continue;
        }
        if let Some(value) = row.get(key) {
            rendered.push_str(&row_value_text(value));
        }
        rest = &tail[close + 1..];
    }
    rendered.push_str(rest);
    rendered
}

pub fn row_template_keys(template: &str) -> Vec<String> {
    let mut keys = Vec::new();
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        let tail = &rest[open + 1..];
        let Some(close) = tail.find('}') else {
            break;
        };
        let key = &tail[..close];
        if !placeholder_key(key) {
            rest = tail;
            continue;
        }
        keys.push(key.to_string());
        rest = &tail[close + 1..];
    }
    keys
}

fn row_value_text(value: &Value) -> String {
    value
        .as_str()
        .map(str::to_string)
        .unwrap_or_else(|| match value {
            Value::Null => String::new(),
            value => value.to_string(),
        })
}

#[cfg(test)]
mod tests {
    use indexmap::IndexMap;

    use super::{
        interpolate_row_template, resolve_row_actions, resolve_row_control_action,
        resolve_row_toggle, resolve_slider_action, row_template_keys, RowActionSpec, RowSliderSpec,
        RowToggleConfirmSpec, RowToggleSpec,
    };

    fn action(
        name: &str,
        label: Option<&str>,
        description: Option<&str>,
        when: Option<&str>,
    ) -> RowActionSpec {
        RowActionSpec {
            action: name.into(),
            open: None,
            input: Some(IndexMap::from([
                ("address".into(), "{address}".into()),
                ("message".into(), "Connect {name} ({missing})".into()),
            ])),
            label: label.map(str::to_string),
            description: description.map(str::to_string),
            key: None,
            when: when.map(str::to_string),
            member_of: None,
            member: None,
            tone: None,
        }
    }

    #[test]
    fn resolves_visible_actions_in_contract_order_with_typed_input() {
        let primary = action("inspect", None, None, None);
        let actions = [
            action(
                "connect",
                Some("Connect"),
                Some("Connects it."),
                Some("can_connect"),
            ),
            action(
                "disconnect",
                Some("Disconnect"),
                None,
                Some("can_disconnect"),
            ),
        ];
        let row = serde_json::json!({
            "address": 42,
            "name": "Keyboard",
            "can_connect": true,
            "can_disconnect": false
        });

        let resolved = resolve_row_actions(Some(&primary), &actions, &row);

        assert_eq!(resolved.len(), 2);
        assert_eq!(resolved[0].action, "inspect");
        assert_eq!(resolved[0].open, None);
        assert_eq!(resolved[0].label, "Run");
        assert_eq!(resolved[0].description, None);
        assert_eq!(resolved[1].action, "connect");
        assert_eq!(resolved[1].label, "Connect");
        assert_eq!(resolved[1].description.as_deref(), Some("Connects it."));
        assert_eq!(resolved[1].input["address"], serde_json::json!(42));
        assert_eq!(
            resolved[1].input["message"],
            serde_json::json!("Connect Keyboard ()")
        );
    }

    #[test]
    fn interpolate_row_template_matches_the_web_regex() {
        let row = serde_json::json!({
            "name": "WH-1000XM4",
            "index": 5,
            "paired": true,
            "nulled": null,
            "a": "A",
            "b": "B",
        });
        let cases = [
            ("{name}", "WH-1000XM4", "key present as string renders bare"),
            (
                "{index}",
                "5",
                "key present as number renders its JSON form",
            ),
            (
                "{paired}",
                "true",
                "key present as bool renders its JSON form",
            ),
            ("{nulled}", "", "key present as null renders nothing"),
            ("{missing}", "", "key absent entirely renders nothing"),
            (
                "{name} on {missing}",
                "WH-1000XM4 on ",
                "only the resolvable placeholder is replaced",
            ),
            (
                "{not a key}",
                "{not a key}",
                "a non-word brace expression is left verbatim",
            ),
            ("{}", "{}", "an empty brace pair is left verbatim"),
            (
                "plain text",
                "plain text",
                "a template without placeholders is unchanged",
            ),
            ("{abc", "{abc", "an unclosed brace is left verbatim"),
            (
                "{a{b}",
                "{aB",
                "a nested brace resolves only the inner placeholder",
            ),
            ("{a}}", "A}", "a trailing brace survives the replacement"),
            (
                "{ name }",
                "{ name }",
                "a spaced brace expression is left verbatim",
            ),
        ];
        for (template, expected, label) in cases {
            assert_eq!(
                interpolate_row_template(template, &row),
                expected,
                "{label}: template {template:?}"
            );
        }
    }

    #[test]
    fn row_template_keys_follow_the_renderer_rule() {
        let cases: [(&str, &[&str]); 6] = [
            ("{name} {x-y}", &["name"]),
            ("{name}{path}", &["name", "path"]),
            ("no placeholders", &[]),
            ("{a{b}", &["b"]),
            ("{abc", &[]),
            ("{} { name }", &[]),
        ];
        for (template, expected) in cases {
            assert_eq!(
                row_template_keys(template),
                expected,
                "template {template:?}"
            );
        }
    }

    #[test]
    fn resolves_slider_action_with_merged_value_and_interpolated_input() {
        let slider = RowSliderSpec {
            value_from: "volume".into(),
            min: 0.0,
            max: 100.0,
            step: 1.0,
            action: "set_volume".into(),
            input: Some(indexmap::IndexMap::from([
                ("id".into(), "{id}".into()),
                ("volume".into(), "{value}".into()),
                ("message".into(), "set {name} to {value}".into()),
            ])),
        };
        let row = serde_json::json!({
            "id": "kbd",
            "name": "Keyboard",
            "volume": 30,
        });

        let resolved = resolve_slider_action(&slider, &row, 42.0);

        assert_eq!(resolved.action, "set_volume");
        assert_eq!(resolved.input["id"], serde_json::json!("kbd"));
        assert_eq!(resolved.input["volume"], serde_json::json!(42));
        assert_eq!(
            resolved.input["message"],
            serde_json::json!("set Keyboard to 42")
        );
    }

    #[test]
    fn slider_dispatch_merges_value_over_any_row_value() {
        let slider = RowSliderSpec {
            value_from: "volume".into(),
            min: 0.0,
            max: 100.0,
            step: 1.0,
            action: "set_volume".into(),
            input: Some(indexmap::IndexMap::from([(
                "value".into(),
                "{value}".into(),
            )])),
        };
        let row = serde_json::json!({"id": "speaker", "value": 99});

        let resolved = resolve_slider_action(&slider, &row, 7.0);

        assert_eq!(resolved.input["value"], serde_json::json!(7));
    }

    #[test]
    fn an_open_action_resolves_to_the_field_it_opens() {
        let open = RowActionSpec {
            action: String::new(),
            open: Some("devices".into()),
            ..action("", Some("Open"), None, Some("paired"))
        };
        let row = serde_json::json!({ "address": "AA", "paired": true });

        let resolved = resolve_row_actions(None, std::slice::from_ref(&open), &row);

        assert_eq!(resolved.len(), 1);
        assert_eq!(resolved[0].open.as_deref(), Some("devices"));
        assert_eq!(resolved[0].label, "Open");
        assert!(resolve_row_actions(None, &[open], &serde_json::json!({})).is_empty());
    }

    #[test]
    fn when_gate_matches_row_value_truthiness() {
        let action = action("run", None, None, Some("enabled"));
        let cases = [
            (serde_json::json!(null), false),
            (serde_json::json!(false), false),
            (serde_json::json!(0), false),
            (serde_json::json!(""), false),
            (serde_json::json!(true), true),
            (serde_json::json!(1), true),
            (serde_json::json!("yes"), true),
            (serde_json::json!([]), true),
        ];
        for (enabled, expected) in cases {
            let row = serde_json::json!({ "enabled": enabled });
            assert_eq!(
                !resolve_row_actions(Some(&action), &[], &row).is_empty(),
                expected,
                "enabled: {enabled}"
            );
        }
    }

    #[test]
    fn a_membership_action_resolves_its_member_against_the_item() {
        let membership = RowActionSpec {
            member_of: Some("managed_devices".into()),
            member: Some("{address}".into()),
            ..action("", Some("Reconnect automatically"), None, None)
        };
        let row = serde_json::json!({ "address": "AA:BB" });

        let resolved = resolve_row_actions(None, std::slice::from_ref(&membership), &row);

        assert_eq!(resolved.len(), 1);
        assert_eq!(resolved[0].member_of.as_deref(), Some("managed_devices"));
        assert_eq!(resolved[0].member.as_deref(), Some("AA:BB"));
        assert!(!resolved[0].danger);
        let gated = RowActionSpec {
            when: Some("paired".into()),
            ..membership
        };
        assert!(resolve_row_actions(None, &[gated], &row).is_empty());
    }

    #[test]
    fn a_row_control_sends_its_value_and_picks_the_action_for_the_way_it_turns() {
        let control: crate::contract::RowControlSpec = toml::from_str(
            r#"
control = "switch"
label = "Power"
value_from = "on"
action = "light_on"
active_action = "light_off"
input = { ieee = "{ieee}", value = "{value}" }
"#,
        )
        .expect("parse control");
        let row = serde_json::json!({ "ieee": "AA:BB", "on": true });
        let cases = [
            (serde_json::json!(40), false, "light_on"),
            (serde_json::json!("#FFB46B"), false, "light_on"),
            (serde_json::json!(false), true, "light_off"),
        ];
        for (value, turn_off, action) in cases {
            let resolved = resolve_row_control_action(&control, &row, value.clone(), turn_off);
            assert_eq!(resolved.action, action, "{value}");
            assert_eq!(
                resolved.input,
                serde_json::json!({ "ieee": "AA:BB", "value": value })
            );
            assert_eq!(resolved.label, "Power");
        }
    }

    #[test]
    fn a_danger_tone_resolves_to_a_danger_action() {
        let cases = [
            (Some("danger"), true),
            (Some("other"), false),
            (None, false),
        ];
        for (tone, expected) in cases {
            let spec = RowActionSpec {
                tone: tone.map(str::to_string),
                ..action("remove", Some("Remove"), None, None)
            };
            let resolved = resolve_row_actions(Some(&spec), &[], &serde_json::json!({}));
            assert_eq!(resolved[0].danger, expected, "tone {tone:?}");
            assert_eq!(resolved[0].member_of, None);
            assert_eq!(resolved[0].member, None);
        }
    }

    #[test]
    fn a_row_toggle_resolves_its_state_and_both_actions_against_the_item() {
        let toggle = RowToggleSpec {
            action: "enable".into(),
            active_action: "disable".into(),
            active_when: "enabled".into(),
            input: Some(IndexMap::from([("id".into(), "{id}".into())])),
            confirm_on: None,
            confirm_off: None,
        };
        let cases = [
            (serde_json::json!({ "id": 7, "enabled": true }), true),
            (serde_json::json!({ "id": 7, "enabled": false }), false),
            (serde_json::json!({ "id": 7 }), false),
        ];
        for (row, on) in cases {
            let resolved = resolve_row_toggle(&toggle, &row);
            assert_eq!(resolved.on, on, "row {row}");
            assert_eq!(resolved.turn_on.action, "enable");
            assert_eq!(resolved.turn_off.action, "disable");
            assert_eq!(resolved.turn_on.input["id"], serde_json::json!(7));
            assert_eq!(resolved.turn_off.input["id"], serde_json::json!(7));
        }
    }

    #[test]
    fn a_row_toggle_confirm_interpolates_the_item_and_answers_by_direction() {
        let confirm = |title: &str| RowToggleConfirmSpec {
            title: title.into(),
            detail: "Ask {name} first.".into(),
            yes: "Go".into(),
        };
        let toggle = RowToggleSpec {
            action: "enable".into(),
            active_action: "disable".into(),
            active_when: "enabled".into(),
            input: None,
            confirm_on: Some(confirm("Turn on {name}?")),
            confirm_off: None,
        };
        let resolved = resolve_row_toggle(&toggle, &serde_json::json!({ "name": "Zed" }));
        let on = resolved.confirm_for(true).expect("confirm on");
        assert_eq!(on.title, "Turn on Zed?");
        assert_eq!(on.detail, "Ask Zed first.");
        assert_eq!(on.yes, "Go");
        assert_eq!(resolved.confirm_for(false), None);
    }

    #[test]
    fn a_row_toggle_without_a_confirm_asks_nothing() {
        let toggle = RowToggleSpec {
            action: "enable".into(),
            active_action: "disable".into(),
            active_when: "enabled".into(),
            input: None,
            confirm_on: None,
            confirm_off: None,
        };
        let resolved = resolve_row_toggle(&toggle, &serde_json::json!({}));
        assert_eq!(resolved.confirm_for(true), None);
        assert_eq!(resolved.confirm_for(false), None);
    }
}
