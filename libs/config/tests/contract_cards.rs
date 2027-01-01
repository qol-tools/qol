use qol_config::contract::{
    is_picture_spec, parse_spec_str, ConfigSpec, FieldDefault, FieldKind, FieldSpec, SectionSpec,
};
use qol_config::validation::validate_spec;
use qol_platform::Os;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

fn repository_root() -> PathBuf {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    manifest_dir.join("../..")
}

fn plugin_directories(root: &Path) -> Vec<PathBuf> {
    let mut directories = Vec::new();
    let plugins = root.join("plugins");
    let entries = std::fs::read_dir(plugins).expect("read plugins directory");
    for entry in entries {
        directories.push(entry.expect("plugin entry").path());
    }
    directories.sort();
    directories
}

fn core_config_files(pages: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(pages)
        .expect("read core settings directory")
        .map(|entry| entry.expect("core settings entry").path())
        .filter(|path| path.to_string_lossy().ends_with("-config.toml"))
        .collect();
    assert!(files.len() >= 2, "core settings contracts moved: {files:?}");
    files.sort();
    files
}

fn config_files() -> Vec<PathBuf> {
    let root = repository_root();
    let mut files = core_config_files(&root.join("apps/tray/src/settings_surface/platform"));
    for directory in plugin_directories(&root) {
        let config = directory.join("qol-config.toml");
        if config.is_file() {
            files.push(config);
        }
    }
    files
}

fn configs() -> Vec<(PathBuf, ConfigSpec)> {
    let mut loaded = Vec::new();
    for path in config_files() {
        let content = std::fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
        let spec = parse_spec_str(&content)
            .unwrap_or_else(|error| panic!("parse {}: {error}", path.display()));
        loaded.push((path, spec));
    }
    loaded
}

fn opens_card(field: &FieldSpec) -> bool {
    if field.kind == FieldKind::List && field.inline == Some(true) {
        return false;
    }
    let card_kinds = [
        FieldKind::Select,
        FieldKind::ObjectArray,
        FieldKind::ObjectMap,
        FieldKind::List,
        FieldKind::DisplayLayout,
        FieldKind::Gamepad,
        FieldKind::QrCode,
        FieldKind::Placement,
    ];
    if card_kinds.contains(&field.kind) {
        return true;
    }
    needs_item_label(field)
}

fn needs_item_label(field: &FieldSpec) -> bool {
    if field.kind == FieldKind::ObjectArray {
        return true;
    }
    if field.kind == FieldKind::ObjectMap {
        return true;
    }
    field.kind == FieldKind::StringArray && field.options.is_empty() && field.query.is_none()
}

fn nested_string_keys(field: &FieldSpec) -> Vec<&str> {
    let mut keys = Vec::new();
    if let Some(item) = field.item.as_ref() {
        for (key, kind) in &item.fields {
            if *kind == FieldKind::StringArray && !key.ends_with("_mods") {
                keys.push(key.as_str());
            }
        }
    }
    for (key, kind) in &field.entry_fields {
        if *kind == FieldKind::StringArray && !key.ends_with("_mods") {
            keys.push(key.as_str());
        }
    }
    keys
}

#[test]
fn every_shipped_contract_parses_and_validates() {
    for (path, spec) in configs() {
        if let Err(errors) = validate_spec(&spec) {
            panic!("{} does not validate: {errors:?}", path.display());
        }
    }
}

#[test]
fn rows_never_copy_their_section_description() {
    let plain = |text: &str| text.trim().trim_end_matches('.').to_lowercase();
    for (path, spec) in configs() {
        for (id, field) in &spec.fields {
            let caption = field
                .section
                .as_ref()
                .and_then(|section| spec.sections.get(section))
                .and_then(|section| section.description.as_deref());
            let (Some(caption), Some(description)) = (caption, field.description.as_deref()) else {
                continue;
            };
            assert_ne!(
                plain(description),
                plain(caption),
                "{}: field.{id} repeats its section description",
                path.display()
            );
        }
    }
}

#[test]
fn hidden_status_values_are_values_the_row_can_show() {
    for (path, spec) in configs() {
        for (id, field) in &spec.fields {
            let Some(hidden) = field.hide_values.as_ref() else {
                continue;
            };
            let labels = field.label_map.as_ref();
            for value in hidden {
                assert!(
                    labels.is_some_and(|labels| labels.contains_key(value)),
                    "{}: field.{id} hides {value}, which its label_map does not name",
                    path.display()
                );
            }
            assert!(
                labels.is_some_and(|labels| labels.keys().any(|key| !hidden.contains(key))),
                "{}: field.{id} hides every value it can show",
                path.display()
            );
        }
    }
}

#[test]
fn card_opening_fields_carry_a_card_description() {
    for (path, spec) in configs() {
        for (id, field) in &spec.fields {
            if !opens_card(field) {
                continue;
            }
            assert!(
                field.card_description.is_some(),
                "{}: field.{id} opens a card without card_description",
                path.display()
            );
        }
    }
}

