use crate::contract::{
    ConfigSpec, FieldAlign, FieldDefault, FieldKind, ItemSpec, ListLeadSpec, NestedListSpec,
    NumberConstraints, RowActionSpec, RowControlSpec, RowSliderSpec, RowToggleSpec,
};
use crate::validation::{validate_spec_collect, ValidationError};
use indexmap::IndexMap;
use serde::Serialize;
use serde_json::Value;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ResolvedConfig {
    pub title: Option<String>,
    pub description: Option<String>,
    pub fields: Vec<ResolvedField>,
    pub sections: Vec<ResolvedSection>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ResolvedSection {
    pub id: String,
    pub label: String,
    pub description: Option<String>,
    pub actions: Vec<String>,
    pub fields: Vec<ResolvedField>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub platforms: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device_kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ResolvedField {
    pub id: String,
    pub kind: FieldKind,
    pub config_key: String,
    pub label: String,
    pub description: Option<String>,
    pub placeholder: Option<String>,
    pub value: FieldDefault,
    pub default: FieldDefault,
    pub options: Vec<String>,
    pub option_labels: std::collections::BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub card_description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item_label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lookup_label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lookup_picture: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub add_label: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub reorder: bool,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub option_pictures: std::collections::BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub lists: std::collections::BTreeMap<String, NestedListSpec>,
    pub key_label: Option<String>,
    pub entry_fields: std::collections::BTreeMap<String, FieldKind>,
    pub item: Option<ResolvedItemSpec>,
    pub show_when: Option<ResolvedShowWhen>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub platforms: Option<Vec<String>>,
    pub number: NumberConstraints,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub alpha: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_action: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_query: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_value_from: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub level_query: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub level_value_from: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub variant: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stream: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub row_label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub row_subtitle: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub row_action: Option<RowActionSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub row_actions: Vec<RowActionSpec>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub row_slider: Option<RowSliderSpec>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lead: Option<ListLeadSpec>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub items_label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item_card_field: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub empty_message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value_from: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label_map: Option<IndexMap<String, String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tone_map: Option<IndexMap<String, String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hide_values: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub align: Option<FieldAlign>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub inline: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub hide_when_empty: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub row_toggle: Option<RowToggleSpec>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub row_controls: Vec<RowControlSpec>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub row_swatch: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub detached: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ResolvedItemSpec {
    pub fields: std::collections::BTreeMap<String, FieldKind>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ResolvedShowWhen {
    pub field: String,
    pub equals: FieldDefault,
}

pub fn resolve_config(
    spec: &ConfigSpec,
    overrides: &serde_json::Value,
) -> Result<ResolvedConfig, Vec<ValidationError>> {
    resolve_config_for(spec, overrides, cfg!(debug_assertions))
}

pub fn resolve_config_for(
    spec: &ConfigSpec,
    overrides: &serde_json::Value,
    include_dev_only: bool,
) -> Result<ResolvedConfig, Vec<ValidationError>> {
    let upgraded = crate::validation::upgrade_retired_variants(spec);
    let spec = upgraded.as_ref();
    let normalized_overrides = normalize_config(spec, overrides);
    let mut errors = validate_spec_collect(spec);
    validate_overrides_shape(&normalized_overrides, &mut errors);
    if !errors.is_empty() {
        return Err(errors);
    }

    let mut root_fields = Vec::new();
    let mut sections = build_sections(spec, include_dev_only);

    for (id, field) in &spec.fields {
        let no_stored_value = !field.has_stored_value();
        let declared = field.default.clone().unwrap_or_else(|| match field.kind {
            FieldKind::Number => FieldDefault::Number(0.0),
            _ => FieldDefault::String(String::new()),
        });
        let default = widen_to_kind(declared, field.kind);
        let value = if no_stored_value {
            default.clone()
        } else {
            widen_to_kind(
                resolve_field_value(id, field, &default, &normalized_overrides, &mut errors),
                field.kind,
            )
        };
        let resolved = ResolvedField {
            id: id.clone(),
            kind: field.kind,
            config_key: config_key_for(id, field),
            label: field.label.clone().unwrap_or_else(|| humanize(id)),
            description: field.description.clone(),
            placeholder: field.placeholder.clone(),
            value,
            default,
            options: field.options.clone(),
            option_labels: field
                .option_labels
                .iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect(),
            card_description: field.card_description.clone(),
            item_label: field.item_label.clone(),
            lookup_label: field.lookup_label.clone(),
            lookup_picture: field.lookup_picture.clone(),
            add_label: field.add_label.clone(),
            reorder: field.reorder.unwrap_or(false),
            option_pictures: field
                .option_pictures
                .iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect(),
            lists: field
                .lists
                .iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect(),
            key_label: field.key_label.clone(),
            entry_fields: field
                .entry_fields
                .iter()
                .map(|(key, value)| (key.clone(), *value))
                .collect(),
            item: resolve_item_spec(field.item.as_ref()),
            show_when: field.show_when.as_ref().map(|show_when| ResolvedShowWhen {
                field: show_when.field.clone(),
                equals: show_when.equals.clone(),
            }),
            platforms: field.platforms.clone(),
            number: field.number.clone(),
            alpha: field.alpha,
            action: field.action.clone(),
            active_action: field.active_action.clone(),
            active_query: field.active_query.clone(),
            active_value_from: field.active_value_from.clone(),
            active_label: field.active_label.clone(),
            level_query: field.level_query.clone(),
            level_value_from: field.level_value_from.clone(),
            variant: field.variant.clone(),
            unit: field.unit.clone(),
            query: field.query.clone(),
            stream: field.stream.clone(),
            row_label: field.row_label.clone(),
            row_subtitle: field.row_subtitle.clone(),
            row_action: field.row_action.clone(),
            row_actions: field.row_actions.clone(),
            row_slider: field.row_slider.clone(),
            lead: field.lead.clone(),
            items_label: field.items_label.clone(),
            item_card_field: field.item_card_field.clone(),
            empty_message: field.empty_message.clone(),
            value_from: field.value_from.clone(),
            label_map: field.label_map.clone(),
            tone_map: field.tone_map.clone(),
            hide_values: field.hide_values.clone(),
            align: field.align,
            inline: field.inline.unwrap_or(false),
            hidden: field.hidden.unwrap_or(false),
            hide_when_empty: field.hide_when_empty.unwrap_or(false),
            row_toggle: field.row_toggle.clone(),
            row_controls: field.row_controls.clone(),
            row_swatch: field.row_swatch.clone(),
            detached: field.detached.unwrap_or(false),
        };
        push_resolved_field(
            &mut root_fields,
            &mut sections,
            field.section.as_deref(),
            resolved,
        );
    }

    Ok(ResolvedConfig {
        title: spec.title.clone(),
        description: spec.description.clone(),
        fields: root_fields,
        sections,
    })
}

pub fn normalize_config(spec: &ConfigSpec, overrides: &Value) -> Value {
    let mut normalized = overrides.clone();
    for (id, field) in &spec.fields {
        if field.kind != FieldKind::Select || field.options.is_empty() || field.query.is_some() {
            continue;
        }
        let config_key = config_key_for(id, field);
        let Some(value) = get_override_value_mut(&mut normalized, &config_key) else {
            continue;
        };
        let Some(selected) = value.as_str().map(str::to_owned) else {
            continue;
        };
        let Some(canonical) = canonical_select_option(&field.options, &selected) else {
            continue;
        };
        if canonical != selected {
            *value = Value::String(canonical.to_owned());
        }
    }
    normalized
}

fn get_override_value_mut<'a>(overrides: &'a mut Value, path: &str) -> Option<&'a mut Value> {
    let mut current = overrides;
    for part in path.split('.') {
        current = current.get_mut(part)?;
    }
    Some(current)
}

fn canonical_select_option<'a>(options: &'a [String], selected: &str) -> Option<&'a str> {
    if let Some(option) = options.iter().find(|option| option.as_str() == selected) {
        return Some(option.as_str());
    }
    let key = canonical_select_key(selected);
    let matches = options
        .iter()
        .filter(|option| canonical_select_key(option) == key)
        .collect::<Vec<_>>();
    (matches.len() == 1).then(|| matches[0].as_str())
}