#[test]
fn card_opening_fields_carry_an_item_label() {
    for (path, spec) in configs() {
        for (id, field) in &spec.fields {
            if !needs_item_label(field) {
                continue;
            }
            assert!(
                field.item_label.is_some(),
                "{}: field.{id} opens a card without item_label",
                path.display()
            );
        }
    }
}

#[test]
fn selects_declare_a_picture_for_every_option() {
    for (path, spec) in configs() {
        for (id, field) in &spec.fields {
            if field.kind != FieldKind::Select {
                continue;
            }
            for option in field.options.iter() {
                assert!(
                    field.option_pictures.contains_key(option),
                    "{}: field.{id} option {option} has no picture",
                    path.display()
                );
            }
            for option in field.option_labels.keys() {
                assert!(
                    field.option_pictures.contains_key(option),
                    "{}: field.{id} option {option} has no picture",
                    path.display()
                );
            }
        }
    }
}

#[test]
fn every_action_picture_is_one_the_library_draws() {
    for directory in plugin_directories(&repository_root()) {
        let path = directory.join("plugin.toml");
        let Ok(content) = std::fs::read_to_string(&path) else {
            continue;
        };
        let manifest: toml::Value =
            toml::from_str(&content).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
        let Some(actions) = manifest.get("action").and_then(toml::Value::as_table) else {
            continue;
        };
        for (id, action) in actions {
            let Some(picture) = action.get("picture").and_then(toml::Value::as_str) else {
                continue;
            };
            assert!(
                is_picture_spec(picture),
                "{}: action.{id} names an unknown picture {picture}",
                path.display()
            );
        }
    }
}

#[test]
fn lookup_selects_carry_a_lookup_label() {
    for (path, spec) in configs() {
        for (id, field) in &spec.fields {
            if field.kind != FieldKind::Select || field.query.is_none() {
                continue;
            }
            assert!(
                field.lookup_label.is_some(),
                "{}: field.{id} looks up options without lookup_label",
                path.display()
            );
            assert!(
                field.lookup_picture.is_some(),
                "{}: field.{id} looks up options without lookup_picture",
                path.display()
            );
        }
    }
}

#[test]
fn nested_string_lists_carry_both_copy_keys() {
    for (path, spec) in configs() {
        for (id, field) in &spec.fields {
            for key in nested_string_keys(field) {
                let list = match field.lists.get(key) {
                    Some(list) => list,
                    None => panic!("{}: field.{id} lists.{key} is missing", path.display()),
                };
                assert!(
                    list.item_label.is_some(),
                    "{}: field.{id} lists.{key} has no item_label",
                    path.display()
                );
                assert!(
                    list.card_description.is_some(),
                    "{}: field.{id} lists.{key} has no card_description",
                    path.display()
                );
            }
        }
    }
}

#[test]
fn a_status_row_shows_only_while_it_needs_the_user() {
    let mut always_shown = Vec::new();
    for (path, spec) in configs() {
        for (id, field) in &spec.fields {
            if field.kind != FieldKind::Status {
                continue;
            }
            let hides_normal_values = field
                .hide_values
                .as_ref()
                .is_some_and(|values| !values.is_empty());
            if !hides_normal_values {
                always_shown.push(format!("{}: field.{id}", path.display()));
            }
        }
    }
    assert!(
        always_shown.is_empty(),
        "a status field lists its normal values in hide_values, so its row shows only while something needs the user: {always_shown:#?}"
    );
}

const FIRST_PAGE_ROW_BUDGET: usize = 8;

fn shows_on(platforms: Option<&Vec<String>>, os: Os) -> bool {
    platforms.is_none_or(|platforms| platforms.iter().any(|name| Os::from_name(name) == Some(os)))
}

fn section_of<'a>(spec: &'a ConfigSpec, field: &FieldSpec) -> Option<&'a SectionSpec> {
    field.section.as_deref().and_then(|id| spec.section(id))
}

fn has_a_row_on(spec: &ConfigSpec, field: &FieldSpec, os: Os) -> bool {
    let section = section_of(spec, field);
    field.hidden != Some(true)
        && shows_on(field.platforms.as_ref(), os)
        && section.is_none_or(|section| shows_on(section.platforms.as_ref(), os))
}

fn on_the_first_page(
    spec: &ConfigSpec,
    id: &str,
    field: &FieldSpec,
    device_kind: Option<&str>,
) -> bool {
    let section = section_of(spec, field);
    let elsewhere = section.is_some_and(|section| {
        section.page.is_some()
            || section.dev_only
            || section
                .device_kind
                .as_deref()
                .is_some_and(|kind| Some(kind) != device_kind)
    });
    let in_a_card = spec
        .fields
        .values()
        .any(|other| other.item_card_field.as_deref() == Some(id));
    let quiet = field.detached == Some(true)
        || field.hide_when_empty == Some(true)
        || (field.kind == FieldKind::Status && field.hide_values.is_some());
    !elsewhere && !in_a_card && !quiet
}