fn canonical_select_key(value: &str) -> String {
    value
        .split_whitespace()
        .collect::<Vec<_>>()
        .join("-")
        .to_ascii_lowercase()
        .replace('_', "-")
}

pub fn widen_to_kind(value: FieldDefault, kind: FieldKind) -> FieldDefault {
    match (kind, &value) {
        (FieldKind::Number, FieldDefault::String(text)) => match text.trim().parse::<f64>() {
            Ok(number) if number.is_finite() => FieldDefault::Number(number),
            _ => FieldDefault::String(text.clone()),
        },
        (FieldKind::Boolean, FieldDefault::String(text)) => match text.as_str() {
            "true" => FieldDefault::Boolean(true),
            "false" => FieldDefault::Boolean(false),
            _ => FieldDefault::String(text.clone()),
        },
        (FieldKind::Boolean, FieldDefault::Number(number)) => match number {
            1.0 => FieldDefault::Boolean(true),
            0.0 => FieldDefault::Boolean(false),
            _ => FieldDefault::Number(*number),
        },
        (
            FieldKind::String | FieldKind::Select | FieldKind::Color,
            FieldDefault::Number(number),
        ) => FieldDefault::String(format!("{number}")),
        (FieldKind::String | FieldKind::Select | FieldKind::Color, FieldDefault::Boolean(flag)) => {
            FieldDefault::String(flag.to_string())
        }
        (FieldKind::StringArray, FieldDefault::String(text)) => {
            FieldDefault::StringArray(vec![text.clone()])
        }
        (FieldKind::ObjectArray, FieldDefault::StringArray(values)) if values.is_empty() => {
            FieldDefault::ObjectArray(Vec::new())
        }
        _ => value,
    }
}