fn most_rows_at_once(fields: &[&FieldSpec]) -> usize {
    let always = fields
        .iter()
        .filter(|field| field.show_when.is_none())
        .count();
    let mut branches: Vec<(&str, &FieldDefault, usize)> = Vec::new();
    for condition in fields.iter().filter_map(|field| field.show_when.as_ref()) {
        let branch = branches.iter_mut().find(|(controller, value, _)| {
            *controller == condition.field && **value == condition.equals
        });
        match branch {
            Some((_, _, rows)) => *rows += 1,
            None => branches.push((&condition.field, &condition.equals, 1)),
        }
    }
    let mut widest: BTreeMap<&str, usize> = BTreeMap::new();
    for (controller, _, rows) in branches {
        let best = widest.entry(controller).or_default();
        *best = (*best).max(rows);
    }
    always + widest.values().sum::<usize>()
}

fn crowded_first_pages(spec: &ConfigSpec) -> Vec<String> {
    let device_kinds = match &spec.devices {
        Some(devices) => devices
            .kinds
            .keys()
            .map(|kind| Some(kind.as_str()))
            .collect(),
        None => vec![None],
    };
    let mut crowded = Vec::new();
    for os in Os::ALL {
        for device_kind in &device_kinds {
            let fields = spec
                .fields
                .iter()
                .filter(|(id, field)| {
                    has_a_row_on(spec, field, os)
                        && on_the_first_page(spec, id, field, *device_kind)
                })
                .map(|(_, field)| field)
                .collect::<Vec<_>>();
            let rows = most_rows_at_once(&fields);
            if rows > FIRST_PAGE_ROW_BUDGET {
                crowded.push(format!("{rows} rows on {os}"));
            }
        }
    }
    crowded
}

fn switches_that_hide_rows(spec: &ConfigSpec) -> Vec<String> {
    let switches: BTreeSet<&str> = spec
        .fields
        .values()
        .filter_map(|field| field.show_when.as_ref())
        .filter(|condition| matches!(condition.equals, FieldDefault::Boolean(_)))
        .map(|condition| condition.field.as_str())
        .collect();
    switches.into_iter().map(str::to_owned).collect()
}

#[test]
fn every_first_page_stays_within_its_row_budget() {
    for (path, spec) in configs() {
        let crowded = crowded_first_pages(&spec);
        assert!(
            crowded.is_empty(),
            "{}: the first page holds {crowded:?}, more than {FIRST_PAGE_ROW_BUDGET}; move a group onto a page",
            path.display()
        );
    }
}

#[test]
fn a_switch_opens_its_options_as_a_page() {
    for (path, spec) in configs() {
        let switches = switches_that_hide_rows(&spec);
        assert!(
            switches.is_empty(),
            "{}: {switches:?} show or hide rows beside them; give those rows a section with page = the switch",
            path.display()
        );
    }
}

#[test]
fn one_option_beside_its_switch_is_refused_whichever_way_it_hides() {
    for shown_when in [true, false] {
        let spec = parse_spec_str(&format!(
            r#"
schema_version = 1

[field.keep]
type = "boolean"
default = true

[field.seconds]
type = "number"
default = 30

[field.seconds.show_when]
field = "keep"
equals = {shown_when}
"#
        ))
        .unwrap();
        assert_eq!(switches_that_hide_rows(&spec), ["keep"], "{shown_when}");
    }
}

#[test]
fn both_density_rules_refuse_the_flat_shake_to_grow_contract() {
    let spec = parse_spec_str(include_str!("fixtures/flat-shake-to-grow.toml")).unwrap();
    assert_eq!(switches_that_hide_rows(&spec), ["enabled"]);
    assert_eq!(
        crowded_first_pages(&spec),
        Os::ALL.map(|os| format!("13 rows on {os}"))
    );
}

#[test]
fn every_page_is_opened_by_a_row_wherever_its_settings_show() {
    for (path, spec) in configs() {
        for os in Os::ALL {
            for (id, section) in &spec.sections {
                let Some(page) = section.page.as_deref() else {
                    continue;
                };
                let filled = spec.fields.values().any(|field| {
                    field.section.as_deref() == Some(id.as_str()) && has_a_row_on(&spec, field, os)
                });
                let opened = spec
                    .field(page)
                    .is_some_and(|field| has_a_row_on(&spec, field, os));
                assert!(
                    !filled || opened,
                    "{}: no row opens section {id} on {os}",
                    path.display()
                );
            }
            for (id, field) in &spec.fields {
                if field.kind != FieldKind::Page || !has_a_row_on(&spec, field, os) {
                    continue;
                }
                let holds_rows = spec.fields.values().any(|other| {
                    has_a_row_on(&spec, other, os)
                        && section_of(&spec, other)
                            .is_some_and(|section| section.page.as_deref() == Some(id.as_str()))
                });
                assert!(
                    holds_rows,
                    "{}: page row {id} opens nothing on {os}",
                    path.display()
                );
            }
        }
    }
}