fn resolve_item_spec(item: Option<&ItemSpec>) -> Option<ResolvedItemSpec> {
    let item = item?;
    if item.fields.is_empty() {
        return None;
    }
    Some(ResolvedItemSpec {
        fields: item.fields.iter().map(|(k, v)| (k.clone(), *v)).collect(),
    })
}

fn validate_overrides_shape(overrides: &serde_json::Value, errors: &mut Vec<ValidationError>) {
    if overrides.is_null() || overrides.is_object() {
        return;
    }
    errors.push(ValidationError::new("overrides", "must be a JSON object"));
}

fn build_sections(spec: &ConfigSpec, include_dev_only: bool) -> Vec<ResolvedSection> {
    spec.sections
        .iter()
        .filter(|(_, section)| include_dev_only || !section.dev_only)
        .map(|(id, section)| ResolvedSection {
            id: id.clone(),
            label: section.label.clone().unwrap_or_else(|| humanize(id)),
            description: section.description.clone(),
            actions: section.actions.clone(),
            fields: Vec::new(),
            platforms: section.platforms.clone(),
            device_kind: section.device_kind.clone(),
            page: section.page.clone(),
        })
        .collect()
}

fn resolve_field_value(
    id: &str,
    field: &crate::contract::FieldSpec,
    default: &FieldDefault,
    overrides: &serde_json::Value,
    errors: &mut Vec<ValidationError>,
) -> FieldDefault {
    let config_key = config_key_for(id, field);
    let raw = match get_override_value(overrides, &config_key) {
        Some(raw) => raw,
        None => return default.clone(),
    };
    let value = match field_default_from_override(raw) {
        Some(value) => value,
        None => {
            errors.push(ValidationError::new(
                format!("overrides.{id}"),
                format!("value does not match field type {}", field.kind.name()),
            ));
            return default.clone();
        }
    };
    value
}

fn get_override_value<'a>(
    overrides: &'a serde_json::Value,
    path: &str,
) -> Option<&'a serde_json::Value> {
    let mut current = overrides;
    for part in path.split('.') {
        current = current.get(part)?;
    }
    Some(current)
}

fn config_key_for(id: &str, field: &crate::contract::FieldSpec) -> String {
    field.config_key.clone().unwrap_or_else(|| id.to_string())
}

pub(crate) fn field_default_from_override(raw: &serde_json::Value) -> Option<FieldDefault> {
    if let Some(flag) = raw.as_bool() {
        return Some(FieldDefault::Boolean(flag));
    }
    if let Some(number) = raw.as_f64() {
        return Some(FieldDefault::Number(number));
    }
    if let Some(text) = raw.as_str() {
        return Some(FieldDefault::String(text.to_string()));
    }
    if let Some(values) = raw.as_array() {
        if let Some(strings) = string_array_from_json(values) {
            return Some(FieldDefault::StringArray(strings));
        }
        return object_array_from_json(values).map(FieldDefault::ObjectArray);
    }
    object_map_from_json(raw.as_object()?).map(FieldDefault::ObjectMap)
}

fn string_array_from_json(values: &[serde_json::Value]) -> Option<Vec<String>> {
    let mut result = Vec::with_capacity(values.len());
    for value in values {
        result.push(value.as_str()?.to_string());
    }
    Some(result)
}

fn object_array_from_json(
    values: &[serde_json::Value],
) -> Option<Vec<IndexMap<String, FieldDefault>>> {
    let mut result = Vec::with_capacity(values.len());
    for value in values {
        result.push(object_item_from_json(value)?);
    }
    Some(result)
}

fn object_item_from_json(value: &serde_json::Value) -> Option<IndexMap<String, FieldDefault>> {
    let object = value.as_object()?;
    let mut result = IndexMap::new();
    for (key, value) in object {
        result.insert(key.clone(), object_field_value_from_json(value)?);
    }
    Some(result)
}

fn object_field_value_from_json(value: &serde_json::Value) -> Option<FieldDefault> {
    if let Some(boolean) = value.as_bool() {
        return Some(FieldDefault::Boolean(boolean));
    }
    if let Some(number) = value.as_f64() {
        return Some(FieldDefault::Number(number));
    }
    if let Some(text) = value.as_str() {
        return Some(FieldDefault::String(text.to_string()));
    }
    let values = value.as_array()?;
    string_array_from_json(values).map(FieldDefault::StringArray)
}

fn object_map_from_json(
    values: &serde_json::Map<String, serde_json::Value>,
) -> Option<IndexMap<String, IndexMap<String, FieldDefault>>> {
    let mut result = IndexMap::new();
    for (key, value) in values {
        result.insert(key.clone(), object_item_from_json(value)?);
    }
    Some(result)
}

fn push_resolved_field(
    root_fields: &mut Vec<ResolvedField>,
    sections: &mut [ResolvedSection],
    section_id: Option<&str>,
    field: ResolvedField,
) {
    let section_id = match section_id {
        Some(section_id) => section_id,
        None => {
            root_fields.push(field);
            return;
        }
    };
    if let Some(section) = sections.iter_mut().find(|section| section.id == section_id) {
        section.fields.push(field);
    }
}

fn humanize(value: &str) -> String {
    value
        .split(['_', '-'])
        .filter(|part| !part.is_empty())
        .map(title_case)
        .collect::<Vec<_>>()
        .join(" ")
}

fn title_case(value: &str) -> String {
    let mut chars = value.chars();
    let first = match chars.next() {
        Some(first) => first,
        None => return String::new(),
    };
    let mut result = String::new();
    result.extend(first.to_uppercase());
    result.push_str(chars.as_str());
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::parse_spec_str;

    const FREE_FORM_SPEC: &str = r#"
schema_version = 1

[field.service_commands]
type = "string_array"
config_key = "service_commands"
default = []
"#;

    #[test]
    fn dev_only_sections_drop_outside_dev_builds() {
        let spec = parse_spec_str(
            r#"
schema_version = 1

[section.main]
label = "Main"

[section.debug]
label = "Debug"
dev_only = true

[field.visible]
type = "boolean"
config_key = "visible"
section = "main"
default = true

[field.ghost]
type = "boolean"
config_key = "ghost"
section = "debug"
default = false
"#,
        )
        .unwrap();

        let release: Vec<_> = build_sections(&spec, false)
            .into_iter()
            .map(|section| section.id)
            .collect();
        assert_eq!(release, ["main"]);
        let dev: Vec<_> = build_sections(&spec, true)
            .into_iter()
            .map(|section| section.id)
            .collect();
        assert_eq!(dev, ["main", "debug"]);

        let section_ids = |include_dev_only: bool| -> Vec<String> {
            resolve_config_for(&spec, &serde_json::json!({}), include_dev_only)
                .unwrap()
                .sections
                .into_iter()
                .map(|section| section.id)
                .collect()
        };
        assert_eq!(section_ids(false), ["main"]);
        assert_eq!(section_ids(true), ["main", "debug"]);
    }

    #[test]
    fn free_form_string_array_normalizes_overrides_and_defaults() {
        let spec = parse_spec_str(FREE_FORM_SPEC).unwrap();
        let resolved = resolve_config(
            &spec,
            &serde_json::json!({ "service_commands": ["cargo watch", "tail -f"] }),
        )
        .unwrap();
        let field = &resolved.fields[0];
        assert_eq!(field.kind, FieldKind::StringArray);
        assert_eq!(
            field.value,
            FieldDefault::StringArray(vec!["cargo watch".to_string(), "tail -f".to_string()])
        );
        assert_eq!(field.default, FieldDefault::StringArray(Vec::new()));
    }

    #[test]
    fn free_form_string_array_scalar_override_widens_to_a_single_item_list() {
        let spec = parse_spec_str(FREE_FORM_SPEC).unwrap();
        let resolved = resolve_config(
            &spec,
            &serde_json::json!({ "service_commands": "cargo watch" }),
        )
        .unwrap();
        let field = &resolved.fields[0];
        assert_eq!(
            field.value,
            FieldDefault::StringArray(vec!["cargo watch".to_string()]),
            "a scalar override widens to a single-item list so the editor stays usable"
        );
    }

    #[test]
    fn an_empty_object_array_default_keeps_its_declared_kind() {
        let spec = parse_spec_str(
            r#"
schema_version = 1

[field.switchable_panels]
type = "object_array"
default = []

[field.switchable_panels.item.fields]
app = "string"
switchable = "boolean"
"#,
        )
        .unwrap();

        for (label, overrides) in [
            ("contract default", serde_json::json!({})),
            (
                "empty override",
                serde_json::json!({ "switchable_panels": [] }),
            ),
        ] {
            let resolved = resolve_config(&spec, &overrides).unwrap();
            assert_eq!(
                resolved.fields[0].value,
                FieldDefault::ObjectArray(Vec::new()),
                "{label} must stay an object array so renderers can build an editor"
            );
            assert_eq!(
                resolved.fields[0].default,
                FieldDefault::ObjectArray(Vec::new())
            );
        }
    }

    #[test]
    fn select_overrides_normalize_unique_legacy_aliases() {
        let spec = parse_spec_str(
            r#"
schema_version = 1

[field.corner]
type = "select"
config_key = "placement.corner"
default = "top-right"
options = ["top-left", "top-right"]
"#,
        )
        .unwrap();

        let normalized = normalize_config(
            &spec,
            &serde_json::json!({
                "placement": {"corner": " TOP_LEFT "},
                "other": "unchanged"
            }),
        );

        assert_eq!(
            normalized,
            serde_json::json!({
                "placement": {"corner": "top-left"},
                "other": "unchanged"
            })
        );

        let resolved = resolve_config(
            &spec,
            &serde_json::json!({"placement": {"corner": " TOP_LEFT "}}),
        )
        .unwrap();
        assert_eq!(
            resolved
                .fields
                .iter()
                .find(|field| field.id == "corner")
                .unwrap()
                .value,
            FieldDefault::String("top-left".to_string())
        );
    }

    #[test]
    fn select_override_alias_policy_preserves_unknown_and_ambiguous_values() {
        let spec = parse_spec_str(
            r#"
schema_version = 1

[field.corner]
type = "select"
default = "top-right"
options = ["top-left", "top-right"]
"#,
        )
        .unwrap();

        for (input, expected) in [
            ("top-left", "top-left"),
            (" TOP_LEFT ", "top-left"),
            ("ToP_LeFt", "top-left"),
            ("top_left", "top-left"),
            ("top left", "top-left"),
            ("Top Right", "top-right"),
            ("top   right", "top-right"),
            ("topleft", "topleft"),
            ("TL", "TL"),
        ] {
            let normalized = normalize_config(&spec, &serde_json::json!({"corner": input}));
            assert_eq!(normalized["corner"], expected, "input {input:?}");
        }

        let ambiguous = parse_spec_str(
            r#"
schema_version = 1

[field.corner]
type = "select"
default = "top-left"
options = ["top-left", "top_left"]
"#,
        )
        .unwrap();
        let normalized = normalize_config(&ambiguous, &serde_json::json!({"corner": " TOP_LEFT "}));
        assert_eq!(normalized["corner"], " TOP_LEFT ");
    }

    #[test]
    fn the_resolved_field_carries_the_level_query() {
        let spec = parse_spec_str(
            r#"
schema_version = 1

[field.volume]
type = "number"
default = 0
min = 0
max = 100
variant = "slider"
action = "set_volume"
active_query = "volume"
active_value_from = "volume"
level_query = "levels"
level_value_from = "output"
"#,
        )
        .unwrap();
        let resolved = resolve_config(&spec, &serde_json::json!({})).unwrap();
        let field = &resolved.fields[0];
        assert_eq!(field.variant.as_deref(), Some("slider"));
        assert_eq!(field.level_query.as_deref(), Some("levels"));
        assert_eq!(field.level_value_from.as_deref(), Some("output"));
    }

    #[test]
    fn an_installed_contract_with_a_retired_slider_still_resolves() {
        for retired in ["level_slider", "wide_slider"] {
            let spec = parse_spec_str(&format!(
                r#"
schema_version = 1

[field.volume]
type = "number"
default = 0
min = 0
max = 100
variant = "{retired}"
level_query = "levels"
level_value_from = "output"
"#
            ))
            .unwrap();
            assert!(crate::validation::validate_spec(&spec).is_err());
            let resolved = resolve_config(&spec, &serde_json::json!({})).unwrap();
            let field = &resolved.fields[0];
            assert_eq!(field.variant.as_deref(), Some("slider"), "{retired}");
            assert_eq!(field.level_query.as_deref(), Some("levels"));
            assert!(crate::defaults::defaults_json_from_spec(&spec).is_ok());
        }
    }

    #[test]
    fn the_resolved_field_carries_the_declared_unit() {
        let spec = parse_spec_str(
            r#"
schema_version = 1

[field.repeat_delay]
type = "number"
default = 500
min = 100
max = 1000
unit = "ms"

[field.count]
type = "number"
default = 3
"#,
        )
        .unwrap();
        let resolved = resolve_config(&spec, &serde_json::json!({})).unwrap();
        let unit = |id: &str| {
            resolved
                .fields
                .iter()
                .find(|field| field.id == id)
                .and_then(|field| field.unit.clone())
        };
        assert_eq!(unit("repeat_delay").as_deref(), Some("ms"));
        assert_eq!(unit("count"), None);
    }

    #[test]
    fn a_live_number_without_a_default_is_refused() {
        let spec = parse_spec_str(
            r#"
schema_version = 1

[field.volume]
type = "number"
min = 0
max = 100
action = "set_volume"
active_query = "volume"
active_value_from = "volume"
"#,
        )
        .unwrap();
        let errors = resolve_config(&spec, &serde_json::json!({})).unwrap_err();
        assert!(
            errors
                .iter()
                .any(|error| error.path == "field.volume.default"),
            "{errors:?}"
        );
    }

    #[test]
    fn a_page_field_resolves_without_a_stored_value_and_a_hidden_field_with_one() {
        let spec = parse_spec_str(
            r#"
schema_version = 1

[section.adapter]
page = "bluetooth_page"

[section.bluetooth]

[field.bluetooth_page]
type = "page"
section = "bluetooth"

[field.devices]
type = "list"
query = "devices"
inline = true
section = "adapter"

[field.devices.row_toggle]
action = "enable"
active_action = "disable"
active_when = "enabled"

[field.managed]
type = "string_array"
default = ["AA"]
hidden = true
"#,
        )
        .unwrap();
        let resolved = resolve_config(&spec, &serde_json::json!({ "managed": ["BB"] })).unwrap();
        let section = resolved
            .sections
            .iter()
            .find(|section| section.id == "adapter")
            .unwrap();
        assert_eq!(section.page.as_deref(), Some("bluetooth_page"));
        let find = |id: &str| {
            resolved
                .sections
                .iter()
                .flat_map(|section| &section.fields)
                .chain(&resolved.fields)
                .find(|field| field.id == id)
                .unwrap()
        };
        let page = find("bluetooth_page");
        assert_eq!(page.kind, FieldKind::Page);
        assert_eq!(page.value, page.default);
        assert!(!page.inline && !page.hidden && !page.hide_when_empty);
        let devices = find("devices");
        assert!(devices.inline);
        assert_eq!(devices.row_toggle.as_ref().unwrap().action, "enable");
        let managed = find("managed");
        assert!(managed.hidden);
        assert_eq!(
            managed.value,
            FieldDefault::StringArray(vec!["BB".to_string()])
        );
        let defaults = crate::defaults::defaults_json_from_spec(&spec).unwrap();
        assert_eq!(defaults, serde_json::json!({ "managed": ["AA"] }));
    }
}
