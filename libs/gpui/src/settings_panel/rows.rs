use qol_config::contract::{
    interpolate_row_template, resolve_row_actions, FieldDefault, FieldKind, ListLeadSpec,
    ResolvedRowAction, RowActionSpec, RowControlKind, RowControlSpec, RowSliderSpec, RowToggleSpec,
};
use qol_config::normalized::{ResolvedConfig, ResolvedField, ResolvedSection, ResolvedShowWhen};
use qol_config::object_array::item_schema;
use qol_config::placement::Spot;
use qol_runtime::no;

use super::display_layout::{DisplayLayoutBindings, DisplayLayoutState};
use super::object_array_row::ObjectArrayState;
use crate::gamepad::GamepadMonitor;
use crate::scroll_list::ScrollList;
use crate::search_mark::MarkState;
use crate::status_indicator::StatusTone;

pub(super) const LIST_MAX_VISIBLE: usize = 5;
pub(super) const ITEM_ROW_DANGER: &str = "item_danger";
pub(super) const ITEM_ROW_MEMBER: &str = "item_member";
const ITEM_CONTROL_ID: &str = "control:";

#[derive(Debug, Clone, PartialEq)]
pub(super) struct ListItem {
    pub(super) id: String,
    pub(super) label: String,
    pub(super) subtitle: Option<String>,
    pub(super) accent: Option<StatusTone>,
    pub(super) badge: Option<String>,
    pub(super) badge_tone: Option<StatusTone>,
    pub(super) data: serde_json::Value,
    pub(super) pending: bool,
    pub(super) error: Option<String>,
}

impl ListItem {
    pub(super) fn effective_badge_tone(&self) -> StatusTone {
        self.badge_tone.or(self.accent).unwrap_or(StatusTone::Muted)
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) struct SliderHold {
    pub(super) value: f64,
    pub(super) dispatched: Option<f64>,
    pub(super) until: std::time::Instant,
}

#[derive(Debug)]
pub(super) struct ListSlider {
    pub(super) spec: RowSliderSpec,
    pub(super) values: std::collections::HashMap<String, SliderHold>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct FinderEmpty {
    pub(super) title: String,
    pub(super) detail: Option<String>,
}

/// A list that leads with one action row, such as a search, above its items.
#[derive(Debug)]
pub(super) struct ListFinder {
    pub(super) lead: ListLeadSpec,
    pub(super) items_label: String,
    pub(super) data: serde_json::Value,
    pub(super) summary: Option<String>,
    pub(super) tone: Option<StatusTone>,
    pub(super) empty: Option<FinderEmpty>,
    pub(super) pending: bool,
    pub(super) error: Option<String>,
}

impl ListFinder {
    fn new(lead: ListLeadSpec, items_label: String) -> Self {
        Self {
            lead,
            items_label,
            data: serde_json::Value::Null,
            summary: None,
            tone: None,
            empty: None,
            pending: false,
            error: None,
        }
    }

    fn apply(&mut self, value: &serde_json::Value) {
        self.data = value
            .get("lead")
            .cloned()
            .unwrap_or(serde_json::Value::Null);
        self.summary = payload_text(value.get("summary"));
        self.tone = list_item_tone(value, "tone");
        self.empty = value.get("empty").and_then(|empty| {
            Some(FinderEmpty {
                title: payload_text(empty.get("title"))?,
                detail: payload_text(empty.get("detail")),
            })
        });
        self.error = None;
    }

    pub(super) fn state(&self) -> MarkState {
        match self.data.get("state").and_then(serde_json::Value::as_str) {
            Some("active") => MarkState::Live,
            Some("off") => MarkState::Off,
            _ => MarkState::Rest,
        }
    }

    pub(super) fn label(&self) -> String {
        let template = self.lead.row_label.as_deref().unwrap_or(&self.lead.label);
        let label = interpolate_row_template(template, &self.data);
        if label.is_empty() {
            self.lead.label.clone()
        } else {
            label
        }
    }

    pub(super) fn subtitle(&self) -> Option<String> {
        if let Some(error) = &self.error {
            return Some(error.clone());
        }
        let template = self.lead.row_subtitle.as_deref()?;
        Some(interpolate_row_template(template, &self.data)).filter(|text| !text.is_empty())
    }

    pub(super) fn description(&self) -> Option<String> {
        let template = self.lead.description.as_deref()?;
        Some(interpolate_row_template(template, &self.data)).filter(|text| !text.is_empty())
    }

    pub(super) fn actions(&self) -> Vec<ResolvedRowAction> {
        resolve_row_actions(None, &self.lead.actions, &self.data)
    }
}

fn payload_text(value: Option<&serde_json::Value>) -> Option<String> {
    value
        .and_then(serde_json::Value::as_str)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct MemberStore {
    pub(super) config_key: String,
    pub(super) values: Vec<String>,
}

#[derive(Debug, Default)]
pub(super) struct ListActions {
    pub(super) primary: Option<RowActionSpec>,
    pub(super) additional: Vec<RowActionSpec>,
    pub(super) members: std::collections::BTreeMap<String, MemberStore>,
    pub(super) inline: bool,
    pub(super) hide_when_empty: bool,
    pub(super) row_toggle: Option<RowToggleSpec>,
    pub(super) controls: Vec<RowControlSpec>,
    pub(super) swatch: Option<String>,
    pub(super) picture: Option<String>,
    pub(super) detached: bool,
    pub(super) answered: bool,
}

#[derive(Debug)]
pub(super) struct PageStatus {
    pub(super) query: String,
    pub(super) value_from: Option<String>,
    pub(super) label_map: std::collections::BTreeMap<String, String>,
    pub(super) tone_map: std::collections::BTreeMap<String, String>,
    pub(super) label: Option<String>,
    pub(super) tone: StatusTone,
    pub(super) error: Option<String>,
}

#[derive(Debug)]
pub(super) struct PageSwitch {
    pub(super) action: String,
    pub(super) active_action: Option<String>,
    pub(super) active_query: String,
    pub(super) active_value_from: Option<String>,
    pub(super) active: bool,
    pub(super) pending: bool,
    pub(super) error: Option<String>,
}

#[derive(Debug)]
pub(super) struct OptionQuery {
    name: String,
    seeded: Vec<SelectOption>,
    picture: Option<String>,
}

impl OptionQuery {
    fn options(&self, fetched: &[SelectOption], current: &[String]) -> Vec<SelectOption> {
        self.pictured(merge_options(&self.seeded, fetched, current))
    }

    fn pictured(&self, mut options: Vec<SelectOption>) -> Vec<SelectOption> {
        for option in &mut options {
            if option.picture.is_none() {
                option.picture = self.picture.clone();
            }
        }
        options
    }
}

#[derive(Debug)]
pub(super) struct LiveQuery {
    pub(super) query: String,
    pub(super) value_from: Option<String>,
}

/// The live level a `slider` lights inside its range fill, 0.0 to 1.0.
#[derive(Debug)]
pub(super) struct NumberLevel {
    pub(super) source: LiveQuery,
    pub(super) value: f32,
}

#[derive(Debug)]
pub(super) struct SelectLive {
    pub(super) source: LiveQuery,
    pub(super) saved: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct SelectOption {
    pub(super) value: String,
    pub(super) label: String,
    pub(super) accent: Option<u32>,
    pub(super) picture: Option<String>,
}

impl SelectOption {
    pub(super) fn plain(value: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            label: label.into(),
            accent: None,
            picture: None,
        }
    }
}

#[derive(Debug)]
pub(super) enum RowControl {
    Page,
    Subpage {
        status: Option<Box<PageStatus>>,
        switch: Option<Box<PageSwitch>>,
    },
    Toggle(bool),
    PageToggle(bool),
    Select {
        options: Vec<SelectOption>,
        index: usize,
        dynamic: Option<OptionQuery>,
        live: Option<SelectLive>,
    },
    MultiSelect {
        options: Vec<SelectOption>,
        selected: Vec<bool>,
        dynamic: Option<OptionQuery>,
    },
    Number {
        value: f64,
        min: Option<f64>,
        max: Option<f64>,
        step: Option<f64>,
        live: Option<LiveQuery>,
        level: Option<NumberLevel>,
        unit: Option<String>,
    },
    Text(String),
    TextList(Vec<String>),
    Color(String),
    Placement(Spot),
    Action {
        action: String,
        active_action: Option<String>,
        active_label: Option<String>,
        active_query: Option<String>,
        active_value_from: Option<String>,
        state_labels: std::collections::BTreeMap<String, String>,
        active: bool,
        pending: bool,
        error: Option<String>,
    },
    Status {
        query: String,
        value_from: Option<String>,
        label_map: std::collections::BTreeMap<String, String>,
        tone_map: std::collections::BTreeMap<String, String>,
        hide_values: std::collections::BTreeSet<String>,
        label: Option<String>,
        tone: StatusTone,
        hidden: bool,
        error: Option<String>,
    },
    QrCode {
        query: String,
        value_from: Option<String>,
        url: Option<String>,
        modules: Vec<bool>,
        error: Option<String>,
    },
    List {
        query: String,
        filter: String,
        active_query: Option<String>,
        active_value_from: Option<String>,
        active_label: Option<String>,
        active: bool,
        row_label: String,
        row_subtitle: Option<String>,
        actions: Box<ListActions>,
        item_card: Option<String>,
        empty_message: Option<String>,
        slider: Option<Box<ListSlider>>,
        items: Vec<ListItem>,
        list: ScrollList,
        error: Option<String>,
        finder: Option<Box<ListFinder>>,
    },
    Gamepad {
        query: String,
        monitor: GamepadMonitor,
    },
    DisplayLayout(Box<DisplayLayoutState>),
    ObjectArray(ObjectArrayState),
    Unsupported {
        kind: FieldKind,
        reason: String,
    },
}

/// Whether a row whose value comes from a runtime query has heard back yet.
/// Without this a wedged plugin daemon is indistinguishable from a healthy one
/// showing its defaults, which is the silent failure the mission forbids.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) enum RowQueryState {
    /// The row has no runtime query, or its source is not the one being polled.
    #[default]
    Idle,
    /// The polled source has not answered yet, so the row's contract default
    /// is not its value. `qol_gpui::Busy` holds the spinner back until the
    /// wait is actually slow.
    Loading,
    /// The last sample succeeded.
    Ready,
    /// The last sample failed or exceeded its budget.
    Unavailable(String),
    /// The last sample succeeded but answered null for this row's value: what
    /// the row controls does not exist, such as a sound output when none is
    /// connected.
    Absent,
}

pub(super) struct Row {
    pub(super) id: String,
    pub(super) section_id: Option<String>,
    pub(super) section_label: Option<String>,
    pub(super) label: String,
    pub(super) description: Option<String>,
    pub(super) placeholder: Option<String>,
    pub(super) variant: Option<String>,
    pub(super) config_key: String,
    pub(super) default: FieldDefault,
    pub(super) stream: Option<String>,
    pub(super) action: Option<String>,
    pub(super) visibility: Option<RowVisibility>,
    pub(super) control: RowControl,
    pub(super) source: usize,
}

#[derive(Debug)]
pub(super) struct RowVisibility {
    show_when: ResolvedShowWhen,
    initial_value: FieldDefault,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct RowSection {
    pub(super) label: String,
    pub(super) description: Option<String>,
    pub(super) rows: Vec<usize>,
    pub(super) source: usize,
    pub(super) device_kind: Option<String>,
    pub(super) page: Option<String>,
}

pub(super) fn page_row(plugin_id: &str, heading: &str, source: usize) -> Row {
    Row {
        id: format!("page:{plugin_id}"),
        section_id: None,
        section_label: None,
        label: heading.to_string(),
        description: None,
        placeholder: None,
        variant: None,
        config_key: String::new(),
        default: FieldDefault::Boolean(false),
        stream: None,
        action: None,
        visibility: None,
        control: RowControl::Page,
        source,
    }
}

pub(super) fn rows_from_resolved(config: &ResolvedConfig, source: usize) -> Vec<Row> {
    let config = &config.for_this_platform();
    let field_values = resolved_field_values(config);
    let stores = hidden_member_stores(config);
    let context = RowContext {
        field_values: &field_values,
        stores: &stores,
        page_links: filled_page_links(config),
    };
    let mut rows = Vec::new();
    for section in leads(&config.sections) {
        push_section_rows(&mut rows, section, &context, source);
    }
    for field in &config.fields {
        push_row(&mut rows, None, None, field, &context, source);
    }
    for section in followers(&config.sections) {
        push_section_rows(&mut rows, section, &context, source);
    }
    rows
}

pub const LEAD_SECTION_ID: &str = "host_default";

fn leads(sections: &[ResolvedSection]) -> impl Iterator<Item = &ResolvedSection> {
    sections
        .iter()
        .filter(|section| section.id == LEAD_SECTION_ID)
}

fn followers(sections: &[ResolvedSection]) -> impl Iterator<Item = &ResolvedSection> {
    sections
        .iter()
        .filter(|section| section.id != LEAD_SECTION_ID)
}

pub(super) fn sections_from_resolved(
    config: &ResolvedConfig,
    rows: &[Row],
    source: usize,
) -> Vec<RowSection> {
    let nested = item_card_row_ids(rows);
    let section_of = |section: &ResolvedSection| {
        let section_rows = rows
            .iter()
            .enumerate()
            .filter(|(_, row)| {
                row.section_id.as_deref() == Some(section.id.as_str())
                    && !nested.contains(row.id.as_str())
            })
            .map(|(index, _)| index)
            .collect::<Vec<_>>();
        if section_rows.is_empty() {
            return None;
        }
        Some(RowSection {
            label: section.label.clone(),
            description: section.description.clone(),
            rows: section_rows,
            source,
            device_kind: section.device_kind.clone(),
            page: section.page.clone(),
        })
    };
    let root_rows = rows
        .iter()
        .enumerate()
        .filter(|(_, row)| row.section_id.is_none() && !nested.contains(row.id.as_str()))
        .map(|(index, _)| index)
        .collect::<Vec<_>>();
    let root = (!root_rows.is_empty()).then(|| RowSection {
        label: "General".into(),
        description: config.description.clone(),
        rows: root_rows,
        source,
        device_kind: None,
        page: None,
    });
    leads(&config.sections)
        .filter_map(section_of)
        .chain(root)
        .chain(followers(&config.sections).filter_map(section_of))
        .collect()
}

/// Rows a list shows inside each item's card instead of on the page. They stay
/// in the root so their queries keep polling and the card can copy them.
fn item_card_row_ids(rows: &[Row]) -> std::collections::BTreeSet<&str> {
    rows.iter()
        .filter_map(|row| match &row.control {
            RowControl::List { item_card, .. } => item_card.as_deref(),
            _ => None,
        })
        .collect()
}

fn resolved_field_values(
    config: &ResolvedConfig,
) -> std::collections::BTreeMap<String, FieldDefault> {
    config
        .fields
        .iter()
        .chain(config.sections.iter().flat_map(|section| &section.fields))
        .map(|field| (field.id.clone(), field.value.clone()))
        .collect()
}

fn hidden_member_stores(
    config: &ResolvedConfig,
) -> std::collections::BTreeMap<String, MemberStore> {
    config
        .fields
        .iter()
        .chain(config.sections.iter().flat_map(|section| &section.fields))
        .filter(|field| field.hidden && field.kind == FieldKind::StringArray)
        .filter_map(|field| match &field.value {
            FieldDefault::StringArray(values) => Some((
                field.id.clone(),
                MemberStore {
                    config_key: field.config_key.clone(),
                    values: values.clone(),
                },
            )),
            _ => None,
        })
        .collect()
}

struct RowContext<'a> {
    field_values: &'a std::collections::BTreeMap<String, FieldDefault>,
    stores: &'a std::collections::BTreeMap<String, MemberStore>,
    page_links: std::collections::BTreeSet<&'a str>,
}

fn filled_page_links(config: &ResolvedConfig) -> std::collections::BTreeSet<&str> {
    config
        .sections
        .iter()
        .filter(|section| section.fields.iter().any(|field| !field.hidden))
        .filter_map(|section| section.page.as_deref())
        .collect()
}

fn push_section_rows(
    rows: &mut Vec<Row>,
    section: &ResolvedSection,
    context: &RowContext,
    source: usize,
) {
    let mut label = Some(section.label.clone());
    for field in &section.fields {
        let before = rows.len();
        push_row(
            rows,
            Some(section.id.clone()),
            label.clone(),
            field,
            context,
            source,
        );
        if rows.len() > before {
            label = None;
        }
    }
}

fn push_row(
    rows: &mut Vec<Row>,
    section_id: Option<String>,
    section_label: Option<String>,
    field: &ResolvedField,
    context: &RowContext,
    source: usize,
) {
    if field.hidden {
        return;
    }
    let control = control_for(field, context);
    let visibility = field.show_when.clone().and_then(|show_when| {
        context
            .field_values
            .get(&show_when.field)
            .cloned()
            .map(|initial_value| RowVisibility {
                show_when,
                initial_value,
            })
    });
    rows.push(Row {
        id: field.id.clone(),
        section_id,
        section_label,
        label: field.label.clone(),
        description: field.description.clone(),
        placeholder: field.placeholder.clone(),
        variant: field.variant.clone(),
        config_key: field.config_key.clone(),
        default: field.default.clone(),
        stream: field.stream.clone(),
        action: field.action.clone(),
        visibility,
        control,
        source,
    });
}

pub(super) fn row_streams(rows: &[Row], index: usize) -> bool {
    rows.get(index)
        .and_then(|row| row.stream.as_deref())
        .is_some_and(|stream| !stream.is_empty())
}

pub(super) fn row_action(rows: &[Row], index: usize) -> Option<String> {
    rows.get(index)
        .and_then(|row| row.action.as_deref())
        .map(str::to_string)
}

pub(super) fn stream_gated(rows: &[Row]) -> bool {
    rows.iter().any(|row| match &row.control {
        RowControl::Status { tone, error, .. } => *tone == StatusTone::Danger || error.is_some(),
        _ => false,
    })
}

pub(super) fn row_is_visible(rows: &[Row], index: usize) -> bool {
    match rows.get(index).map(|row| &row.control) {
        Some(RowControl::Status { hidden: true, .. }) => return false,
        Some(RowControl::List { actions, .. }) if actions.detached => return false,
        Some(RowControl::List { actions, items, .. })
            if actions.hide_when_empty && actions.answered && items.is_empty() =>
        {
            return false;
        }
        _ => {}
    }
    let Some(visibility) = rows.get(index).and_then(|row| row.visibility.as_ref()) else {
        return true;
    };
    let current = rows
        .iter()
        .find(|row| row.id == visibility.show_when.field)
        .and_then(|row| row_value(&row.control))
        .unwrap_or_else(|| visibility.initial_value.clone());
    current == visibility.show_when.equals
}

#[cfg(test)]
pub(super) fn visible_row_indices(rows: &[Row]) -> Vec<usize> {
    (0..rows.len())
        .filter(|index| row_is_visible(rows, *index))
        .collect()
}

fn control_for(field: &ResolvedField, context: &RowContext) -> RowControl {
    let stores = context.stores;
    match field.kind {
        FieldKind::Page => RowControl::Subpage {
            status: field.query.as_ref().map(|query| {
                Box::new(PageStatus {
                    query: query.clone(),
                    value_from: field.value_from.clone(),
                    label_map: field
                        .label_map
                        .clone()
                        .unwrap_or_default()
                        .into_iter()
                        .collect(),
                    tone_map: field
                        .tone_map
                        .clone()
                        .unwrap_or_default()
                        .into_iter()
                        .collect(),
                    label: None,
                    tone: StatusTone::Muted,
                    error: None,
                })
            }),
            switch: field.action.clone().zip(field.active_query.clone()).map(
                |(action, active_query)| {
                    Box::new(PageSwitch {
                        action,
                        active_action: field.active_action.clone(),
                        active_query,
                        active_value_from: field.active_value_from.clone(),
                        active: false,
                        pending: false,
                        error: None,
                    })
                },
            ),
        },
        FieldKind::Boolean => match field.value {
            FieldDefault::Boolean(value) if context.page_links.contains(field.id.as_str()) => {
                RowControl::PageToggle(value)
            }
            FieldDefault::Boolean(value) => RowControl::Toggle(value),
            _ => unsupported_mismatch(field),
        },
        FieldKind::Select => {
            let current = match &field.value {
                FieldDefault::String(value) => value.clone(),
                _ => return unsupported_mismatch(field),
            };
            let (options, dynamic) = field_options(field, std::slice::from_ref(&current));
            let live = live_query(field).map(|source| SelectLive {
                source,
                saved: current.clone(),
            });
            let index = options
                .iter()
                .position(|option| option.value == current)
                .unwrap_or(0);
            RowControl::Select {
                options,
                index,
                dynamic,
                live,
            }
        }
        FieldKind::Number => match field.value {
            FieldDefault::Number(value) => RowControl::Number {
                value,
                min: field.number.min,
                max: field.number.max,
                step: field.number.step,
                live: live_query(field),
                level: number_level(field),
                unit: field.unit.clone(),
            },
            _ => unsupported_mismatch(field),
        },
        FieldKind::String => match &field.value {
            FieldDefault::String(value) => RowControl::Text(value.clone()),
            _ => unsupported_mismatch(field),
        },
        FieldKind::StringArray => match &field.value {
            FieldDefault::StringArray(values) => {
                if field.options.is_empty() && field.query.is_none() {
                    RowControl::TextList(values.clone())
                } else {
                    let (options, dynamic) = field_options(field, values);
                    RowControl::MultiSelect {
                        selected: options
                            .iter()
                            .map(|option| values.contains(&option.value))
                            .collect(),
                        options,
                        dynamic,
                    }
                }
            }
            _ => unsupported_mismatch(field),
        },
        FieldKind::Color => match &field.value {
            FieldDefault::String(value) => RowControl::Color(value.clone()),
            _ => unsupported_mismatch(field),
        },
        FieldKind::Placement => match &field.value {
            FieldDefault::String(value) => RowControl::Placement(
                Spot::parse(value)
                    .or_else(|| match &field.default {
                        FieldDefault::String(default) => Spot::parse(default),
                        _ => None,
                    })
                    .unwrap_or(Spot::TOP_RIGHT),
            ),
            _ => unsupported_mismatch(field),
        },
        FieldKind::Action => match field.action.as_deref() {
            Some(action) => RowControl::Action {
                action: action.to_string(),
                active_action: field.active_action.clone(),
                active_label: field.active_label.clone(),
                active_query: field.active_query.clone(),
                active_value_from: field.active_value_from.clone(),
                state_labels: field
                    .label_map
                    .clone()
                    .unwrap_or_default()
                    .into_iter()
                    .collect(),
                active: false,
                pending: false,
                error: None,
            },
            None => RowControl::Unsupported {
                kind: FieldKind::Action,
                reason: "action field declares no action".into(),
            },
        },
        FieldKind::Status => match field.query.as_deref() {
            Some(query) => RowControl::Status {
                query: query.to_string(),
                value_from: field.value_from.clone(),
                label_map: field
                    .label_map
                    .clone()
                    .unwrap_or_default()
                    .into_iter()
                    .collect(),
                tone_map: field
                    .tone_map
                    .clone()
                    .unwrap_or_default()
                    .into_iter()
                    .collect(),
                hide_values: field
                    .hide_values
                    .clone()
                    .unwrap_or_default()
                    .into_iter()
                    .collect(),
                label: None,
                tone: StatusTone::Muted,
                hidden: field
                    .hide_values
                    .as_ref()
                    .is_some_and(|values| !values.is_empty()),
                error: None,
            },
            None => RowControl::Unsupported {
                kind: FieldKind::Status,
                reason: "status field declares no query".into(),
            },
        },
        FieldKind::List => match field.query.as_deref() {
            Some(query) => RowControl::List {
                query: query.to_string(),
                filter: String::new(),
                active_query: field.active_query.clone(),
                active_value_from: field.active_value_from.clone(),
                active_label: field.active_label.clone(),
                active: false,
                row_label: field.row_label.clone().unwrap_or_else(|| "{name}".into()),
                row_subtitle: field.row_subtitle.clone(),
                actions: Box::new(ListActions {
                    primary: field.row_action.clone(),
                    additional: field.row_actions.clone(),
                    members: field
                        .row_action
                        .iter()
                        .chain(&field.row_actions)
                        .filter_map(|action| action.member_of.as_ref())
                        .filter_map(|id| stores.get(id).map(|store| (id.clone(), store.clone())))
                        .collect(),
                    inline: field.inline,
                    hide_when_empty: field.hide_when_empty,
                    row_toggle: field.row_toggle.clone(),
                    controls: field.row_controls.clone(),
                    swatch: field.row_swatch.clone(),
                    picture: field.lookup_picture.clone(),
                    detached: field.detached,
                    answered: false,
                }),
                item_card: field.item_card_field.clone(),
                empty_message: field.empty_message.clone(),
                slider: field.row_slider.clone().map(|spec| {
                    Box::new(ListSlider {
                        spec,
                        values: std::collections::HashMap::new(),
                    })
                }),
                items: Vec::new(),
                list: ScrollList::new(LIST_MAX_VISIBLE),
                error: None,
                finder: field.lead.clone().map(|lead| {
                    let items_label = field
                        .items_label
                        .clone()
                        .unwrap_or_else(|| field.label.clone());
                    Box::new(ListFinder::new(lead, items_label))
                }),
            },
            None => RowControl::Unsupported {
                kind: FieldKind::List,
                reason: "list field declares no query".into(),
            },
        },
        FieldKind::Gamepad => match field.query.as_deref() {
            Some(query) => RowControl::Gamepad {
                query: query.to_string(),
                monitor: GamepadMonitor::default(),
            },
            None => RowControl::Unsupported {
                kind: FieldKind::Gamepad,
                reason: "gamepad field declares no query".into(),
            },
        },
        FieldKind::DisplayLayout => match field.query.as_deref() {
            Some(query) => RowControl::DisplayLayout(Box::new(DisplayLayoutState::new(
                DisplayLayoutBindings::new(
                    query,
                    field.active_query.clone(),
                    field.action.clone().unwrap_or_default(),
                    field.active_action.clone(),
                    field.row_slider.clone(),
                ),
            ))),
            None => RowControl::Unsupported {
                kind: FieldKind::DisplayLayout,
                reason: "display_layout field declares no query".into(),
            },
        },
        FieldKind::ObjectArray => match &field.value {
            FieldDefault::ObjectArray(items) => RowControl::ObjectArray(ObjectArrayState::list(
                item_schema(field.item.as_ref(), items),
                items.clone(),
            )),
            _ => unsupported_mismatch(field),
        },
        FieldKind::ObjectMap => match &field.value {
            FieldDefault::ObjectMap(entries) => RowControl::ObjectArray(ObjectArrayState::map(
                field.key_label.clone().unwrap_or_else(|| "Key".into()),
                entry_field_schema(field, entries),
                entries
                    .iter()
                    .map(|(key, fields)| (key.clone(), fields.clone()))
                    .collect(),
            )),
            _ => unsupported_mismatch(field),
        },
        FieldKind::QrCode => RowControl::QrCode {
            query: field.query.clone().unwrap_or_default(),
            value_from: field.value_from.clone(),
            url: None,
            modules: Vec::new(),
            error: None,
        },
    }
}

fn unsupported_mismatch(field: &ResolvedField) -> RowControl {
    RowControl::Unsupported {
        kind: field.kind,
        reason: format!(
            "{} field holds {}",
            field.kind.name(),
            shape_with_article(&field.value)
        ),
    }
}

fn shape_with_article(value: &FieldDefault) -> String {
    match stored_shape(value) {
        shape @ ("object_array" | "object_map") => format!("an {shape}"),
        shape => format!("a {shape}"),
    }
}

fn stored_shape(value: &FieldDefault) -> &'static str {
    match value {
        FieldDefault::Boolean(_) => "boolean",
        FieldDefault::String(_) => "string",
        FieldDefault::Number(_) => "number",
        FieldDefault::StringArray(_) => "string_array",
        FieldDefault::ObjectArray(_) => "object_array",
        FieldDefault::ObjectMap(_) => "object_map",
    }
}

fn entry_field_schema(
    field: &ResolvedField,
    entries: &qol_config::contract::IndexMap<
        String,
        qol_config::contract::IndexMap<String, FieldDefault>,
    >,
) -> Vec<qol_config::object_array::ItemField> {
    if field.entry_fields.is_empty() {
        return item_schema(None, &entries.values().cloned().collect::<Vec<_>>());
    }
    item_schema(
        Some(&qol_config::normalized::ResolvedItemSpec {
            fields: field.entry_fields.clone(),
        }),
        &[],
    )
}

fn live_query(field: &ResolvedField) -> Option<LiveQuery> {
    field.active_query.as_ref().map(|query| LiveQuery {
        query: query.clone(),
        value_from: field.active_value_from.clone(),
    })
}

fn number_level(field: &ResolvedField) -> Option<NumberLevel> {
    field.level_query.as_ref().map(|query| NumberLevel {
        source: LiveQuery {
            query: query.clone(),
            value_from: field.level_value_from.clone(),
        },
        value: 0.0,
    })
}

/// The level queries a page polls on its own fast cadence. They stay out of
/// `runtime_query_names`, so the contract-cadence poller never asks them.
pub(super) fn level_query_names<'a>(rows: impl IntoIterator<Item = &'a Row>) -> Vec<String> {
    rows.into_iter()
        .filter_map(|row| match &row.control {
            RowControl::Number {
                level: Some(level), ..
            } => Some(level.source.query.clone()),
            _ => None,
        })
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// A level answer is a fraction: clamped to 0.0..=1.0, and 0 when the key is
/// missing, null, not a number, or the query failed.
pub(super) fn parse_level(
    answer: &Result<serde_json::Value, String>,
    value_from: Option<&str>,
) -> f32 {
    answer
        .as_ref()
        .ok()
        .and_then(|answer| query_value(answer, value_from))
        .and_then(serde_json::Value::as_f64)
        .filter(|level| level.is_finite())
        .map_or(0.0, |level| level.clamp(0.0, 1.0) as f32)
}

pub(super) fn apply_level_query(
    rows: &mut [Row],
    source: usize,
    query: &str,
    result: &Result<serde_json::Value, String>,
) -> bool {
    let mut changed = false;
    for row in rows.iter_mut().filter(|row| row.source == source) {
        let RowControl::Number {
            level: Some(level), ..
        } = &mut row.control
        else {
            continue;
        };
        if level.source.query != query {
            continue;
        }
        let next = parse_level(result, level.source.value_from.as_deref());
        if next != level.value {
            level.value = next;
            changed = true;
        }
    }
    changed
}

fn field_options(
    field: &ResolvedField,
    current: &[String],
) -> (Vec<SelectOption>, Option<OptionQuery>) {
    let seeded = seeded_options(field);
    let Some(name) = field.query.clone() else {
        return (merge_options(&seeded, &[], current), None);
    };
    let query = OptionQuery {
        name,
        seeded,
        picture: field.lookup_picture.clone(),
    };
    (query.options(&[], current), Some(query))
}

fn seeded_options(field: &ResolvedField) -> Vec<SelectOption> {
    let mut seeded = field
        .options
        .iter()
        .map(|option| {
            let label = field
                .option_labels
                .get(option)
                .cloned()
                .unwrap_or_else(|| option.clone());
            let mut seeded_option = SelectOption::plain(option, label);
            seeded_option.picture = field.option_pictures.get(option).cloned();
            seeded_option
        })
        .collect::<Vec<_>>();
    if field.query.is_some() {
        for (option, label) in &field.option_labels {
            if !seeded.iter().any(|candidate| &candidate.value == option) {
                let mut extra = SelectOption::plain(option, label);
                extra.picture = field.option_pictures.get(option).cloned();
                seeded.push(extra);
            }
        }
    }
    seeded
}

fn merge_options(
    seeded: &[SelectOption],
    dynamic: &[SelectOption],
    current: &[String],
) -> Vec<SelectOption> {
    let mut merged = seeded.to_vec();
    for option in dynamic {
        if let Some(seeded) = merged
            .iter_mut()
            .find(|candidate| candidate.value == option.value)
        {
            seeded.accent = option.accent;
            if option.picture.is_some() {
                seeded.picture = option.picture.clone();
            }
            continue;
        }
        merged.push(option.clone());
    }
    for value in current.iter().rev() {
        if !merged.iter().any(|option| &option.value == value) {
            merged.insert(0, SelectOption::plain(value, value));
        }
    }
    merged
}

pub(super) fn merged_config<'a>(
    base: &serde_json::Value,
    rows: impl IntoIterator<Item = &'a Row>,
) -> serde_json::Value {
    let mut config = if base.is_object() {
        base.clone()
    } else {
        serde_json::json!({})
    };
    for row in rows {
        match &row.control {
            RowControl::Unsupported { kind, .. } if kind.has_stored_value() => {
                set_config_value(
                    &mut config,
                    &row.config_key,
                    qol_config::field_default_to_json(&row.default),
                );
            }
            RowControl::Unsupported { .. } => {}
            control => {
                if let Some(value) = row_value_json(control) {
                    set_config_value(&mut config, &row.config_key, value);
                }
            }
        }
        if let RowControl::List { actions, .. } = &row.control {
            for store in actions.members.values() {
                set_config_value(
                    &mut config,
                    &store.config_key,
                    serde_json::json!(store.values),
                );
            }
        }
    }
    config
}

pub(super) fn row_value_json(control: &RowControl) -> Option<serde_json::Value> {
    match control {
        RowControl::Page | RowControl::Subpage { .. } => None,
        RowControl::Toggle(value) | RowControl::PageToggle(value) => Some(serde_json::json!(value)),
        RowControl::Select {
            options,
            index,
            live,
            ..
        } => Some(serde_json::json!(live
            .as_ref()
            .map_or(options[*index].value.as_str(), |live| live
                .saved
                .as_str()))),
        RowControl::MultiSelect {
            options, selected, ..
        } => {
            let values: Vec<&String> = options
                .iter()
                .zip(selected)
                .filter(|(_, on)| **on)
                .map(|(option, _)| &option.value)
                .collect();
            Some(serde_json::json!(values))
        }
        RowControl::Number { live: Some(_), .. } => None,
        RowControl::Number { value, .. } => Some(number_json(*value)),
        RowControl::Text(value) => Some(serde_json::json!(value)),
        RowControl::TextList(values) => Some(serde_json::json!(values)),
        RowControl::Color(value) => Some(serde_json::json!(value)),
        RowControl::Placement(spot) => Some(serde_json::json!(spot.token())),
        RowControl::ObjectArray(state) => Some(qol_config::field_default_to_json(
            &object_array_value(state),
        )),
        RowControl::Action { .. }
        | RowControl::List { .. }
        | RowControl::Status { .. }
        | RowControl::Gamepad { .. }
        | RowControl::QrCode { .. }
        | RowControl::DisplayLayout(_)
        | RowControl::Unsupported { .. } => None,
    }
}

fn object_array_value(state: &ObjectArrayState) -> FieldDefault {
    match state.key_label.is_some() {
        true => FieldDefault::ObjectMap(state.keyed_items()),
        false => FieldDefault::ObjectArray(state.items()),
    }
}

fn row_value(control: &RowControl) -> Option<FieldDefault> {
    match control {
        RowControl::Page | RowControl::Subpage { .. } => None,
        RowControl::Toggle(value) | RowControl::PageToggle(value) => {
            Some(FieldDefault::Boolean(*value))
        }
        RowControl::Select { options, index, .. } => {
            Some(FieldDefault::String(options[*index].value.clone()))
        }
        RowControl::MultiSelect {
            options, selected, ..
        } => {
            let values = options
                .iter()
                .zip(selected)
                .filter(|(_, on)| **on)
                .map(|(option, _)| option.value.clone())
                .collect();
            Some(FieldDefault::StringArray(values))
        }
        RowControl::Number { value, .. } => Some(FieldDefault::Number(*value)),
        RowControl::Text(value) | RowControl::Color(value) => {
            Some(FieldDefault::String(value.clone()))
        }
        RowControl::Placement(spot) => Some(FieldDefault::String(spot.token())),
        RowControl::TextList(values) => Some(FieldDefault::StringArray(values.clone())),
        RowControl::ObjectArray(state) => Some(object_array_value(state)),
        RowControl::Action { .. }
        | RowControl::Status { .. }
        | RowControl::List { .. }
        | RowControl::Gamepad { .. }
        | RowControl::QrCode { .. }
        | RowControl::DisplayLayout(_)
        | RowControl::Unsupported { .. } => None,
    }
}

/// Every runtime query this single row's value depends on.
pub(super) fn row_query_names(row: &Row) -> Vec<&str> {
    match &row.control {
        RowControl::Select { dynamic, live, .. } => dynamic
            .iter()
            .map(|dynamic| dynamic.name.as_str())
            .chain(live.iter().map(|live| live.source.query.as_str()))
            .collect(),
        RowControl::MultiSelect {
            dynamic: Some(dynamic),
            ..
        } => vec![dynamic.name.as_str()],
        RowControl::Action {
            active_query: Some(query),
            ..
        } => vec![query.as_str()],
        RowControl::Number {
            live: Some(live), ..
        } => vec![live.query.as_str()],
        RowControl::Status { query, .. } | RowControl::Gamepad { query, .. } => {
            vec![query.as_str()]
        }
        RowControl::List {
            query,
            active_query,
            ..
        } => std::iter::once(query.as_str())
            .chain(active_query.as_deref())
            .collect(),
        RowControl::DisplayLayout(state) => {
            let bindings = state.bindings();
            std::iter::once(bindings.query.as_str())
                .chain(bindings.active_query.as_deref())
                .collect()
        }
        RowControl::QrCode { query, .. } if !query.is_empty() => vec![query.as_str()],
        RowControl::Subpage { status, switch } => status
            .iter()
            .map(|status| status.query.as_str())
            .chain(switch.iter().map(|switch| switch.active_query.as_str()))
            .collect(),
        _ => Vec::new(),
    }
}

pub(super) fn runtime_query_names<'a>(rows: impl IntoIterator<Item = &'a Row>) -> Vec<String> {
    let mut names = std::collections::BTreeSet::new();
    for row in rows {
        names.extend(row_query_names(row).into_iter().map(str::to_owned));
    }
    names.into_iter().collect()
}

pub(super) fn apply_runtime_query(
    rows: &mut [Row],
    source: usize,
    query: &str,
    result: Result<serde_json::Value, String>,
    slider_protected: &dyn Fn(usize, &str) -> bool,
) {
    for (row_index, row) in rows
        .iter_mut()
        .enumerate()
        .filter(|(_, row)| row.source == source)
    {
        match &mut row.control {
            RowControl::Select {
                options,
                index,
                dynamic,
                live,
            } => {
                if let Some(dynamic) = dynamic.as_ref().filter(|dynamic| dynamic.name == query) {
                    if let Ok(value) = &result {
                        let current = options
                            .get(*index)
                            .map(|option| option.value.clone())
                            .unwrap_or_default();
                        let fetched = options_from_value(value);
                        *options = dynamic.options(&fetched, std::slice::from_ref(&current));
                        *index = options
                            .iter()
                            .position(|option| option.value == current)
                            .unwrap_or(0);
                    }
                }
                if let Some(live) = live.as_ref().filter(|live| live.source.query == query) {
                    if let Ok(value) = &result {
                        let live_text = query_value(value, live.source.value_from.as_deref())
                            .filter(|value| value.is_string())
                            .and_then(query_value_text);
                        if let Some(text) = live_text {
                            if !options.iter().any(|option| option.value == text) {
                                let merged = merge_options(
                                    options.as_slice(),
                                    &[],
                                    std::slice::from_ref(&text),
                                );
                                *options = match dynamic.as_ref() {
                                    Some(dynamic) => dynamic.pictured(merged),
                                    None => merged,
                                };
                            }
                            *index = options
                                .iter()
                                .position(|option| option.value == text)
                                .unwrap_or(0);
                        }
                    }
                }
            }
            RowControl::Number {
                value,
                live: Some(live),
                ..
            } if live.query == query && !slider_protected(row_index, &row.id) => {
                if let Some(number) = result.as_ref().ok().and_then(|answer| {
                    query_value(answer, live.value_from.as_deref())
                        .and_then(serde_json::Value::as_f64)
                }) {
                    *value = number;
                }
            }
            RowControl::MultiSelect {
                options,
                selected,
                dynamic: Some(dynamic),
            } if dynamic.name == query => {
                if let Ok(value) = &result {
                    let current = options
                        .iter()
                        .zip(selected.iter())
                        .filter(|(_, selected)| **selected)
                        .map(|(option, _)| option.value.clone())
                        .collect::<Vec<_>>();
                    let fetched = options_from_value(value);
                    *options = dynamic.options(&fetched, &current);
                    *selected = options
                        .iter()
                        .map(|option| current.contains(&option.value))
                        .collect();
                }
            }
            RowControl::Action {
                active_query: Some(active_query),
                active_value_from,
                active,
                error,
                ..
            } if active_query == query => match &result {
                Ok(value) => {
                    *active = query_flag(value, active_value_from.as_deref());
                    *error = None;
                }
                Err(message) => *error = Some(message.clone()),
            },
            RowControl::Status {
                query: row_query,
                value_from,
                label_map,
                tone_map,
                hide_values,
                label,
                tone,
                hidden,
                error,
            } if row_query == query => match &result {
                Ok(value) => {
                    let raw = query_value(value, value_from.as_deref()).and_then(query_value_text);
                    *label = raw
                        .as_ref()
                        .and_then(|value| label_map.get(value))
                        .cloned()
                        .or(raw.clone());
                    *tone = raw
                        .as_ref()
                        .and_then(|value| tone_map.get(value))
                        .map(|value| status_tone(value))
                        .unwrap_or(StatusTone::Muted);
                    *hidden = raw
                        .as_ref()
                        .is_some_and(|value| hide_values.contains(value));
                    *error = None;
                }
                Err(message) => {
                    *hidden = false;
                    *error = Some(message.clone());
                }
            },
            RowControl::List {
                query: row_query,
                active_query,
                active_value_from,
                active,
                row_label,
                row_subtitle,
                actions,
                items,
                list,
                slider,
                error,
                finder,
                ..
            } => {
                if row_query == query {
                    if let (Some(finder), Ok(value)) = (finder.as_mut(), &result) {
                        finder.apply(value);
                    }
                    match &result {
                        Ok(value) => {
                            let refreshed = list_items(value, row_label, row_subtitle.as_deref());
                            let now = std::time::Instant::now();
                            if let Some(slider) = slider {
                                slider.values.retain(|id, hold| {
                                    if slider_protected(row_index, id) {
                                        return true;
                                    }
                                    let Some(item) = refreshed.iter().find(|item| &item.id == id)
                                    else {
                                        return false;
                                    };
                                    let fresh = item
                                        .data
                                        .get(&slider.spec.value_from)
                                        .and_then(serde_json::Value::as_f64);
                                    let confirmed = hold
                                        .dispatched
                                        .is_some_and(|dispatched| fresh == Some(dispatched));
                                    !confirmed && hold.until > now
                                });
                            }
                            *items = refreshed;
                            list.sync(items.len());
                            actions.answered = true;
                            *error = None;
                        }
                        Err(message) => *error = Some(message.clone()),
                    }
                }
                if active_query.as_deref() == Some(query) {
                    *active = result
                        .as_ref()
                        .is_ok_and(|value| query_flag(value, active_value_from.as_deref()));
                }
            }
            RowControl::Subpage { status, switch } => {
                if let Some(status) = status.as_deref_mut().filter(|status| status.query == query) {
                    match &result {
                        Ok(value) => {
                            let (label, tone) = page_status_text(status, value);
                            status.label = label;
                            status.tone = tone;
                            status.error = None;
                        }
                        Err(message) => status.error = Some(message.clone()),
                    }
                }
                if let Some(switch) = switch
                    .as_deref_mut()
                    .filter(|switch| switch.active_query == query)
                {
                    match &result {
                        Ok(value) => {
                            switch.active = query_flag(value, switch.active_value_from.as_deref());
                            switch.error = None;
                        }
                        Err(message) => switch.error = Some(message.clone()),
                    }
                }
            }
            RowControl::Gamepad {
                query: row_query,
                monitor,
            } if row_query == query => monitor.apply_query(result.clone()),
            RowControl::DisplayLayout(state) => {
                let layout_query = state.bindings().query.clone();
                let modes_query = state.bindings().active_query.clone();
                if layout_query.as_str() == query {
                    match &result {
                        Ok(value) => state.load_layout(value),
                        Err(message) => state.set_error(Some(message.clone())),
                    }
                }
                if modes_query.as_deref() == Some(query) {
                    match &result {
                        Ok(value) => state.load_modes(value),
                        Err(message) => state.set_error(Some(message.clone())),
                    }
                }
            }
            RowControl::QrCode {
                query: row_query,
                value_from,
                url,
                modules,
                error,
            } if row_query == query => match &result {
                Ok(value) => {
                    let raw = value_from
                        .as_deref()
                        .and_then(|path| query_value(value, Some(path)));
                    let next = raw.and_then(qr_url_text);
                    match next {
                        Some(text) if url.as_ref() != Some(&text) => match qr_modules(&text) {
                            Ok(encoded) => {
                                *url = Some(text);
                                *modules = encoded;
                                *error = None;
                            }
                            Err(message) => *error = Some(message),
                        },
                        Some(_) => {}
                        None => {
                            *url = None;
                            modules.clear();
                            *error = None;
                        }
                    }
                }
                Err(message) => *error = Some(message.clone()),
            },
            _ => {}
        }
    }
}

pub(super) fn retire_number_holds(
    rows: &[Row],
    holds: &mut std::collections::HashMap<(usize, String), SliderHold>,
    source: usize,
    query: &str,
    result: &Result<serde_json::Value, String>,
) {
    let now = std::time::Instant::now();
    holds.retain(|(row_index, _), hold| {
        let Some(row) = rows.get(*row_index) else {
            return false;
        };
        if row.source != source {
            return true;
        }
        let Some(RowControl::Number {
            live: Some(live), ..
        }) = rows.get(*row_index).map(|row| &row.control)
        else {
            return false;
        };
        if live.query != query {
            return true;
        }
        let fresh = result
            .as_ref()
            .ok()
            .and_then(|answer| query_value(answer, live.value_from.as_deref()))
            .and_then(serde_json::Value::as_f64);
        let confirmed = hold
            .dispatched
            .is_some_and(|dispatched| fresh == Some(dispatched));
        !confirmed && hold.until > now
    });
}

/// The query and path a row reads its own value from, when the row has one.
const UNAVAILABLE_REASONS: &str = "unavailable";

pub(super) fn row_value_source(control: &RowControl) -> Option<(&str, Option<&str>)> {
    match control {
        RowControl::Number {
            live: Some(live), ..
        } => Some((live.query.as_str(), live.value_from.as_deref())),
        RowControl::Action {
            active_query: Some(query),
            active_value_from,
            ..
        } => Some((query.as_str(), active_value_from.as_deref())),
        RowControl::Subpage {
            switch: Some(switch),
            ..
        } => Some((
            switch.active_query.as_str(),
            switch.active_value_from.as_deref(),
        )),
        _ => None,
    }
}

pub(super) fn answers_absent(value: &serde_json::Value, path: Option<&str>) -> bool {
    query_value(value, path).is_some_and(serde_json::Value::is_null)
}

pub(super) fn absent_reason<'a>(
    value: &'a serde_json::Value,
    path: Option<&str>,
) -> Option<&'a str> {
    let path = path.filter(|path| !path.is_empty())?;
    if !answers_absent(value, Some(path)) {
        return None;
    }
    value.get(UNAVAILABLE_REASONS)?.get(path)?.as_str()
}

fn query_flag(value: &serde_json::Value, path: Option<&str>) -> bool {
    query_flag_value(value, path).unwrap_or(false)
}

pub(super) fn query_flag_value(value: &serde_json::Value, path: Option<&str>) -> Option<bool> {
    query_value(value, path).and_then(serde_json::Value::as_bool)
}

fn query_value<'a>(
    value: &'a serde_json::Value,
    path: Option<&str>,
) -> Option<&'a serde_json::Value> {
    let Some(path) = path.filter(|path| !path.is_empty()) else {
        return Some(value);
    };
    path.split('.').try_fold(value, |value, key| value.get(key))
}

fn query_value_text(value: &serde_json::Value) -> Option<String> {
    match value {
        serde_json::Value::String(value) => Some(value.clone()),
        serde_json::Value::Bool(value) => Some(value.to_string()),
        serde_json::Value::Number(value) => Some(value.to_string()),
        serde_json::Value::Null | serde_json::Value::Array(_) | serde_json::Value::Object(_) => {
            None
        }
    }
}

fn qr_url_text(value: &serde_json::Value) -> Option<String> {
    match value {
        serde_json::Value::String(text) => Some(text.clone()),
        serde_json::Value::Number(number) => Some(number.to_string()),
        serde_json::Value::Bool(flag) => Some(flag.to_string()),
        serde_json::Value::Null | serde_json::Value::Array(_) | serde_json::Value::Object(_) => {
            None
        }
    }
}

pub(in crate::settings_panel) fn qr_modules(url: &str) -> Result<Vec<bool>, String> {
    let code = qrcode::QrCode::new(url).map_err(|error| error.to_string())?;
    let width = code.width();
    let quiet = 4;
    let side = width + 2 * quiet;
    let mut modules = vec![false; side * side];
    for (index, color) in code.to_colors().into_iter().enumerate() {
        let x = index % width;
        let y = index / width;
        modules[(y + quiet) * side + (x + quiet)] = color == qrcode::Color::Dark;
    }
    Ok(modules)
}

fn status_tone(value: &str) -> StatusTone {
    match value {
        "accent" => StatusTone::Accent,
        "success" => StatusTone::Success,
        "danger" | "error" => StatusTone::Danger,
        "warning" => StatusTone::Warning,
        _ => StatusTone::Muted,
    }
}

fn page_status_text(
    status: &PageStatus,
    value: &serde_json::Value,
) -> (Option<String>, StatusTone) {
    let raw = query_value(value, status.value_from.as_deref()).and_then(query_value_text);
    let label = raw
        .as_ref()
        .and_then(|raw| status.label_map.get(raw))
        .cloned()
        .or(raw.clone());
    let tone = raw
        .as_ref()
        .and_then(|raw| status.tone_map.get(raw))
        .map(|tone| status_tone(tone))
        .unwrap_or(StatusTone::Muted);
    (label, tone)
}

pub(super) fn page_switch_plan(
    switch: &PageSwitch,
    ready: bool,
    turn_on: Option<bool>,
) -> Option<&str> {
    if switch.pending || !ready {
        return None;
    }
    let target = turn_on.unwrap_or(!switch.active);
    if target == switch.active {
        return None;
    }
    Some(if switch.active {
        switch.active_action.as_deref().unwrap_or(&switch.action)
    } else {
        &switch.action
    })
}

pub(super) fn page_sections_for(
    sections: &[RowSection],
    source: usize,
    field: &str,
) -> Vec<RowSection> {
    sections
        .iter()
        .filter(|section| section.source == source && section.page.as_deref() == Some(field))
        .cloned()
        .collect()
}

pub(super) fn page_chain(rows: &[Row], sections: &[RowSection], row: usize) -> Vec<usize> {
    let mut chain: Vec<usize> = Vec::new();
    let mut current = row;
    while let Some(section) = sections
        .iter()
        .find(|section| section.rows.contains(&current))
    {
        let Some(field) = section.page.as_deref() else {
            break;
        };
        let Some(link) = rows
            .iter()
            .position(|candidate| candidate.source == section.source && candidate.id == field)
        else {
            break;
        };
        if chain.contains(&link) {
            break;
        }
        chain.insert(0, link);
        current = link;
    }
    chain
}

pub(super) fn is_inline_list(control: &RowControl) -> bool {
    matches!(control, RowControl::List { actions, .. } if actions.inline)
}

fn item_matches_needle(item: &ListItem, needle: &str) -> bool {
    item.label.to_lowercase().contains(needle)
        || item
            .subtitle
            .as_deref()
            .is_some_and(|subtitle| subtitle.to_lowercase().contains(needle))
}

pub(super) fn inline_item_indices(control: &RowControl, needle: Option<&str>) -> Vec<usize> {
    let RowControl::List { items, .. } = control else {
        return Vec::new();
    };
    items
        .iter()
        .enumerate()
        .filter(|(_, item)| needle.is_none_or(|needle| item_matches_needle(item, needle)))
        .map(|(index, _)| index)
        .collect()
}

pub(super) fn inline_line_count(control: &RowControl, needle: Option<&str>) -> usize {
    inline_item_indices(control, needle).len().max(1)
}

pub(super) fn inline_empty_text(control: &RowControl) -> String {
    let RowControl::List {
        actions,
        error,
        empty_message,
        ..
    } = control
    else {
        return String::new();
    };
    if error.is_some() {
        "unavailable".to_string()
    } else if !actions.answered {
        "Loading".to_string()
    } else {
        empty_message.clone().unwrap_or_else(|| no("items").into())
    }
}

pub(super) fn inline_slot_index(
    control: &RowControl,
    needle: Option<&str>,
    slot: usize,
) -> Option<usize> {
    inline_item_indices(control, needle).get(slot).copied()
}

pub(super) fn inline_slot_item<'a>(
    control: &'a RowControl,
    needle: Option<&str>,
    slot: usize,
) -> Option<&'a ListItem> {
    let RowControl::List { items, .. } = control else {
        return None;
    };
    let index = inline_slot_index(control, needle, slot)?;
    items.get(index)
}

pub(super) fn inline_selected_ids(rows: &[Row], needle: Option<&str>) -> Vec<(usize, String)> {
    rows.iter()
        .enumerate()
        .filter_map(|(index, row)| {
            let RowControl::List { list, .. } = &row.control else {
                return None;
            };
            if !is_inline_list(&row.control) {
                return None;
            }
            inline_slot_item(&row.control, needle, list.selected)
                .map(|item| (index, item.id.clone()))
        })
        .collect()
}

pub(super) fn restore_inline_selected(
    rows: &mut [Row],
    needle: Option<&str>,
    held: &[(usize, String)],
) {
    for (index, id) in held {
        let Some(row) = rows.get_mut(*index) else {
            continue;
        };
        let slot = inline_item_indices(&row.control, needle)
            .into_iter()
            .position(|item| {
                matches!(
                    &row.control,
                    RowControl::List { items, .. }
                        if items.get(item).is_some_and(|item| &item.id == id)
                )
            });
        if let (Some(slot), RowControl::List { list, .. }) = (slot, &mut row.control) {
            list.selected = slot;
        }
    }
}

pub(super) fn inline_row_matches(control: &RowControl, needle: &str) -> bool {
    !inline_item_indices(control, Some(needle)).is_empty()
}

fn change_member(values: &mut Vec<String>, member: &str, on: bool) -> bool {
    let present = values.iter().any(|value| value == member);
    match (on, present) {
        (true, false) => {
            values.push(member.to_string());
            true
        }
        (false, true) => {
            values.retain(|value| value != member);
            true
        }
        _ => false,
    }
}

pub(super) fn member_on(rows: &[Row], list_index: usize, field: &str, member: &str) -> bool {
    let Some(list) = rows.get(list_index) else {
        return false;
    };
    if let Some(row) = rows
        .iter()
        .find(|row| row.source == list.source && row.id == field)
    {
        return match &row.control {
            RowControl::TextList(values) => values.iter().any(|value| value == member),
            RowControl::MultiSelect {
                options, selected, ..
            } => options
                .iter()
                .zip(selected)
                .any(|(option, on)| *on && option.value == member),
            _ => false,
        };
    }
    match &list.control {
        RowControl::List { actions, .. } => actions
            .members
            .get(field)
            .is_some_and(|store| store.values.iter().any(|value| value == member)),
        _ => false,
    }
}

pub(super) fn set_member(
    rows: &mut [Row],
    list_index: usize,
    field: &str,
    member: &str,
    on: bool,
) -> bool {
    let Some(source) = rows.get(list_index).map(|row| row.source) else {
        return false;
    };
    if let Some(row) = rows
        .iter_mut()
        .find(|row| row.source == source && row.id == field)
    {
        return match &mut row.control {
            RowControl::TextList(values) => change_member(values, member, on),
            RowControl::MultiSelect {
                options, selected, ..
            } => match options.iter().position(|option| option.value == member) {
                Some(index) => {
                    let Some(flag) = selected.get_mut(index) else {
                        return false;
                    };
                    let changed = *flag != on;
                    *flag = on;
                    changed
                }
                None if on => {
                    options.push(SelectOption::plain(member, member));
                    selected.push(true);
                    true
                }
                None => false,
            },
            _ => false,
        };
    }
    let Some(RowControl::List { actions, .. }) =
        rows.get_mut(list_index).map(|row| &mut row.control)
    else {
        return false;
    };
    actions
        .members
        .get_mut(field)
        .is_some_and(|store| change_member(&mut store.values, member, on))
}

pub(super) fn refresh_member_stores(rows: &mut [Row], source: usize, fresh: &[Row]) -> bool {
    let mut changed = false;
    for row in rows.iter_mut().filter(|row| row.source == source) {
        let RowControl::List { actions, .. } = &mut row.control else {
            continue;
        };
        let Some(RowControl::List {
            actions: fresh_actions,
            ..
        }) = fresh
            .iter()
            .find(|candidate| candidate.id == row.id)
            .map(|candidate| &candidate.control)
        else {
            continue;
        };
        if actions.members != fresh_actions.members {
            actions.members = fresh_actions.members.clone();
            changed = true;
        }
    }
    changed
}

fn list_items(value: &serde_json::Value, label: &str, subtitle: Option<&str>) -> Vec<ListItem> {
    let rows = value
        .get("items")
        .unwrap_or(value)
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    rows.iter()
        .enumerate()
        .map(|(index, row)| ListItem {
            id: row
                .get("id")
                .or_else(|| row.get("address"))
                .and_then(serde_json::Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| index.to_string()),
            label: interpolate_row_template(label, row),
            subtitle: subtitle
                .map(|template| interpolate_row_template(template, row))
                .filter(|text| !text.is_empty()),
            accent: list_item_tone(row, "accent"),
            badge: row
                .get("badge")
                .and_then(serde_json::Value::as_str)
                .filter(|value| !value.is_empty())
                .map(str::to_string),
            badge_tone: list_item_tone(row, "badge_tone"),
            data: row.clone(),
            pending: row
                .get("action_pending")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false),
            error: None,
        })
        .collect()
}

fn list_item_tone(row: &serde_json::Value, key: &str) -> Option<StatusTone> {
    row.get(key)
        .and_then(serde_json::Value::as_str)
        .and_then(StatusTone::from_contract)
}

pub(super) fn clear_slider_hold(rows: &mut [Row], row_index: usize, item_id: &str) {
    let Some(RowControl::List { slider, .. }) = rows.get_mut(row_index).map(|row| &mut row.control)
    else {
        return;
    };
    if let Some(slider) = slider {
        slider.values.remove(item_id);
    }
}

pub(super) fn list_slider_value(
    slider: &RowSliderSpec,
    slider_values: &std::collections::HashMap<String, SliderHold>,
    item: &ListItem,
) -> f64 {
    if let Some(hold) = slider_values.get(&item.id) {
        if hold.until > std::time::Instant::now() {
            return hold.value;
        }
    }
    item.data
        .get(&slider.value_from)
        .and_then(serde_json::Value::as_f64)
        .unwrap_or(slider.min)
}

pub(super) fn item_control_row_id(index: usize) -> String {
    format!("{ITEM_CONTROL_ID}{index}")
}

pub(super) fn item_control_index(row: &Row) -> Option<usize> {
    row.id.strip_prefix(ITEM_CONTROL_ID)?.parse().ok()
}

pub(super) fn item_control(spec: &RowControlSpec, data: &serde_json::Value) -> RowControl {
    let value = data.get(&spec.value_from);
    let text = || {
        value
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    match spec.control {
        RowControlKind::Switch => {
            RowControl::Toggle(value.and_then(serde_json::Value::as_bool).unwrap_or(false))
        }
        RowControlKind::Number => RowControl::Number {
            value: value
                .and_then(|value| {
                    value
                        .as_f64()
                        .or_else(|| value.as_str().and_then(|text| text.trim().parse().ok()))
                })
                .unwrap_or(spec.min.unwrap_or(0.0)),
            min: spec.min,
            max: spec.max,
            step: spec.step,
            live: None,
            level: None,
            unit: spec.unit.clone(),
        },
        RowControlKind::Color => RowControl::Color(text()),
        RowControlKind::Text => RowControl::Text(text()),
    }
}

pub(super) fn item_control_value(control: &RowControl) -> Option<serde_json::Value> {
    match control {
        RowControl::Toggle(on) => Some(serde_json::json!(on)),
        RowControl::Number { value, .. } if value.fract() == 0.0 && value.abs() < 1e15 => {
            Some(serde_json::json!(*value as i64))
        }
        RowControl::Number { value, .. } => Some(serde_json::json!(value)),
        RowControl::Color(text) | RowControl::Text(text) => Some(serde_json::json!(text)),
        _ => None,
    }
}

pub(super) fn item_control_rows(
    list_row: &Row,
    actions: &ListActions,
    item: &ListItem,
) -> Vec<Row> {
    actions
        .controls
        .iter()
        .enumerate()
        .map(|(index, spec)| Row {
            id: item_control_row_id(index),
            section_id: None,
            section_label: None,
            label: spec.label.clone(),
            description: spec.description.clone(),
            placeholder: None,
            variant: spec.variant.clone(),
            config_key: list_row.config_key.clone(),
            default: FieldDefault::String(String::new()),
            stream: None,
            action: Some(spec.action.clone()),
            visibility: None,
            source: list_row.source,
            control: item_control(spec, &item.data),
        })
        .collect()
}

pub(super) fn primary_list_item_action(
    actions: &ListActions,
    item: &ListItem,
) -> Option<ResolvedRowAction> {
    list_item_actions(actions, item).into_iter().next()
}

pub(super) fn list_item_actions(actions: &ListActions, item: &ListItem) -> Vec<ResolvedRowAction> {
    resolve_row_actions(actions.primary.as_ref(), &actions.additional, &item.data)
}

pub(super) fn begin_list_item_action(
    item: &mut ListItem,
    action: ResolvedRowAction,
) -> Option<ResolvedRowAction> {
    if item.pending {
        return None;
    }
    item.pending = true;
    item.error = None;
    Some(action)
}

pub(super) fn filtered_list_items(
    actions: &ListActions,
    items: &[ListItem],
    filter: &str,
) -> Vec<usize> {
    let normalized = filter.trim();
    if normalized.is_empty() {
        return (0..items.len()).collect();
    }
    items
        .iter()
        .enumerate()
        .filter(|(_, item)| list_matches_filter(actions, item, normalized))
        .map(|(index, _)| index)
        .collect()
}

pub(super) fn selected_list_item<'a>(
    actions: &ListActions,
    items: &'a [ListItem],
    filter: &str,
    slot: usize,
) -> Option<&'a ListItem> {
    let index = *filtered_list_items(actions, items, filter).get(slot)?;
    items.get(index)
}

pub(super) fn list_matches_filter(actions: &ListActions, item: &ListItem, filter: &str) -> bool {
    let filter = filter.to_lowercase();
    if item.label.to_lowercase().contains(&filter) {
        return true;
    }
    if item
        .subtitle
        .as_deref()
        .is_some_and(|subtitle| subtitle.to_lowercase().contains(&filter))
    {
        return true;
    }
    list_item_actions(actions, item)
        .iter()
        .any(|action| action.label.to_lowercase().contains(&filter))
}

fn options_from_value(value: &serde_json::Value) -> Vec<SelectOption> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| {
            if let Some(value) = item.as_str() {
                return Some(SelectOption::plain(value, value));
            }
            let value = item.get("value")?.as_str()?.to_string();
            let label = item
                .get("label")
                .and_then(serde_json::Value::as_str)
                .unwrap_or(&value)
                .to_string();
            Some(SelectOption {
                value,
                label,
                accent: option_accent(item),
                picture: option_picture(item),
            })
        })
        .collect()
}

fn option_picture(item: &serde_json::Value) -> Option<String> {
    let picture = item.get("picture")?.as_str()?;
    qol_config::contract::is_picture_spec(picture).then(|| picture.to_string())
}

fn option_accent(item: &serde_json::Value) -> Option<u32> {
    let color = item.get("accent")?;
    let red = u8::try_from(color.get("red")?.as_u64()?).ok()?;
    let green = u8::try_from(color.get("green")?.as_u64()?).ok()?;
    let blue = u8::try_from(color.get("blue")?.as_u64()?).ok()?;
    Some(u32::from(red) << 16 | u32::from(green) << 8 | u32::from(blue))
}

pub(super) fn number_json(value: f64) -> serde_json::Value {
    let whole = value.fract() == 0.0 && value >= i64::MIN as f64 && value <= i64::MAX as f64;
    if whole {
        serde_json::json!(value as i64)
    } else {
        serde_json::json!(value)
    }
}

fn set_config_value(root: &mut serde_json::Value, dotted_key: &str, value: serde_json::Value) {
    if !root.is_object() {
        *root = serde_json::json!({});
    }
    let mut cursor = root;
    let mut parts = dotted_key.split('.').peekable();
    while let Some(part) = parts.next() {
        if parts.peek().is_none() {
            cursor[part] = value;
            return;
        }
        if !cursor[part].is_object() {
            cursor[part] = serde_json::json!({});
        }
        cursor = &mut cursor[part];
    }
}

#[cfg(test)]
mod tests {
    use super::{
        absent_reason, apply_level_query, apply_runtime_query, begin_list_item_action,
        clear_slider_hold, filtered_list_items, inline_empty_text, inline_item_indices,
        inline_line_count, inline_selected_ids, item_control, item_control_index,
        item_control_rows, item_control_value, level_query_names, list_item_actions, list_items,
        list_slider_value, member_on, merged_config, option_accent, options_from_value, page_chain,
        page_sections_for, page_switch_plan, parse_level, primary_list_item_action,
        restore_inline_selected, row_action, row_is_visible, row_streams, row_value_json,
        rows_from_resolved, runtime_query_names, sections_from_resolved, selected_list_item,
        set_config_value, set_member, stream_gated, visible_row_indices, FieldDefault, ListActions,
        ListItem, ResolvedConfig, Row, RowControl, RowSection, SelectOption, SliderHold,
    };
    use crate::status_indicator::StatusTone;
    use qol_config::object_array::ItemFieldKind;

    fn apply_query(rows: &mut [Row], query: &str, result: Result<serde_json::Value, String>) {
        apply_runtime_query(rows, 0, query, result, &|_, _| false);
    }

    #[test]
    fn query_results_only_update_their_source() {
        let spec = qol_config::contract::parse_spec_str(
            r#"
schema_version = 1

[field.switch]
type = "action"
action = "start"
active_query = "status"
active_value_from = "active"

[field.volume]
type = "number"
default = 10
active_query = "status"
active_value_from = "volume"

[field.state]
type = "status"
query = "status"
value_from = "label"
"#,
        )
        .unwrap();
        let resolved =
            qol_config::normalized::resolve_config(&spec, &serde_json::json!({})).unwrap();
        for source in [0, 1] {
            for result in [
                Ok(serde_json::json!({"active": true, "volume": 80, "label": "Ready"})),
                Err("query failed".to_string()),
            ] {
                let mut rows = rows_from_resolved(&resolved, 0);
                rows.extend(rows_from_resolved(&resolved, 1));
                let other = rows
                    .iter()
                    .filter(|row| row.source != source)
                    .map(|row| format!("{:?}", row.control))
                    .collect::<Vec<_>>();
                let successful = result.is_ok();
                apply_runtime_query(&mut rows, source, "status", result, &|_, _| false);
                let unchanged = rows
                    .iter()
                    .filter(|row| row.source != source)
                    .map(|row| format!("{:?}", row.control))
                    .collect::<Vec<_>>();
                assert_eq!(unchanged, other, "source={source} successful={successful}");
                let target = rows
                    .iter()
                    .find(|row| row.source == source && row.id == "switch")
                    .unwrap();
                let RowControl::Action { active, error, .. } = &target.control else {
                    panic!("expected action control");
                };
                assert_eq!(*active, successful);
                assert_eq!(error.is_none(), successful);
            }
        }
    }

    const SPEC: &str = r#"
schema_version = 1

[section.capture]
label = "Capture"

[field.pin_border]
type = "boolean"
config_key = "capture.pin_border"
label = "Pinned Preview Border"
description = "Keep previews distinct from the desktop."
section = "capture"
default = true

[field.saved_feedback]
type = "select"
config_key = "capture.saved_feedback"
label = "Saved Feedback"
section = "capture"
default = "notification"
options = ["notification", "toast"]

[field.crf]
type = "number"
config_key = "video.crf"
label = "CRF"
section = "capture"
default = 18
min = 0
max = 51
step = 1
variant = "slider"

[field.mic]
type = "string"
config_key = "audio.mic_device"
label = "Mic Device"
placeholder = "System default"
section = "capture"
default = "default"

[field.inputs]
type = "string_array"
config_key = "audio.inputs"
label = "Audio Inputs"
section = "capture"
default = ["mic"]
options = ["mic", "system"]

[field.inputs.option_labels]
mic = "Microphone"
system = "System Audio"

[field.tags]
type = "string_array"
config_key = "capture.tags"
label = "Tags"
section = "capture"
default = ["foo"]

[field.card_color]
type = "color"
config_key = "display.card_color"
label = "Card Color"
section = "capture"
default = "202322"
"#;

    fn resolved(overrides: serde_json::Value) -> ResolvedConfig {
        let spec = qol_config::contract::parse_spec_str(SPEC).unwrap();
        qol_config::normalized::resolve_config(&spec, &overrides).unwrap()
    }

    fn option(value: &str, label: &str) -> SelectOption {
        SelectOption::plain(value, label)
    }

    #[test]
    fn the_lead_section_comes_before_root_fields_and_other_sections() {
        let spec = qol_config::contract::parse_spec_str(
            r#"schema_version = 1

[section.capture]
label = "Capture"

[section.host_default]
label = "Use instead of Tool"

[field.root_flag]
type = "boolean"
label = "Root flag"
default = false

[field.capture_flag]
type = "boolean"
label = "Capture flag"
section = "capture"
default = false

[field.host_default]
type = "action"
label = "Use instead of Tool"
section = "host_default"
action = "host_default_toggle"
"#,
        )
        .unwrap();
        let resolved =
            qol_config::normalized::resolve_config(&spec, &serde_json::json!({})).unwrap();
        let rows = rows_from_resolved(&resolved, 0);
        let order = rows.iter().map(|row| row.id.as_str()).collect::<Vec<_>>();
        assert_eq!(order, ["host_default", "root_flag", "capture_flag"]);
        let sections = sections_from_resolved(&resolved, &rows, 0);
        let labels = sections
            .iter()
            .map(|section| section.label.as_str())
            .collect::<Vec<_>>();
        assert_eq!(labels, ["Use instead of Tool", "General", "Capture"]);
        assert_eq!(sections[0].rows, [0]);
    }

    #[test]
    fn rows_map_every_supported_kind_with_override_values() {
        let rows = rows_from_resolved(
            &resolved(
                serde_json::json!({ "capture": { "pin_border": false, "saved_feedback": "toast" } }),
            ),
            0,
        );
        assert_eq!(rows.len(), 7);
        assert_eq!(rows[0].section_label.as_deref(), Some("Capture"));
        assert!(rows[1..].iter().all(|r| r.section_label.is_none()));
        assert_eq!(
            rows[0].description.as_deref(),
            Some("Keep previews distinct from the desktop.")
        );
        assert_eq!(rows[2].variant.as_deref(), Some("slider"));
        assert_eq!(rows[3].placeholder.as_deref(), Some("System default"));
        assert!(matches!(rows[0].control, RowControl::Toggle(false)));
        match &rows[1].control {
            RowControl::Select { index, options, .. } => {
                assert_eq!(options[*index].value, "toast");
            }
            other => panic!("expected select, got {other:?}"),
        }
        match &rows[2].control {
            RowControl::Number { value, step, .. } => {
                assert_eq!((*value, *step), (18.0, Some(1.0)));
            }
            other => panic!("expected number, got {other:?}"),
        }
        assert!(matches!(&rows[3].control, RowControl::Text(v) if v == "default"));
        match &rows[4].control {
            RowControl::MultiSelect {
                options, selected, ..
            } => {
                assert_eq!(
                    options,
                    &[
                        option("mic", "Microphone"),
                        option("system", "System Audio")
                    ]
                );
                assert_eq!(selected, &[true, false]);
            }
            other => panic!("expected multi select, got {other:?}"),
        }
        assert!(
            matches!(&rows[5].control, RowControl::TextList(v) if v == &vec!["foo".to_string()])
        );
        assert!(matches!(&rows[6].control, RowControl::Color(v) if v == "202322"));
    }

    #[test]
    fn gamepad_fields_share_runtime_query_and_native_monitor_state() {
        let spec = qol_config::contract::parse_spec_str(
            r#"
schema_version = 1

[field.input]
type = "gamepad"
label = "Controller Input"
query = "controller_input"
"#,
        )
        .unwrap();
        let resolved =
            qol_config::normalized::resolve_config(&spec, &serde_json::json!({})).unwrap();
        let mut rows = rows_from_resolved(&resolved, 0);

        assert_eq!(runtime_query_names(&rows), ["controller_input"]);
        apply_query(
            &mut rows,
            "controller_input",
            Ok(serde_json::json!({
                "available": true,
                "items": [{
                    "name": "foo pad",
                    "state": {"mapping": "standard", "buttons": [], "axes": []},
                }],
            })),
        );

        let RowControl::Gamepad { monitor, .. } = &rows[0].control else {
            panic!("expected gamepad monitor");
        };
        assert_eq!(
            monitor
                .selected()
                .map(|controller| controller.name.as_str()),
            Some("foo pad")
        );
    }

    #[test]
    fn object_array_fields_become_editable_rows_that_round_trip_their_items() {
        let spec = qol_config::contract::parse_spec_str(
            r#"
schema_version = 1

[field.key_rules]
type = "object_array"
label = "Key Rules"
default = [
  { from_mods = ["ctrl"], to_mods = ["cmd"], keys = ["c", "v"] },
]

[field.key_rules.item.fields]
from_mods = "string_array"
to_mods = "string_array"
keys = "string_array"
global = "boolean"
"#,
        )
        .unwrap();
        let resolved =
            qol_config::normalized::resolve_config(&spec, &serde_json::json!({})).unwrap();
        let rows = rows_from_resolved(&resolved, 0);

        let RowControl::ObjectArray(state) = &rows[0].control else {
            panic!("expected an object array row, got {:?}", rows[0].control);
        };
        assert_eq!(
            state.schema,
            vec![
                ("from_mods".to_string(), ItemFieldKind::Mods),
                ("global".to_string(), ItemFieldKind::Boolean),
                ("keys".to_string(), ItemFieldKind::StringArray),
                ("to_mods".to_string(), ItemFieldKind::Mods),
            ]
        );
        assert_eq!(state.entries.len(), 1);
        assert_eq!(
            merged_config(&serde_json::json!({}), &rows),
            serde_json::json!({
                "key_rules": [
                    { "from_mods": ["ctrl"], "to_mods": ["cmd"], "keys": ["c", "v"] },
                ]
            })
        );
    }

    #[test]
    fn an_object_array_defaulting_to_empty_still_gets_a_row() {
        let spec = qol_config::contract::parse_spec_str(
            r#"
schema_version = 1

[section.windows]
label = "Windows"

[field.switchable_panels]
type = "object_array"
label = "Switchable Panels"
section = "windows"
default = []

[field.switchable_panels.item.fields]
app = "string"
switchable = "boolean"
"#,
        )
        .unwrap();
        let resolved =
            qol_config::normalized::resolve_config(&spec, &serde_json::json!({})).unwrap();
        let rows = rows_from_resolved(&resolved, 0);

        assert_eq!(rows.len(), 1, "an empty rule list still needs its editor");
        let RowControl::ObjectArray(state) = &rows[0].control else {
            panic!("expected an object array row, got {:?}", rows[0].control);
        };
        assert!(state.entries.is_empty());
        assert_eq!(
            sections_from_resolved(&resolved, &rows, 0)
                .iter()
                .map(|section| section.label.clone())
                .collect::<Vec<_>>(),
            vec!["Windows".to_string()],
            "a section holding only this field must not disappear"
        );
    }

    #[test]
    fn fields_and_sections_for_another_os_are_neither_drawn_nor_searchable() {
        let here = qol_platform::Os::current().expect("tests run on a supported OS");
        let elsewhere = qol_platform::Os::ALL
            .into_iter()
            .filter(|os| *os != here)
            .map(|os| format!("{:?}", os.name()))
            .collect::<Vec<_>>()
            .join(", ");
        let here = format!("{:?}", here.name());
        let spec = qol_config::contract::parse_spec_str(&format!(
            r#"
schema_version = 1

[section.main]
label = "Main"

[section.host]
label = "System"
platforms = [{elsewhere}]

[field.shared]
type = "boolean"
section = "main"
default = true

[field.local]
type = "boolean"
section = "main"
default = true
platforms = [{here}]

[field.foreign]
type = "boolean"
section = "main"
default = true
platforms = [{elsewhere}]

[field.host_fix]
type = "boolean"
section = "host"
default = true
"#
        ))
        .unwrap();
        let resolved =
            qol_config::normalized::resolve_config(&spec, &serde_json::json!({})).unwrap();
        let rows = rows_from_resolved(&resolved, 0);

        assert_eq!(
            rows.iter().map(|row| row.id.as_str()).collect::<Vec<_>>(),
            vec!["shared", "local"]
        );
        assert_eq!(
            sections_from_resolved(&resolved, &rows, 0)
                .iter()
                .map(|section| section.label.as_str())
                .collect::<Vec<_>>(),
            vec!["Main"]
        );
    }

    #[test]
    fn a_boolean_that_a_section_pages_onto_draws_as_a_page_switch_and_keeps_its_key() {
        let elsewhere = qol_platform::Os::ALL
            .into_iter()
            .filter(|os| !os.is_current())
            .map(|os| format!("{:?}", os.name()))
            .collect::<Vec<_>>()
            .join(", ");
        let spec = qol_config::contract::parse_spec_str(&format!(
            r#"
schema_version = 1

[section.main]
label = "Recording"

[section.sound]
label = "Sources"
page = "record_audio"

[section.screen]
label = "Screen"
page = "record_screen"

[field.record_audio]
type = "boolean"
config_key = "audio.enabled"
section = "main"
default = true

[field.record_screen]
type = "boolean"
section = "main"
default = true

[field.device]
type = "string"
config_key = "audio.device"
section = "sound"
default = "default"

[field.monitor]
type = "string"
section = "screen"
default = "all"
platforms = [{elsewhere}]
"#
        ))
        .unwrap();
        let stored = serde_json::json!({ "audio": { "enabled": false, "device": "mic" } });
        let resolved = qol_config::normalized::resolve_config(&spec, &stored).unwrap();
        let rows = rows_from_resolved(&resolved, 0);
        let sections = sections_from_resolved(&resolved, &rows, 0);

        assert!(matches!(rows[0].control, RowControl::PageToggle(false)));
        assert!(
            matches!(rows[1].control, RowControl::Toggle(true)),
            "a page with no setting on this system leaves a plain switch"
        );
        assert_eq!(page_chain(&rows, &sections, 2), [0]);
        assert_eq!(
            merged_config(&stored, &rows),
            serde_json::json!({
                "audio": { "enabled": false, "device": "mic" },
                "record_screen": true
            })
        );
    }

    #[test]
    fn shake_to_grow_is_one_switch_whose_page_keeps_every_stored_option() {
        let contract = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../plugins/os-themes/qol-config.toml");
        let spec = qol_config::contract::parse_spec(&contract).expect("os themes contract");
        let stored = serde_json::json!({
            "enabled": false,
            "pause_in_games": false,
            "pause_in_fullscreen": false,
            "shake_strictness": 6.5,
            "regrow_strictness": 3.5,
            "regrow_min_extent_px": 70,
            "shake_min_extent_px": 160,
            "shake_window_ms": 650,
            "scale_factor": 5,
            "calm_duration_ms": 125,
            "grow_ms": 130,
            "shrink_ms": 105
        });
        let resolved = qol_config::normalized::resolve_config(&spec, &stored).unwrap();
        let rows = rows_from_resolved(&resolved, 0);
        let sections = sections_from_resolved(&resolved, &rows, 0);
        let index = |id: &str| rows.iter().position(|row| row.id == id).expect(id);
        let switch = index("enabled");

        assert!(matches!(
            rows[switch].control,
            RowControl::PageToggle(false)
        ));
        for key in stored.as_object().expect("stored settings").keys() {
            if key == "enabled" {
                continue;
            }
            assert_eq!(page_chain(&rows, &sections, index(key)), [switch], "{key}");
        }
        let merged = merged_config(&stored, &rows);
        for (key, value) in stored.as_object().expect("stored settings") {
            assert_eq!(&merged[key], value, "{key}");
        }
    }

    #[test]
    fn a_list_item_card_field_leaves_the_page_but_keeps_its_row() {
        const SPEC: &str = r#"
schema_version = 1

[section.pads]
label = "Pads"

[section.input]
label = "Input"

[field.pads]
type = "list"
section = "pads"
query = "pads"
item_card_field = "input_test"

[field.input_test]
type = "gamepad"
section = "input"
query = "pad_input"
"#;
        let spec = qol_config::contract::parse_spec_str(SPEC).unwrap();
        let resolved =
            qol_config::normalized::resolve_config(&spec, &serde_json::json!({})).unwrap();
        let rows = rows_from_resolved(&resolved, 0);
        let sections = sections_from_resolved(&resolved, &rows, 0);

        assert!(rows.iter().any(|row| row.id == "input_test"));
        assert_eq!(
            sections
                .iter()
                .map(|section| section.label.as_str())
                .collect::<Vec<_>>(),
            vec!["Pads"],
            "a section left with only card rows disappears"
        );
        assert_eq!(
            runtime_query_names(&rows),
            vec!["pad_input".to_string(), "pads".to_string()],
            "the card's input keeps polling from the root"
        );
    }

    #[test]
    fn action_and_list_fields_share_the_contract_order_and_sections() {
        const MIXED_SPEC: &str = r#"
schema_version = 1

[section.devices]
label = "Devices"

[field.search]
type = "action"
label = "Start search"
section = "devices"
action = "start_search"

[field.devices]
type = "list"
label = "Bluetooth devices"
section = "devices"
query = "devices"
row_label = "{name}"

[section.reconnection]
label = "Reconnection"

[field.auto_reconnect]
type = "boolean"
config_key = "auto_reconnect"
label = "Reconnect automatically"
section = "reconnection"
default = true

[field.retry_initial_seconds]
type = "number"
config_key = "retry_initial_seconds"
label = "Initial retry delay"
section = "reconnection"
default = 1
min = 1
max = 60
step = 1
"#;
        let spec = qol_config::contract::parse_spec_str(MIXED_SPEC).unwrap();
        let resolved =
            qol_config::normalized::resolve_config(&spec, &serde_json::json!({})).unwrap();
        let rows = rows_from_resolved(&resolved, 0);

        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0].section_label.as_deref(), Some("Devices"));
        assert!(matches!(rows[0].control, RowControl::Action { .. }));
        assert_eq!(rows[1].section_label, None);
        assert!(matches!(rows[1].control, RowControl::List { .. }));
        assert_eq!(rows[2].section_label.as_deref(), Some("Reconnection"));
        assert_eq!(rows[2].config_key, "auto_reconnect");
        assert!(matches!(rows[2].control, RowControl::Toggle(true)));
        assert_eq!(rows[3].section_label, None);
        assert_eq!(rows[3].config_key, "retry_initial_seconds");
        assert!(matches!(
            rows[3].control,
            RowControl::Number { value: 1.0, .. }
        ));
    }

    #[test]
    fn section_navigation_preserves_contract_groups_and_descriptions() {
        const SECTION_SPEC: &str = r#"
schema_version = 1
description = "Root settings"

[field.root]
type = "boolean"
default = true

[section.cursor]
label = "Cursor"
description = "Cursor behavior"

[field.cursor_speed]
type = "number"
section = "cursor"
default = 4

[section.theme]
label = "Theme"
description = "Desktop appearance"

[field.switch]
type = "action"
section = "theme"
action = "switch"
"#;
        let spec = qol_config::contract::parse_spec_str(SECTION_SPEC).unwrap();
        let resolved =
            qol_config::normalized::resolve_config(&spec, &serde_json::json!({})).unwrap();
        let rows = rows_from_resolved(&resolved, 0);
        let sections = sections_from_resolved(&resolved, &rows, 0);

        assert_eq!(sections.len(), 3);
        assert_eq!(sections[0].label, "General");
        assert_eq!(sections[0].description.as_deref(), Some("Root settings"));
        assert_eq!(sections[0].rows, [0]);
        assert_eq!(sections[1].label, "Cursor");
        assert_eq!(sections[1].description.as_deref(), Some("Cursor behavior"));
        assert_eq!(sections[1].rows, [1]);
        assert_eq!(sections[2].label, "Theme");
        assert_eq!(
            sections[2].description.as_deref(),
            Some("Desktop appearance")
        );
        assert_eq!(sections[2].rows, [2]);
    }

    #[test]
    fn conditional_rows_follow_current_controller_values() {
        const CONDITIONAL_SPEC: &str = r#"
schema_version = 1

[section.appearance]
label = "Appearance"

[field.detail]
type = "number"
section = "appearance"
default = 4

[field.detail.show_when]
field = "enabled"
equals = true

[field.enabled]
type = "boolean"
section = "appearance"
default = false

[field.mode]
type = "select"
section = "appearance"
default = "compact"
options = ["compact", "wide"]

[field.width]
type = "number"
section = "appearance"
default = 800

[field.width.show_when]
field = "mode"
equals = "wide"
"#;
        let spec = qol_config::contract::parse_spec_str(CONDITIONAL_SPEC).unwrap();
        let resolved =
            qol_config::normalized::resolve_config(&spec, &serde_json::json!({})).unwrap();
        let mut rows = rows_from_resolved(&resolved, 0);

        assert_eq!(visible_row_indices(&rows), [1, 2]);
        assert!(!row_is_visible(&rows, 0));

        let RowControl::Toggle(enabled) = &mut rows[1].control else {
            panic!("expected enabled toggle");
        };
        *enabled = true;
        assert_eq!(visible_row_indices(&rows), [0, 1, 2]);

        let RowControl::Select { index, .. } = &mut rows[2].control else {
            panic!("expected mode select");
        };
        *index = 1;
        assert_eq!(visible_row_indices(&rows), [0, 1, 2, 3]);
    }

    #[test]
    fn query_select_merges_labeled_dynamic_and_current_options() {
        const QUERY_SPEC: &str = r#"
schema_version = 1

[field.mic]
type = "select"
config_key = "audio.mic_device"
label = "Mic Device"
default = "default"
query = "audio_sources"

[field.mic.option_labels]
default = "System Default"

[field.mic.option_pictures]
default = "mic-default"
"#;
        let spec = qol_config::contract::parse_spec_str(QUERY_SPEC).unwrap();
        let cases = [
            (
                serde_json::json!({}),
                vec!["default", "alsa_input.foo"],
                vec!["System Default", "Built-in Mic"],
                0usize,
            ),
            (
                serde_json::json!({ "audio": { "mic_device": "gone_device" } }),
                vec!["gone_device", "default", "alsa_input.foo"],
                vec!["gone_device", "System Default", "Built-in Mic"],
                0usize,
            ),
        ];
        for (overrides, expected_options, expected_labels, expected_index) in cases {
            let resolved = qol_config::normalized::resolve_config(&spec, &overrides).unwrap();
            let mut rows = rows_from_resolved(&resolved, 0);
            assert_eq!(runtime_query_names(&rows), ["audio_sources"]);
            apply_query(
                &mut rows,
                "audio_sources",
                Ok(serde_json::json!([
                    {
                        "value": "alsa_input.foo",
                        "label": "Built-in Mic",
                        "accent": { "red": 130, "green": 170, "blue": 255 },
                        "picture": "usb-mic"
                    }
                ])),
            );
            match &rows[0].control {
                RowControl::Select { options, index, .. } => {
                    assert_eq!(
                        options
                            .iter()
                            .map(|option| option.value.as_str())
                            .collect::<Vec<_>>(),
                        expected_options,
                        "overrides: {overrides}"
                    );
                    assert_eq!(
                        options
                            .iter()
                            .map(|option| option.label.as_str())
                            .collect::<Vec<_>>(),
                        expected_labels,
                        "overrides: {overrides}"
                    );
                    let dynamic = options
                        .iter()
                        .find(|option| option.value == "alsa_input.foo")
                        .unwrap();
                    assert_eq!(dynamic.accent, Some(0x82aaff));
                    let seeded = options
                        .iter()
                        .find(|option| option.value == "default")
                        .unwrap();
                    assert_eq!(seeded.picture.as_deref(), Some("mic-default"));
                    assert_eq!(dynamic.picture.as_deref(), Some("usb-mic"));
                    assert_eq!(*index, expected_index, "overrides: {overrides}");
                }
                other => panic!("expected select, got {other:?}"),
            }
        }
    }

    #[test]
    fn dynamic_option_accents_accept_only_complete_rgb_bytes() {
        let cases = [
            (
                serde_json::json!({"accent": {"red": 130, "green": 170, "blue": 255}}),
                Some(0x82aaff),
            ),
            (
                serde_json::json!({"accent": {"red": 256, "green": 170, "blue": 255}}),
                None,
            ),
            (
                serde_json::json!({"accent": {"red": 130, "green": 170}}),
                None,
            ),
            (serde_json::json!({"accent": "accent"}), None),
            (serde_json::json!({}), None),
        ];
        for (input, expected) in cases {
            assert_eq!(option_accent(&input), expected, "input: {input}");
        }
    }

    #[test]
    fn option_pictures_reject_unknown_specs() {
        let cases = [
            (
                serde_json::json!({"value": "usb", "picture": "usb-mic"}),
                Some("usb-mic"),
            ),
            (serde_json::json!({"value": "usb", "picture": "nope"}), None),
            (serde_json::json!({"value": "usb", "picture": 7}), None),
            (serde_json::json!({"value": "usb"}), None),
        ];
        for (input, expected) in cases {
            let options = options_from_value(&serde_json::json!([input.clone()]));
            assert_eq!(options[0].picture.as_deref(), expected, "input: {input}");
        }
    }

    #[test]
    fn query_options_are_deferred_from_initial_row_creation() {
        const QUERY_SPEC: &str = r#"
schema_version = 1

[field.mic]
type = "select"
config_key = "audio.mic_device"
label = "Mic Device"
default = "default"
query = "audio_sources"
"#;
        let spec = qol_config::contract::parse_spec_str(QUERY_SPEC).unwrap();
        let resolved =
            qol_config::normalized::resolve_config(&spec, &serde_json::json!({})).unwrap();

        let rows = rows_from_resolved(&resolved, 0);

        match &rows[0].control {
            RowControl::Select { options, .. } => {
                assert_eq!(options, &[option("default", "default")])
            }
            other => panic!("expected select, got {other:?}"),
        }
        assert_eq!(runtime_query_names(&rows), ["audio_sources"]);
    }

    #[test]
    fn query_multi_select_merges_dynamic_and_stale_selected_options() {
        const QUERY_SPEC: &str = r#"
schema_version = 1

[field.devices]
type = "string_array"
config_key = "managed_devices"
label = "Managed devices"
default = []
query = "managed_device_options"
"#;
        let spec = qol_config::contract::parse_spec_str(QUERY_SPEC).unwrap();
        let resolved = qol_config::normalized::resolve_config(
            &spec,
            &serde_json::json!({ "managed_devices": ["AA:00", "AA:02"] }),
        )
        .unwrap();
        let mut rows = rows_from_resolved(&resolved, 0);
        assert_eq!(runtime_query_names(&rows), ["managed_device_options"]);
        apply_query(
            &mut rows,
            "managed_device_options",
            Ok(serde_json::json!([
                { "value": "AA:01", "label": "Headphones · AA:01" },
                { "value": "AA:02", "label": "Keyboard · AA:02" }
            ])),
        );

        match &rows[0].control {
            RowControl::MultiSelect {
                options, selected, ..
            } => {
                assert_eq!(
                    options,
                    &[
                        option("AA:00", "AA:00"),
                        option("AA:01", "Headphones · AA:01"),
                        option("AA:02", "Keyboard · AA:02")
                    ]
                );
                assert_eq!(selected, &[true, false, true]);
            }
            other => panic!("expected multi select, got {other:?}"),
        }
    }

    const LIVE_SELECT_SPEC: &str = r#"
schema_version = 1

[field.output]
type = "select"
config_key = "output.device"
label = "Sound output"
default = "default"
query = "outputs"
active_query = "output_status"
active_value_from = "applied"

[field.output.option_labels]
default = "System Default"
"#;

    fn live_select_rows() -> Vec<Row> {
        let spec = qol_config::contract::parse_spec_str(LIVE_SELECT_SPEC).unwrap();
        let resolved =
            qol_config::normalized::resolve_config(&spec, &serde_json::json!({})).unwrap();
        rows_from_resolved(&resolved, 0)
    }

    fn live_select_displayed(rows: &[Row]) -> String {
        match &rows[0].control {
            RowControl::Select { options, index, .. } => options[*index].value.clone(),
            other => panic!("expected select, got {other:?}"),
        }
    }

    #[test]
    fn live_select_answers_move_the_displayed_option_but_keep_the_saved_value() {
        let mut rows = live_select_rows();
        assert_eq!(runtime_query_names(&rows), ["output_status", "outputs"]);
        apply_query(
            &mut rows,
            "output_status",
            Ok(serde_json::json!({ "applied": "speaker" })),
        );
        match &rows[0].control {
            RowControl::Select {
                options,
                index,
                live,
                ..
            } => {
                assert_eq!(options[*index].value, "speaker");
                assert_eq!(
                    live.as_ref().map(|live| live.saved.as_str()),
                    Some("default")
                );
            }
            other => panic!("expected select, got {other:?}"),
        }
        assert_eq!(
            merged_config(&serde_json::json!({}), &rows),
            serde_json::json!({ "output": { "device": "default" } }),
            "a live move must never overwrite the saved value"
        );
    }

    #[test]
    fn live_select_answers_insert_an_unknown_value_and_select_it() {
        let mut rows = live_select_rows();
        apply_query(
            &mut rows,
            "output_status",
            Ok(serde_json::json!({ "applied": "alsa_output.usb_headset" })),
        );
        match &rows[0].control {
            RowControl::Select { options, index, .. } => {
                assert_eq!(*index, 0, "an unknown live value joins the front");
                assert_eq!(options[*index].value, "alsa_output.usb_headset");
                assert_eq!(options[*index].label, "alsa_output.usb_headset");
            }
            other => panic!("expected select, got {other:?}"),
        }
    }

    #[test]
    fn a_null_value_takes_its_reason_from_the_answers_unavailable_object() {
        let answer = serde_json::json!({
            "enabled": null,
            "speed": 15,
            "tap_to_click": null,
            "unavailable": { "enabled": "macOS has no switch for the touchpad.", "speed": "stale" },
        });
        let cases = [
            (
                Some("enabled"),
                Some("macOS has no switch for the touchpad."),
            ),
            (Some("speed"), None),
            (Some("tap_to_click"), None),
            (Some("missing"), None),
            (None, None),
        ];
        for (path, reason) in cases {
            assert_eq!(absent_reason(&answer, path), reason, "{path:?}");
        }
    }

    #[test]
    fn null_and_failed_live_select_answers_leave_the_displayed_option_alone() {
        let cases = [
            Ok(serde_json::json!({ "applied": null })),
            Ok(serde_json::json!({ "applied": 42 })),
            Ok(serde_json::json!({})),
            Err("unavailable".to_string()),
        ];
        for result in cases {
            let mut rows = live_select_rows();
            let label = format!("{result:?}");
            apply_query(&mut rows, "output_status", result);
            assert_eq!(live_select_displayed(&rows), "default", "result: {label}");
        }
    }

    #[test]
    fn option_query_answers_after_a_live_move_keep_the_live_option() {
        let mut rows = live_select_rows();
        apply_query(
            &mut rows,
            "output_status",
            Ok(serde_json::json!({ "applied": "alsa_output.usb_headset" })),
        );
        apply_query(
            &mut rows,
            "outputs",
            Ok(serde_json::json!([
                { "value": "default", "label": "System Default" },
                { "value": "alsa_output.usb_headset", "label": "USB Headset" }
            ])),
        );
        assert_eq!(live_select_displayed(&rows), "alsa_output.usb_headset");
        match &rows[0].control {
            RowControl::Select {
                options,
                index,
                live,
                ..
            } => {
                assert_eq!(
                    options[*index].value, "alsa_output.usb_headset",
                    "an options answer must re-find the live option"
                );
                assert_eq!(
                    live.as_ref().map(|live| live.saved.as_str()),
                    Some("default")
                );
            }
            other => panic!("expected select, got {other:?}"),
        }
    }

    #[test]
    fn select_without_active_query_ignores_other_queries() {
        const PLAIN_SPEC: &str = r#"
schema_version = 1

[field.mode]
type = "select"
config_key = "mode"
label = "Mode"
default = "compact"
options = ["compact", "wide"]
query = "modes"
"#;
        let spec = qol_config::contract::parse_spec_str(PLAIN_SPEC).unwrap();
        let resolved =
            qol_config::normalized::resolve_config(&spec, &serde_json::json!({})).unwrap();
        let mut rows = rows_from_resolved(&resolved, 0);
        assert_eq!(runtime_query_names(&rows), ["modes"]);
        apply_query(
            &mut rows,
            "output_status",
            Ok(serde_json::json!({ "applied": "wide" })),
        );
        assert_eq!(live_select_displayed(&rows), "compact");
        assert_eq!(
            merged_config(&serde_json::json!({}), &rows),
            serde_json::json!({ "mode": "compact" })
        );
    }

    #[test]
    fn merged_config_preserves_fields_without_rows() {
        let base = serde_json::json!({
            "action_mode": "hold_to_switch",
            "display": { "card_background_color": "aabbcc", "max_columns": 6 }
        });
        let rows = vec![
            Row {
                id: "action_mode".into(),
                section_id: None,
                section_label: None,
                label: "Action Mode".into(),
                description: None,
                placeholder: None,
                variant: None,
                config_key: "action_mode".into(),
                default: FieldDefault::Boolean(false),
                stream: None,
                action: None,
                visibility: None,
                source: 0,
                control: RowControl::Select {
                    options: vec![option("hold_to_switch", "Hold"), option("sticky", "Sticky")],
                    index: 1,
                    dynamic: None,
                    live: None,
                },
            },
            Row {
                id: "max_columns".into(),
                section_id: None,
                section_label: None,
                label: "Max Columns".into(),
                description: None,
                placeholder: None,
                variant: None,
                config_key: "display.max_columns".into(),
                default: FieldDefault::Boolean(false),
                stream: None,
                action: None,
                visibility: None,
                source: 0,
                control: RowControl::Number {
                    value: 4.0,
                    min: None,
                    max: None,
                    step: Some(1.0),
                    live: None,
                    level: None,
                    unit: None,
                },
            },
        ];
        assert_eq!(
            merged_config(&base, &rows),
            serde_json::json!({
                "action_mode": "sticky",
                "display": { "card_background_color": "aabbcc", "max_columns": 4 }
            })
        );
    }

    #[test]
    fn removing_a_string_array_entry_puts_the_shortened_array_under_its_config_key() {
        let spec = qol_config::contract::parse_spec_str(
            r#"
schema_version = 1

[field.excluded_apps]
type = "string_array"
label = "Excluded apps"
default = ["a", "b", "c"]
"#,
        )
        .unwrap();
        let resolved =
            qol_config::normalized::resolve_config(&spec, &serde_json::json!({})).unwrap();
        let mut rows = rows_from_resolved(&resolved, 0);
        assert!(matches!(
            &rows[0].control,
            RowControl::TextList(values) if values == &["a".to_string(), "b".to_string(), "c".to_string()]
        ));
        let cases: &[(&str, &[&str])] = &[
            ("remove-first", &["b", "c"]),
            ("remove-middle", &["a", "c"]),
            ("remove-last", &["a", "b"]),
            ("remove-only", &[]),
        ];
        let base = serde_json::json!({ "excluded_apps": ["a", "b", "c"] });
        for (name, remaining) in cases {
            let shortened: Vec<String> = remaining.iter().map(|value| value.to_string()).collect();
            rows[0].control = RowControl::TextList(shortened.clone());
            let merged = merged_config(&base, &rows);
            let expected: Vec<serde_json::Value> = remaining
                .iter()
                .map(|value| serde_json::Value::String(value.to_string()))
                .collect();
            assert_eq!(
                merged,
                serde_json::json!({ "excluded_apps": expected }),
                "case `{name}` merged config"
            );
            let body = serde_json::to_string(&merged).unwrap();
            let roundtrip: serde_json::Value = serde_json::from_str(&body).unwrap();
            assert_eq!(roundtrip, merged, "case `{name}` PUT body roundtrip");
        }
    }

    const LIVE_NUMBER_SPEC: &str = r#"
schema_version = 1

[field.volume]
type = "number"
label = "Volume"
default = 0
min = 0
max = 100
step = 5
variant = "slider"
action = "set_volume"
active_query = "volume"
active_value_from = "volume"
"#;

    fn live_number_rows() -> Vec<Row> {
        let spec = qol_config::contract::parse_spec_str(LIVE_NUMBER_SPEC).unwrap();
        let resolved =
            qol_config::normalized::resolve_config(&spec, &serde_json::json!({})).unwrap();
        rows_from_resolved(&resolved, 0)
    }

    fn live_number_value(rows: &[Row]) -> f64 {
        match &rows[0].control {
            RowControl::Number { value, .. } => *value,
            other => panic!("expected number, got {other:?}"),
        }
    }

    #[test]
    fn a_live_number_follows_its_query_and_is_never_saved() {
        let mut rows = live_number_rows();
        assert_eq!(runtime_query_names(&rows), ["volume"]);
        apply_query(&mut rows, "volume", Ok(serde_json::json!({ "volume": 35 })));
        assert_eq!(live_number_value(&rows), 35.0);
        assert_eq!(
            merged_config(&serde_json::json!({}), &rows),
            serde_json::json!({}),
            "a live number is set through its action, never written to the config"
        );
    }

    #[test]
    fn a_missing_or_failed_live_number_answer_keeps_the_last_value() {
        let mut rows = live_number_rows();
        apply_query(&mut rows, "volume", Ok(serde_json::json!({ "volume": 35 })));
        for answer in [
            Ok(serde_json::json!({ "volume": null })),
            Ok(serde_json::json!({})),
            Err("the daemon is not running".to_string()),
        ] {
            apply_query(&mut rows, "volume", answer);
            assert_eq!(live_number_value(&rows), 35.0);
        }
    }

    #[test]
    fn a_live_number_being_changed_is_not_snapped_back_by_a_stale_answer() {
        let mut rows = live_number_rows();
        apply_query(&mut rows, "volume", Ok(serde_json::json!({ "volume": 35 })));
        if let RowControl::Number { value, .. } = &mut rows[0].control {
            *value = 60.0;
        }
        apply_runtime_query(
            &mut rows,
            0,
            "volume",
            Ok(serde_json::json!({ "volume": 35 })),
            &|index, id| index == 0 && id == "volume",
        );
        assert_eq!(live_number_value(&rows), 60.0);
        apply_query(&mut rows, "volume", Ok(serde_json::json!({ "volume": 60 })));
        assert_eq!(live_number_value(&rows), 60.0);
    }

    const LEVEL_NUMBER_SPEC: &str = r#"
schema_version = 1

[field.volume]
type = "number"
label = "Volume"
default = 0
min = 0
max = 100
step = 5
variant = "slider"
action = "set_volume"
active_query = "volume"
active_value_from = "volume"
level_query = "levels"
level_value_from = "output"
"#;

    fn level_number_rows() -> Vec<Row> {
        let spec = qol_config::contract::parse_spec_str(LEVEL_NUMBER_SPEC).unwrap();
        let resolved =
            qol_config::normalized::resolve_config(&spec, &serde_json::json!({})).unwrap();
        rows_from_resolved(&resolved, 0)
    }

    fn level_of(rows: &[Row]) -> f32 {
        match &rows[0].control {
            RowControl::Number {
                level: Some(level), ..
            } => level.value,
            other => panic!("expected a level number, got {other:?}"),
        }
    }

    #[test]
    fn a_level_parse_clamps_and_reads_missing_as_silence() {
        let cases = [
            (Ok(serde_json::json!({ "output": 0.42 })), 0.42),
            (Ok(serde_json::json!({ "output": 1.7 })), 1.0),
            (Ok(serde_json::json!({ "output": -0.3 })), 0.0),
            (Ok(serde_json::json!({ "output": null })), 0.0),
            (Ok(serde_json::json!({ "input": 0.9 })), 0.0),
            (Ok(serde_json::json!({ "output": "loud" })), 0.0),
            (Err("the daemon is not running".to_string()), 0.0),
        ];
        for (answer, expected) in cases {
            assert_eq!(parse_level(&answer, Some("output")), expected, "{answer:?}");
        }
    }

    #[test]
    fn the_level_query_is_polled_apart_from_the_runtime_queries() {
        let rows = level_number_rows();
        assert_eq!(runtime_query_names(&rows), ["volume"]);
        assert_eq!(level_query_names(&rows), ["levels"]);
        assert!(level_query_names(&live_number_rows()).is_empty());
    }

    #[test]
    fn a_level_answer_lights_only_its_own_row_and_source() {
        let mut rows = level_number_rows();
        let levels = Ok(serde_json::json!({ "output": 0.5, "input": 0.2 }));
        assert!(!apply_level_query(&mut rows, 1, "levels", &levels));
        assert!(!apply_level_query(&mut rows, 0, "volume", &levels));
        assert_eq!(level_of(&rows), 0.0);
        assert!(apply_level_query(&mut rows, 0, "levels", &levels));
        assert_eq!(level_of(&rows), 0.5);
        assert!(!apply_level_query(&mut rows, 0, "levels", &levels));
        assert!(apply_level_query(
            &mut rows,
            0,
            "levels",
            &Ok(serde_json::json!({}))
        ));
        assert_eq!(level_of(&rows), 0.0);
    }

    #[test]
    fn number_value_json_emits_integers_for_whole_values() {
        let cases = [
            (6.0, serde_json::json!(6)),
            (0.0, serde_json::json!(0)),
            (-4.0, serde_json::json!(-4)),
            (1.5, serde_json::json!(1.5)),
        ];
        for (value, expected) in cases {
            let control = RowControl::Number {
                value,
                min: None,
                max: None,
                step: Some(1.0),
                live: None,
                level: None,
                unit: None,
            };
            assert_eq!(row_value_json(&control), Some(expected), "value: {value}");
        }
    }

    #[test]
    fn color_value_json_keeps_the_stored_string() {
        let control = RowControl::Color("#202322".into());
        assert_eq!(row_value_json(&control), Some(serde_json::json!("#202322")));
    }

    #[test]
    fn multi_select_value_json_preserves_option_order() {
        let control = RowControl::MultiSelect {
            options: vec![
                option("mic", "Microphone"),
                option("system", "System Audio"),
            ],
            selected: vec![false, true],
            dynamic: None,
        };
        assert_eq!(
            row_value_json(&control),
            Some(serde_json::json!(["system"]))
        );
    }

    #[test]
    fn list_items_preserve_supported_status_metadata() {
        let items = list_items(
            &serde_json::json!({
                "items": [
                    { "name": "a", "accent": "success", "badge": "Connected", "badge_tone": "success" },
                    { "name": "b", "accent": "accent", "badge": "Paired" },
                    { "name": "c", "accent": "unknown", "badge": "", "badge_tone": 42 }
                ]
            }),
            "{name}",
            None,
        );
        let cases = [
            (
                Some(StatusTone::Success),
                Some("Connected"),
                Some(StatusTone::Success),
                StatusTone::Success,
            ),
            (
                Some(StatusTone::Accent),
                Some("Paired"),
                None,
                StatusTone::Accent,
            ),
            (None, None, None, StatusTone::Muted),
        ];
        for (item, (accent, badge, badge_tone, effective_tone)) in items.iter().zip(cases) {
            assert_eq!(
                (
                    item.accent,
                    item.badge.as_deref(),
                    item.badge_tone,
                    item.effective_badge_tone(),
                ),
                (accent, badge, badge_tone, effective_tone),
                "item: {}",
                item.label
            );
        }
    }

    #[test]
    fn runtime_queries_update_action_state_and_list_rows() {
        const RUNTIME_SPEC: &str = r#"
schema_version = 1

[field.search]
type = "action"
label = "Start search"
action = "start_search"
active_label = "Stop search"
active_action = "stop_search"
active_query = "search_status"
active_value_from = "searching"

[field.devices]
type = "list"
label = "Bluetooth devices"
query = "devices"
active_query = "search_status"
active_value_from = "searching"
active_label = "LIVE"
row_label = "{name}"
row_subtitle = "{detail}"
empty_message = "No devices."

[[field.devices.row_actions]]
action = "connect_device"
label = "Connect"
when = "can_connect"
input = { address = "{address}" }

[[field.devices.row_actions]]
action = "disconnect_device"
label = "Disconnect"
when = "can_disconnect"
input = { address = "{address}" }

[[field.devices.row_actions]]
action = "remove_device"
label = "Remove"
when = "can_remove"
input = { address = "{address}" }
"#;
        let spec = qol_config::contract::parse_spec_str(RUNTIME_SPEC).unwrap();
        let resolved =
            qol_config::normalized::resolve_config(&spec, &serde_json::json!({})).unwrap();
        let mut rows = rows_from_resolved(&resolved, 0);
        assert_eq!(runtime_query_names(&rows), ["devices", "search_status"]);
        assert!(matches!(
            &rows[1].control,
            RowControl::List { empty_message: Some(message), items, .. }
                if message == "No devices." && items.is_empty()
        ));

        apply_query(
            &mut rows,
            "search_status",
            Ok(serde_json::json!({ "searching": true })),
        );
        apply_query(
            &mut rows,
            "devices",
            Ok(serde_json::json!({
                "items": [
                    {
                        "address": "AA:00",
                        "name": "Keyboard",
                        "detail": "Paired · Connected",
                        "can_connect": false,
                        "can_disconnect": true,
                        "can_remove": true
                    },
                    {
                        "address": "AA:01",
                        "name": "Headphones",
                        "detail": "Discovered",
                        "can_connect": true,
                        "can_disconnect": false,
                        "can_remove": false
                    }
                ]
            })),
        );

        assert!(matches!(
            rows[0].control,
            RowControl::Action { active: true, .. }
        ));
        match &rows[1].control {
            RowControl::List {
                actions,
                items,
                active,
                ..
            } => {
                assert_eq!(items.len(), 2);
                assert!(*active);
                assert_eq!(items[0].label, "Keyboard");
                assert_eq!(items[0].subtitle.as_deref(), Some("Paired · Connected"));
                assert_eq!(items[1].label, "Headphones");
                let connected =
                    primary_list_item_action(actions, &items[0]).expect("connected device action");
                assert_eq!(connected.action, "disconnect_device");
                assert_eq!(connected.label, "Disconnect");
                assert_eq!(connected.input, serde_json::json!({ "address": "AA:00" }));
                assert_eq!(
                    list_item_actions(actions, &items[0])
                        .into_iter()
                        .map(|action| action.action)
                        .collect::<Vec<_>>(),
                    ["disconnect_device", "remove_device"]
                );
                let disconnected = primary_list_item_action(actions, &items[1])
                    .expect("disconnected device action");
                assert_eq!(disconnected.action, "connect_device");
                assert_eq!(disconnected.label, "Connect");
                assert_eq!(
                    disconnected.input,
                    serde_json::json!({ "address": "AA:01" })
                );
                let mut item = items[1].clone();
                item.error = Some("previous failure".into());
                assert_eq!(
                    begin_list_item_action(&mut item, disconnected.clone()),
                    Some(disconnected.clone())
                );
                assert!(item.pending);
                assert_eq!(item.error, None);
                assert_eq!(begin_list_item_action(&mut item, disconnected), None);
            }
            other => panic!("expected list, got {other:?}"),
        }
    }

    #[test]
    fn slider_hold_survives_a_mismatched_refresh_inside_the_safety_window() {
        let mut rows = slider_rows();
        insert_slider_hold(
            &mut rows,
            42.0,
            Some(42.0),
            std::time::Instant::now() + std::time::Duration::from_secs(10),
        );
        apply_query(
            &mut rows,
            "volumes",
            Ok(serde_json::json!({
                "items": [
                    { "id": "kbd", "name": "Keyboard", "volume": 10 },
                    { "id": "speaker", "name": "Speaker" }
                ]
            })),
        );
        let RowControl::List { slider, items, .. } = &rows[0].control else {
            unreachable!();
        };
        let slider = slider.as_ref().unwrap();
        assert_eq!(
            list_slider_value(&slider.spec, &slider.values, &items[0]),
            42.0,
            "a stale echo inside the safety window must keep the hold"
        );
        assert!(slider.values.contains_key("kbd"));
    }

    #[test]
    fn slider_hold_drops_when_the_query_echoes_the_dispatched_value() {
        let mut rows = slider_rows();
        insert_slider_hold(
            &mut rows,
            42.0,
            Some(42.0),
            std::time::Instant::now() + std::time::Duration::from_secs(10),
        );
        apply_query(
            &mut rows,
            "volumes",
            Ok(serde_json::json!({
                "items": [
                    { "id": "kbd", "name": "Keyboard", "volume": 42 },
                    { "id": "speaker", "name": "Speaker" }
                ]
            })),
        );
        let RowControl::List { slider, items, .. } = &rows[0].control else {
            unreachable!();
        };
        let slider = slider.as_ref().unwrap();
        assert!(
            slider.values.is_empty(),
            "an echo of the dispatched value confirms the write and drops the hold"
        );
        assert_eq!(
            list_slider_value(&slider.spec, &slider.values, &items[0]),
            42.0,
            "the slider falls back to the echoed query truth"
        );
    }

    #[test]
    fn slider_hold_drops_after_the_safety_timeout() {
        let mut rows = slider_rows();
        insert_slider_hold(
            &mut rows,
            42.0,
            Some(42.0),
            std::time::Instant::now() - std::time::Duration::from_secs(1),
        );
        apply_query(
            &mut rows,
            "volumes",
            Ok(serde_json::json!({
                "items": [
                    { "id": "kbd", "name": "Keyboard", "volume": 10 },
                    { "id": "speaker", "name": "Speaker" }
                ]
            })),
        );
        let RowControl::List { slider, items, .. } = &rows[0].control else {
            unreachable!();
        };
        let slider = slider.as_ref().unwrap();
        assert!(
            slider.values.is_empty(),
            "a hold past the safety timeout must drop even without an echo"
        );
        assert_eq!(
            list_slider_value(&slider.spec, &slider.values, &items[0]),
            10.0
        );
    }

    #[test]
    fn slider_hold_survives_refresh_while_the_item_is_protected() {
        let mut rows = slider_rows();
        insert_slider_hold(
            &mut rows,
            42.0,
            Some(42.0),
            std::time::Instant::now() + std::time::Duration::from_secs(10),
        );
        apply_runtime_query(
            &mut rows,
            0,
            "volumes",
            Ok(serde_json::json!({
                "items": [
                    { "id": "kbd", "name": "Keyboard", "volume": 42 },
                    { "id": "speaker", "name": "Speaker" }
                ]
            })),
            &|index, id| index == 0 && id == "kbd",
        );
        let RowControl::List { slider, items, .. } = &rows[0].control else {
            unreachable!();
        };
        let slider = slider.as_ref().unwrap();
        assert!(
            slider.values.contains_key("kbd"),
            "a dragging or pending item keeps its hold even when the query echoes"
        );
        assert_eq!(
            list_slider_value(&slider.spec, &slider.values, &items[0]),
            42.0
        );
    }

    #[test]
    fn clearing_a_slider_hold_on_error_falls_back_to_query_truth() {
        let mut rows = slider_rows();
        insert_slider_hold(
            &mut rows,
            42.0,
            None,
            std::time::Instant::now() + std::time::Duration::from_secs(10),
        );
        clear_slider_hold(&mut rows, 0, "kbd");
        let RowControl::List { slider, items, .. } = &rows[0].control else {
            unreachable!();
        };
        let slider = slider.as_ref().unwrap();
        assert!(slider.values.is_empty());
        assert_eq!(
            list_slider_value(&slider.spec, &slider.values, &items[0]),
            30.0,
            "after a dispatch error the row must show the query truth"
        );
    }

    fn slider_rows() -> Vec<Row> {
        const SLIDER_SPEC: &str = r#"
schema_version = 1

[field.volumes]
type = "list"
query = "volumes"
row_label = "{name}"

[field.volumes.row_slider]
value_from = "volume"
min = 0
max = 100
step = 5
action = "set_volume"
input = { id = "{id}", value = "{value}" }
"#;
        let spec = qol_config::contract::parse_spec_str(SLIDER_SPEC).unwrap();
        let resolved =
            qol_config::normalized::resolve_config(&spec, &serde_json::json!({})).unwrap();
        let mut rows = rows_from_resolved(&resolved, 0);
        apply_query(
            &mut rows,
            "volumes",
            Ok(serde_json::json!({
                "items": [
                    { "id": "kbd", "name": "Keyboard", "volume": 30 },
                    { "id": "speaker", "name": "Speaker" }
                ]
            })),
        );
        rows
    }

    fn insert_slider_hold(
        rows: &mut [Row],
        value: f64,
        dispatched: Option<f64>,
        until: std::time::Instant,
    ) {
        let RowControl::List { slider, .. } = &mut rows[0].control else {
            unreachable!();
        };
        slider.as_mut().unwrap().values.insert(
            "kbd".into(),
            SliderHold {
                value,
                dispatched,
                until,
            },
        );
    }

    #[test]
    fn status_rows_hide_while_the_value_is_listed_in_hide_values() {
        const STATUS_SPEC: &str = r#"
schema_version = 1

[field.night]
type = "status"
query = "night_mode"
value_from = "state"
hide_values = ["active", "inactive"]
"#;
        let spec = qol_config::contract::parse_spec_str(STATUS_SPEC).unwrap();
        let resolved =
            qol_config::normalized::resolve_config(&spec, &serde_json::json!({})).unwrap();
        let mut rows = rows_from_resolved(&resolved, 0);
        assert!(!row_is_visible(&rows, 0));

        apply_query(
            &mut rows,
            "night_mode",
            Ok(serde_json::json!({ "state": "inactive" })),
        );
        assert!(!row_is_visible(&rows, 0));

        apply_query(
            &mut rows,
            "night_mode",
            Ok(serde_json::json!({ "state": "conflict" })),
        );
        assert!(row_is_visible(&rows, 0));

        apply_query(
            &mut rows,
            "night_mode",
            Ok(serde_json::json!({ "state": "active" })),
        );
        assert!(!row_is_visible(&rows, 0));

        apply_query(&mut rows, "night_mode", Err("unavailable".into()));
        assert!(row_is_visible(&rows, 0));
    }

    #[test]
    fn runtime_status_rows_map_labels_and_tones() {
        const STATUS_SPEC: &str = r#"
schema_version = 1

[field.theme]
type = "status"
query = "theme_status"
value_from = "scheme"
label_map = { light = "Light", dark = "Dark" }
tone_map = { light = "muted", dark = "accent" }
"#;
        let spec = qol_config::contract::parse_spec_str(STATUS_SPEC).unwrap();
        let resolved =
            qol_config::normalized::resolve_config(&spec, &serde_json::json!({})).unwrap();
        let mut rows = rows_from_resolved(&resolved, 0);
        assert_eq!(runtime_query_names(&rows), ["theme_status"]);

        apply_query(
            &mut rows,
            "theme_status",
            Ok(serde_json::json!({ "scheme": "dark" })),
        );
        assert!(matches!(
            &rows[0].control,
            RowControl::Status {
                label: Some(label),
                tone: StatusTone::Accent,
                error: None,
                ..
            } if label == "Dark"
        ));

        apply_query(&mut rows, "theme_status", Err("unavailable".into()));
        assert!(matches!(
            &rows[0].control,
            RowControl::Status {
                error: Some(error),
                ..
            } if error == "unavailable"
        ));
    }

    #[test]
    fn runtime_rows_are_not_written_into_plugin_config() {
        let rows = vec![Row {
            id: "search".into(),
            section_id: None,
            section_label: None,
            label: "Start search".into(),
            description: None,
            placeholder: None,
            variant: None,
            config_key: "search".into(),
            default: FieldDefault::Boolean(false),
            stream: None,
            action: None,
            visibility: None,
            source: 0,
            control: RowControl::Action {
                action: "start_search".into(),
                active_action: None,
                active_label: None,
                active_query: None,
                active_value_from: None,
                state_labels: std::collections::BTreeMap::new(),
                active: false,
                pending: false,
                error: None,
            },
        }];
        let base = serde_json::json!({ "auto_reconnect": true });
        assert_eq!(merged_config(&base, &rows), base);
    }

    #[test]
    fn set_config_value_creates_nested_paths_and_overwrites() {
        let mut root = serde_json::json!({ "capture": { "pin_border": true } });
        set_config_value(
            &mut root,
            "capture.saved_feedback",
            serde_json::json!("toast"),
        );
        set_config_value(
            &mut root,
            "audio.inputs",
            serde_json::json!(["mic", "system"]),
        );
        assert_eq!(
            root,
            serde_json::json!({
                "capture": { "pin_border": true, "saved_feedback": "toast" },
                "audio": { "inputs": ["mic", "system"] }
            })
        );
    }

    #[test]
    fn unsupported_rows_save_their_default_so_other_edits_still_persist() {
        let spec = qol_config::contract::parse_spec_str(
            r#"
schema_version = 1

[field.enabled]
type = "boolean"
config_key = "enabled"
default = false

[field.mode]
type = "boolean"
config_key = "mode"
default = true
"#,
        )
        .unwrap();
        let stored = serde_json::json!({ "enabled": false, "mode": "yes" });
        let resolved = qol_config::normalized::resolve_config(&spec, &stored).unwrap();
        let mut rows = rows_from_resolved(&resolved, 0);
        assert!(
            matches!(rows[1].control, RowControl::Unsupported { .. }),
            "the stored \"yes\" keeps the mode row unsupported for this session"
        );
        let RowControl::Toggle(enabled) = &mut rows[0].control else {
            panic!("expected enabled toggle");
        };
        *enabled = true;
        assert_eq!(
            merged_config(&stored, &rows),
            serde_json::json!({ "enabled": true, "mode": true }),
            "the unsupported row falls back to its contract default so the save is accepted"
        );
    }

    #[test]
    fn every_contract_field_produces_a_row() {
        let plugins_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins");
        let mut contracts = Vec::new();
        for entry in std::fs::read_dir(&plugins_root).expect("plugins directory") {
            let plugin_dir = entry.expect("plugin entry").path();
            let contract_path = plugin_dir.join("qol-config.toml");
            if !contract_path.is_file() {
                continue;
            }
            let plugin = plugin_dir
                .file_name()
                .and_then(|name| name.to_str())
                .expect("plugin name")
                .to_string();
            let spec = qol_config::contract::parse_spec(&contract_path)
                .unwrap_or_else(|error| panic!("{plugin}: {error:?}"));
            contracts.push((plugin, spec));
        }
        assert_eq!(contracts.len(), 23, "expected 23 plugin contracts");
        let mut unsupported = Vec::new();
        for (plugin, spec) in &contracts {
            let resolved = qol_config::normalized::resolve_config(spec, &serde_json::json!({}))
                .unwrap_or_else(|errors| panic!("{plugin}: {errors:?}"));
            let shown = resolved.for_this_platform();
            let rows = rows_from_resolved(&resolved, 0);
            let shown_ids = shown
                .fields
                .iter()
                .chain(shown.sections.iter().flat_map(|section| &section.fields))
                .filter(|field| !field.hidden)
                .map(|field| field.id.as_str())
                .collect::<std::collections::BTreeSet<_>>();
            let field_count = shown_ids.len();
            for field in resolved
                .fields
                .iter()
                .chain(resolved.sections.iter().flat_map(|section| &section.fields))
            {
                assert_eq!(
                    rows.iter().any(|row| row.id == field.id),
                    shown_ids.contains(field.id.as_str()),
                    "{plugin}: field {} ({}) must have a row exactly when it is shown on this OS",
                    field.id,
                    field.kind.name()
                );
            }
            assert_eq!(
                rows.len(),
                field_count,
                "{plugin}: {field_count} contract fields must produce exactly {field_count} rows"
            );
            for row in &rows {
                if let RowControl::Unsupported { reason, .. } = &row.control {
                    unsupported.push((plugin.clone(), row.id.clone(), reason.clone()));
                }
            }
        }
        assert!(
            unsupported.is_empty(),
            "every contract field must render, found unsupported rows: {unsupported:?}"
        );
    }

    #[test]
    fn qr_code_rows_encode_the_query_url_and_clear_with_the_payload() {
        let spec = qol_config::contract::parse_spec_str(
            r#"
schema_version = 1

[field.download_qr]
type = "qr_code"
label = "Get the phone app"
query = "connection_info"
value_from = "app_download_url"
"#,
        )
        .unwrap();
        let resolved =
            qol_config::normalized::resolve_config(&spec, &serde_json::json!({})).unwrap();
        let mut rows = rows_from_resolved(&resolved, 0);
        assert_eq!(runtime_query_names(&rows), ["connection_info"]);
        let RowControl::QrCode { url, modules, .. } = &rows[0].control else {
            panic!("expected a qr code row, got {:?}", rows[0].control);
        };
        assert_eq!(url, &None);
        assert!(modules.is_empty());

        apply_query(
            &mut rows,
            "connection_info",
            Ok(serde_json::json!({ "app_download_url": "http://192.168.1.5:45455/app" })),
        );
        let RowControl::QrCode {
            url,
            modules,
            error,
            ..
        } = &rows[0].control
        else {
            panic!("expected a qr code row");
        };
        assert_eq!(url.as_deref(), Some("http://192.168.1.5:45455/app"));
        assert!(!modules.is_empty());
        assert_eq!(error, &None);
        let side = (modules.len() as f64).sqrt() as usize;
        assert_eq!(
            side * side,
            modules.len(),
            "quiet zone keeps the matrix square"
        );

        apply_query(
            &mut rows,
            "connection_info",
            Ok(serde_json::json!({ "hostname": "host" })),
        );
        let RowControl::QrCode { url, modules, .. } = &rows[0].control else {
            panic!("expected a qr code row");
        };
        assert_eq!(url, &None, "a payload without the path clears the code");
        assert!(modules.is_empty());

        apply_query(&mut rows, "connection_info", Err("unavailable".into()));
        let RowControl::QrCode { error, .. } = &rows[0].control else {
            panic!("expected a qr code row");
        };
        assert_eq!(error.as_deref(), Some("unavailable"));

        assert_eq!(
            merged_config(&serde_json::json!({ "other": 1 }), &rows),
            serde_json::json!({ "other": 1 }),
            "qr code rows are display only"
        );
    }

    #[derive(Debug)]
    enum ExpectedControl {
        Toggle(bool),
        Number(f64),
        Text(&'static str),
        SelectValue(&'static str),
        TextList(Vec<&'static str>),
        Color(&'static str),
        Unsupported(&'static str),
    }

    fn coercion_spec(kind: &str) -> String {
        let body = match kind {
            "boolean" => "default = true",
            "number" => "default = 0",
            "string" => "default = \"d\"",
            "select" => "default = \"a\"\noptions = [\"a\", \"b\"]",
            "color" => "default = \"202322\"",
            "string_array" => "default = []",
            "object_array" => "default = []\n\n[field.value.item.fields]\napp = \"string\"",
            "object_map" => "default = { entry = { value = 1 } }",
            _ => panic!("unknown kind {kind}"),
        };
        format!("schema_version = 1\n\n[field.value]\ntype = \"{kind}\"\n{body}\n")
    }

    fn assert_expected_control(rows: &[Row], label: &str, expected: &ExpectedControl) {
        let got = &rows[0].control;
        match (got, expected) {
            (RowControl::Toggle(value), ExpectedControl::Toggle(want)) => {
                assert_eq!(value, want, "{label}");
            }
            (RowControl::Number { value, .. }, ExpectedControl::Number(want)) => {
                assert_eq!(value, want, "{label}");
            }
            (RowControl::Text(value), ExpectedControl::Text(want)) => {
                assert_eq!(value, want, "{label}");
            }
            (RowControl::Select { options, index, .. }, ExpectedControl::SelectValue(want)) => {
                assert_eq!(&options[*index].value, want, "{label}");
            }
            (RowControl::TextList(values), ExpectedControl::TextList(want)) => {
                assert_eq!(
                    values.iter().map(String::as_str).collect::<Vec<_>>(),
                    *want,
                    "{label}"
                );
            }
            (RowControl::Color(value), ExpectedControl::Color(want)) => {
                assert_eq!(value, want, "{label}");
            }
            (RowControl::Unsupported { reason, .. }, ExpectedControl::Unsupported(want_reason)) => {
                assert_eq!(reason, want_reason, "{label}");
            }
            (other, want) => panic!("{label}: expected {want:?}, got {other:?}"),
        }
    }

    #[test]
    fn mismatched_stored_values_coerce_or_stay_unsupported() {
        let cases: Vec<(&str, serde_json::Value, ExpectedControl)> = vec![
            (
                "boolean",
                serde_json::json!("true"),
                ExpectedControl::Toggle(true),
            ),
            (
                "boolean",
                serde_json::json!("false"),
                ExpectedControl::Toggle(false),
            ),
            (
                "boolean",
                serde_json::json!("yes"),
                ExpectedControl::Unsupported("boolean field holds a string"),
            ),
            (
                "boolean",
                serde_json::json!(1),
                ExpectedControl::Toggle(true),
            ),
            (
                "boolean",
                serde_json::json!(0),
                ExpectedControl::Toggle(false),
            ),
            (
                "boolean",
                serde_json::json!(2),
                ExpectedControl::Unsupported("boolean field holds a number"),
            ),
            (
                "boolean",
                serde_json::json!(["a"]),
                ExpectedControl::Unsupported("boolean field holds a string_array"),
            ),
            (
                "boolean",
                serde_json::json!([{ "k": true }]),
                ExpectedControl::Unsupported("boolean field holds an object_array"),
            ),
            (
                "boolean",
                serde_json::json!({ "e": { "v": 1 } }),
                ExpectedControl::Unsupported("boolean field holds an object_map"),
            ),
            (
                "number",
                serde_json::json!("5"),
                ExpectedControl::Number(5.0),
            ),
            (
                "number",
                serde_json::json!("5.5"),
                ExpectedControl::Number(5.5),
            ),
            (
                "number",
                serde_json::json!(" 7 "),
                ExpectedControl::Number(7.0),
            ),
            (
                "number",
                serde_json::json!(""),
                ExpectedControl::Unsupported("number field holds a string"),
            ),
            (
                "number",
                serde_json::json!("abc"),
                ExpectedControl::Unsupported("number field holds a string"),
            ),
            (
                "number",
                serde_json::json!(true),
                ExpectedControl::Unsupported("number field holds a boolean"),
            ),
            (
                "number",
                serde_json::json!(["a"]),
                ExpectedControl::Unsupported("number field holds a string_array"),
            ),
            ("string", serde_json::json!(5), ExpectedControl::Text("5")),
            (
                "string",
                serde_json::json!(5.5),
                ExpectedControl::Text("5.5"),
            ),
            (
                "string",
                serde_json::json!(true),
                ExpectedControl::Text("true"),
            ),
            (
                "string",
                serde_json::json!(["a"]),
                ExpectedControl::Unsupported("string field holds a string_array"),
            ),
            (
                "select",
                serde_json::json!(5),
                ExpectedControl::SelectValue("5"),
            ),
            (
                "select",
                serde_json::json!(true),
                ExpectedControl::SelectValue("true"),
            ),
            (
                "select",
                serde_json::json!(["a"]),
                ExpectedControl::Unsupported("select field holds a string_array"),
            ),
            (
                "color",
                serde_json::json!(46657221),
                ExpectedControl::Color("46657221"),
            ),
            (
                "color",
                serde_json::json!(true),
                ExpectedControl::Color("true"),
            ),
            (
                "color",
                serde_json::json!(["a"]),
                ExpectedControl::Unsupported("color field holds a string_array"),
            ),
            (
                "string_array",
                serde_json::json!("foo"),
                ExpectedControl::TextList(vec!["foo"]),
            ),
            (
                "string_array",
                serde_json::json!(5),
                ExpectedControl::Unsupported("string_array field holds a number"),
            ),
            (
                "string_array",
                serde_json::json!(true),
                ExpectedControl::Unsupported("string_array field holds a boolean"),
            ),
            (
                "string_array",
                serde_json::json!([{ "k": true }]),
                ExpectedControl::Unsupported("string_array field holds an object_array"),
            ),
            (
                "object_array",
                serde_json::json!("x"),
                ExpectedControl::Unsupported("object_array field holds a string"),
            ),
            (
                "object_array",
                serde_json::json!(5),
                ExpectedControl::Unsupported("object_array field holds a number"),
            ),
            (
                "object_array",
                serde_json::json!(["a"]),
                ExpectedControl::Unsupported("object_array field holds a string_array"),
            ),
            (
                "object_map",
                serde_json::json!("x"),
                ExpectedControl::Unsupported("object_map field holds a string"),
            ),
            (
                "object_map",
                serde_json::json!(5),
                ExpectedControl::Unsupported("object_map field holds a number"),
            ),
            (
                "object_map",
                serde_json::json!(["a"]),
                ExpectedControl::Unsupported("object_map field holds a string_array"),
            ),
            (
                "object_map",
                serde_json::json!(true),
                ExpectedControl::Unsupported("object_map field holds a boolean"),
            ),
        ];
        for (kind, overrides, expected) in cases {
            let label = format!("{kind} override {overrides}");
            let spec = qol_config::contract::parse_spec_str(&coercion_spec(kind)).unwrap();
            let resolved = qol_config::normalized::resolve_config(
                &spec,
                &serde_json::json!({ "value": overrides }),
            )
            .unwrap_or_else(|errors| panic!("{label}: {errors:?}"));
            let rows = rows_from_resolved(&resolved, 0);
            assert_eq!(rows.len(), 1, "{label}");
            assert_expected_control(&rows, &label, &expected);
        }
    }

    #[test]
    fn stream_rows_report_streams_and_actions_from_the_contract() {
        const STREAM_SPEC: &str = r##"
schema_version = 1

[field.live_color]
type = "color"
config_key = "live_color_hex"
label = "Color"
default = "#FFFFFF"
stream = "live_color"
action = "set_color_main"

[field.live_brightness]
type = "number"
config_key = "live_brightness"
label = "Brightness"
default = 100
min = 1
max = 100
step = 1
variant = "slider"
stream = "live_color"
action = "set_brightness_main"

[field.plain]
type = "number"
config_key = "plain"
label = "Plain"
default = 5
"##;
        let spec = qol_config::contract::parse_spec_str(STREAM_SPEC).unwrap();
        let resolved =
            qol_config::normalized::resolve_config(&spec, &serde_json::json!({})).unwrap();
        let rows = rows_from_resolved(&resolved, 0);

        assert!(row_streams(&rows, 0));
        assert_eq!(row_action(&rows, 0).as_deref(), Some("set_color_main"));
        assert!(row_streams(&rows, 1));
        assert_eq!(row_action(&rows, 1).as_deref(), Some("set_brightness_main"));
        assert!(!row_streams(&rows, 2));
        assert_eq!(row_action(&rows, 2), None);
    }

    #[test]
    fn stream_gating_follows_status_rows_reporting_danger_or_error() {
        fn status_row(tone: StatusTone, error: Option<&str>) -> Row {
            Row {
                id: "status".into(),
                section_id: None,
                section_label: None,
                label: "Status".into(),
                description: None,
                placeholder: None,
                variant: None,
                config_key: "status".into(),
                default: FieldDefault::Boolean(false),
                stream: None,
                action: None,
                visibility: None,
                source: 0,
                control: RowControl::Status {
                    query: "runtime".into(),
                    value_from: None,
                    label_map: std::collections::BTreeMap::new(),
                    tone_map: std::collections::BTreeMap::new(),
                    hide_values: std::collections::BTreeSet::new(),
                    label: None,
                    tone,
                    hidden: false,
                    error: error.map(str::to_string),
                },
            }
        }

        let neutral = vec![status_row(StatusTone::Muted, None)];
        assert!(!stream_gated(&neutral));
        let danger = vec![status_row(StatusTone::Danger, None)];
        assert!(stream_gated(&danger));
        let errored = vec![status_row(StatusTone::Muted, Some("query failed"))];
        assert!(stream_gated(&errored));
    }

    #[test]
    fn list_filter_matches_web_semantics() {
        let actions = ListActions {
            primary: Some(qol_config::contract::RowActionSpec {
                action: "connect".into(),
                open: None,
                input: None,
                label: Some("Connect".into()),
                description: None,
                key: None,
                when: Some("can_connect".into()),
                member_of: None,
                member: None,
                tone: None,
            }),
            additional: vec![qol_config::contract::RowActionSpec {
                action: "remove".into(),
                open: None,
                input: None,
                label: Some("Remove".into()),
                description: None,
                key: None,
                when: None,
                member_of: None,
                member: None,
                tone: None,
            }],
            ..ListActions::default()
        };
        let items = vec![
            filter_item("WH-1000XM4", Some("AA:BB:CC:DD:EE:FF"), true),
            filter_item("MX Master 3", Some("11:22:33:44:55:66"), false),
            filter_item("Keyboard", None, true),
        ];
        let cases = [
            ("", vec![0, 1, 2], "empty query keeps all"),
            ("   ", vec![0, 1, 2], "whitespace query keeps all"),
            ("wh-1000", vec![0], "case-insensitive label match"),
            ("mx", vec![1], "label fragment match"),
            ("55:66", vec![1], "subtitle match"),
            ("connect", vec![0, 2], "when-gated action label match"),
            ("remove", vec![0, 1, 2], "ungated action label match"),
            ("zzz", vec![], "no match yields the empty set"),
        ];
        for (query, expected, label) in cases {
            assert_eq!(
                filtered_list_items(&actions, &items, query),
                expected,
                "{label}: query {query:?}"
            );
        }
    }

    #[test]
    fn selected_list_item_resolves_the_slot_through_the_filter() {
        let actions = ListActions::default();
        let items = vec![
            filter_item("Keyboard", None, true),
            filter_item("Mouse", None, true),
            filter_item("Headphones", None, true),
        ];

        assert_eq!(filtered_list_items(&actions, &items, "head"), [2]);
        assert_eq!(
            items[0].label, "Keyboard",
            "indexing items with the slot would dispatch against this one"
        );
        assert_eq!(
            selected_list_item(&actions, &items, "head", 0).map(|item| item.label.as_str()),
            Some("Headphones"),
            "slot 0 is the highlighted item, not items[0]"
        );
        assert!(
            selected_list_item(&actions, &items, "head", 1).is_none(),
            "a slot past the filtered length resolves to nothing"
        );
        assert_eq!(
            selected_list_item(&actions, &items, "", 1).map(|item| item.label.as_str()),
            Some("Mouse"),
            "an empty filter keeps slot and index aligned"
        );
    }

    #[test]
    fn unresolvable_subtitles_hide_the_line() {
        let row = serde_json::json!({ "name": "Keyboard" });
        let items = list_items(
            &serde_json::json!({ "items": [row.clone()] }),
            "{name}",
            Some("{detail}"),
        );
        assert_eq!(items[0].label, "Keyboard");
        assert_eq!(
            items[0].subtitle, None,
            "an unresolved subtitle hides the line"
        );
    }

    fn filter_item(label: &str, subtitle: Option<&str>, can_connect: bool) -> ListItem {
        ListItem {
            id: label.into(),
            label: label.into(),
            subtitle: subtitle.map(str::to_string),
            accent: None,
            badge: None,
            badge_tone: None,
            data: serde_json::json!({ "can_connect": can_connect }),
            pending: false,
            error: None,
        }
    }

    const DISPLAY_LAYOUT_SPEC: &str = r#"
schema_version = 1

[field.arrangement]
type = "display_layout"
label = "Arrangement"
query = "layout"
active_query = "modes"
action = "arrange"
active_action = "set_mode"
"#;

    fn layout_rows() -> Vec<Row> {
        let spec = qol_config::contract::parse_spec_str(DISPLAY_LAYOUT_SPEC).unwrap();
        let resolved =
            qol_config::normalized::resolve_config(&spec, &serde_json::json!({})).unwrap();
        rows_from_resolved(&resolved, 0)
    }

    #[test]
    fn display_layout_maps_both_queries_and_both_actions() {
        let rows = layout_rows();
        assert_eq!(runtime_query_names(&rows), ["layout", "modes"]);
        let RowControl::DisplayLayout(state) = &rows[0].control else {
            panic!("expected a display layout row, got {:?}", rows[0].control);
        };
        assert_eq!(state.bindings().query, "layout");
        assert_eq!(state.bindings().active_query.as_deref(), Some("modes"));
        assert_eq!(state.bindings().action, "arrange");
        assert_eq!(state.bindings().active_action.as_deref(), Some("set_mode"));
        assert!(row_value_json(&rows[0].control).is_none());
        assert_eq!(
            merged_config(&serde_json::json!({ "other": 1 }), &rows),
            serde_json::json!({ "other": 1 }),
            "display layout rows carry no stored value"
        );
    }

    #[test]
    fn apply_runtime_query_loads_layout_and_modes_into_the_canvas_state() {
        let mut rows = layout_rows();
        apply_query(
            &mut rows,
            "layout",
            Ok(serde_json::json!([
                {
                    "id": "alpha",
                    "connector": "card0-DP-1",
                    "x": 0,
                    "y": 0,
                    "width": 3840,
                    "height": 2160,
                    "refresh_hz": 60,
                    "primary": true,
                },
                {
                    "id": "beta",
                    "connector": "card0-DP-2",
                    "x": 3840,
                    "y": 0,
                    "width": 1920,
                    "height": 1080,
                    "refresh_hz": 60,
                    "primary": false,
                }
            ])),
        );
        apply_query(
            &mut rows,
            "modes",
            Ok(serde_json::json!([{
                "id": "beta#7",
                "display_id": "beta",
                "connector": "card0-DP-2",
                "token": 7,
                "width": 2560,
                "height": 1440,
                "refresh_hz": 60,
                "label": "2560x1440@60",
                "detail": "available mode",
                "current": false,
                "writable": true,
                "selectable": true,
            }])),
        );
        let RowControl::DisplayLayout(state) = &rows[0].control else {
            panic!("expected a display layout row, got {:?}", rows[0].control);
        };
        assert_eq!(state.displays().len(), 2);
        assert_eq!(state.selected_id(), Some("alpha"));
        assert_eq!(state.modes_for("beta").len(), 1);

        let RowControl::DisplayLayout(state) = &mut rows[0].control else {
            unreachable!();
        };
        assert!(state.select("beta"));
        assert!(state.nudge(0, 18));
        apply_query(
            &mut rows,
            "layout",
            Ok(serde_json::json!([
                {
                    "id": "alpha",
                    "connector": "card0-DP-1",
                    "x": 0,
                    "y": 0,
                    "width": 3840,
                    "height": 2160,
                    "refresh_hz": 60,
                    "primary": true,
                },
                {
                    "id": "beta",
                    "connector": "card0-DP-2",
                    "x": 3840,
                    "y": 0,
                    "width": 1920,
                    "height": 1080,
                    "refresh_hz": 60,
                    "primary": false,
                }
            ])),
        );
        let RowControl::DisplayLayout(state) = &rows[0].control else {
            panic!("expected a display layout row");
        };
        let beta = state
            .displays()
            .iter()
            .find(|display| display.id == "beta")
            .expect("beta");
        assert_eq!(state.rect_of(beta).y, 18, "a poll keeps the staged nudge");
    }

    const COLLAPSE_SPEC: &str = r#"
schema_version = 1

[section.adapter]
label = "Adapter"
page = "bluetooth_page"

[section.bluetooth]
label = "Bluetooth"

[section.paired]
label = "Paired"
page = "bluetooth_page"

[field.bluetooth_page]
type = "page"
label = "Bluetooth"
section = "bluetooth"
query = "adapter_status"
value_from = "name"
action = "enable_adapter"
active_action = "disable_adapter"
active_query = "adapter_status"
active_value_from = "powered"

[field.power]
type = "boolean"
section = "adapter"
default = true

[field.devices]
type = "list"
label = "Devices"
section = "paired"
query = "devices"
inline = true
row_label = "{name}"
row_subtitle = "{address}"
empty_message = "No devices"

[field.devices.row_toggle]
action = "connect"
active_action = "disconnect"
active_when = "connected"

[[field.devices.row_actions]]
label = "Reconnect automatically"
member_of = "managed"
member = "{address}"

[[field.devices.row_actions]]
action = "remove"
label = "Forget"
tone = "danger"

[field.managed]
type = "string_array"
hidden = true
default = ["AA:AA"]

[field.recent]
type = "list"
section = "bluetooth"
query = "recent"
hide_when_empty = true
"#;

    fn collapse_rows() -> (Vec<Row>, Vec<RowSection>) {
        let spec = qol_config::contract::parse_spec_str(COLLAPSE_SPEC).unwrap();
        let resolved =
            qol_config::normalized::resolve_config(&spec, &serde_json::json!({})).unwrap();
        let rows = rows_from_resolved(&resolved, 0);
        let sections = sections_from_resolved(&resolved, &rows, 0);
        (rows, sections)
    }

    fn index_of(rows: &[Row], id: &str) -> usize {
        rows.iter().position(|row| row.id == id).expect(id)
    }

    fn answer_devices(rows: &mut [Row]) {
        apply_query(
            rows,
            "devices",
            Ok(serde_json::json!([
                { "address": "AA:AA", "name": "Keys", "connected": true },
                { "address": "BB:BB", "name": "Mouse", "connected": false },
            ])),
        );
    }

    #[test]
    fn page_levels_hold_the_sections_naming_their_field_and_the_root_hides_them() {
        let (rows, sections) = collapse_rows();
        let page = page_sections_for(&sections, 0, "bluetooth_page");
        assert_eq!(
            page.iter()
                .map(|section| section.label.as_str())
                .collect::<Vec<_>>(),
            vec!["Adapter", "Paired"]
        );
        let root = sections
            .iter()
            .filter(|section| section.page.is_none())
            .map(|section| section.label.as_str())
            .collect::<Vec<_>>();
        assert_eq!(root, vec!["Bluetooth"]);
        assert!(page_sections_for(&sections, 1, "bluetooth_page").is_empty());
        let link = index_of(&rows, "bluetooth_page");
        assert_eq!(
            page_chain(&rows, &sections, index_of(&rows, "power")),
            vec![link]
        );
        assert!(page_chain(&rows, &sections, link).is_empty());
    }

    #[test]
    fn a_page_row_reads_its_status_and_switch_from_its_queries() {
        let (mut rows, _) = collapse_rows();
        let link = index_of(&rows, "bluetooth_page");
        assert!(row_value_json(&rows[link].control).is_none());
        apply_query(
            &mut rows,
            "adapter_status",
            Ok(serde_json::json!({ "name": "hci0", "powered": true })),
        );
        let RowControl::Subpage {
            status: Some(status),
            switch: Some(switch),
        } = &rows[link].control
        else {
            panic!("expected a page row with a status and a switch");
        };
        assert_eq!(status.label.as_deref(), Some("hci0"));
        assert!(switch.active);
        assert_eq!(
            page_switch_plan(switch, true, Some(false)),
            Some("disable_adapter")
        );
        assert_eq!(page_switch_plan(switch, true, Some(true)), None);
        assert_eq!(page_switch_plan(switch, false, Some(false)), None);
        assert_eq!(
            runtime_query_names(&rows[link..=link]),
            vec!["adapter_status".to_string()]
        );
    }

    #[test]
    fn a_hidden_field_has_no_row_but_keeps_its_stored_value() {
        let (rows, _) = collapse_rows();
        assert!(rows.iter().all(|row| row.id != "managed"));
        let merged = merged_config(&serde_json::json!({}), &rows);
        assert_eq!(merged["managed"], serde_json::json!(["AA:AA"]));
    }

    #[test]
    fn an_inline_list_builds_one_line_per_item_and_an_empty_line_without_any() {
        let (mut rows, _) = collapse_rows();
        let list = index_of(&rows, "devices");
        assert_eq!(inline_empty_text(&rows[list].control), "Loading");
        assert_eq!(inline_line_count(&rows[list].control, None), 1);
        answer_devices(&mut rows);
        assert_eq!(inline_item_indices(&rows[list].control, None), vec![0, 1]);
        assert_eq!(inline_line_count(&rows[list].control, None), 2);
        assert_eq!(
            inline_item_indices(&rows[list].control, Some("mouse")),
            vec![1]
        );
        apply_query(&mut rows, "devices", Ok(serde_json::json!([])));
        assert_eq!(inline_line_count(&rows[list].control, None), 1);
        assert_eq!(inline_empty_text(&rows[list].control), "No devices");
    }

    #[test]
    fn a_reordered_answer_keeps_the_same_inline_item_selected() {
        let (mut rows, _) = collapse_rows();
        answer_devices(&mut rows);
        let list = index_of(&rows, "devices");
        if let RowControl::List { list, .. } = &mut rows[list].control {
            list.selected = 1;
        }
        let held = inline_selected_ids(&rows, None);
        assert_eq!(held.len(), 1);
        assert_eq!(held[0].0, list);
        apply_query(
            &mut rows,
            "devices",
            Ok(serde_json::json!([
                { "address": "BB:BB", "name": "Mouse", "connected": true },
                { "address": "AA:AA", "name": "Keys", "connected": true },
            ])),
        );
        restore_inline_selected(&mut rows, None, &held);
        let RowControl::List { list: state, .. } = &rows[list].control else {
            panic!("expected a list");
        };
        assert_eq!(state.selected, 0);
        let gone = vec![(list, "gone".to_string())];
        restore_inline_selected(&mut rows, None, &gone);
        let RowControl::List { list: state, .. } = &rows[list].control else {
            panic!("expected a list");
        };
        assert_eq!(state.selected, 0);
    }

    const CONTROLS_SPEC: &str = r#"
schema_version = 1

[field.lights]
type = "list"
label = "Lights"
query = "lights"
inline = true
row_swatch = "{color}"

[[field.lights.row_controls]]
control = "switch"
label = "Power"
value_from = "on"
action = "light_on"
active_action = "light_off"

[[field.lights.row_controls]]
control = "color"
label = "Colour"
value_from = "color"
action = "set_color"

[[field.lights.row_controls]]
control = "number"
label = "Brightness"
value_from = "brightness"
action = "set_brightness"
min = 1
max = 100
unit = "%"
variant = "slider"

[[field.lights.row_controls]]
control = "text"
label = "Name"
value_from = "name"
action = "set_name"

[[field.lights.row_actions]]
label = "Presets"
open = "presets"

[field.presets]
type = "list"
label = "Presets"
query = "presets"
detached = true
"#;

    fn controls_rows() -> Vec<Row> {
        let spec = qol_config::contract::parse_spec_str(CONTROLS_SPEC).unwrap();
        let resolved =
            qol_config::normalized::resolve_config(&spec, &serde_json::json!({})).unwrap();
        rows_from_resolved(&resolved, 0)
    }

    #[test]
    fn an_item_page_leads_with_one_row_per_control_holding_the_item_value() {
        let rows = controls_rows();
        let list = index_of(&rows, "lights");
        let RowControl::List { actions, .. } = &rows[list].control else {
            panic!("expected a list");
        };
        assert_eq!(actions.swatch.as_deref(), Some("{color}"));
        let item = ListItem {
            id: "AA".into(),
            label: "Strip".into(),
            subtitle: None,
            accent: None,
            badge: None,
            badge_tone: None,
            data: serde_json::json!({
                "on": true, "color": "#FFB46B", "brightness": "40", "name": "Strip"
            }),
            pending: false,
            error: None,
        };
        let mut page = item_control_rows(&rows[list], actions, &item);
        assert_eq!(page.len(), 4);
        for (index, row) in page.iter().enumerate() {
            assert_eq!(item_control_index(row), Some(index));
        }
        let values = page
            .iter()
            .map(|row| item_control_value(&row.control))
            .collect::<Vec<_>>();
        assert_eq!(
            values,
            vec![
                Some(serde_json::json!(true)),
                Some(serde_json::json!("#FFB46B")),
                Some(serde_json::json!(40)),
                Some(serde_json::json!("Strip")),
            ]
        );
        assert_eq!(page[2].action.as_deref(), Some("set_brightness"));
        assert_eq!(page[2].variant.as_deref(), Some("slider"));
        assert_eq!(page[0].variant, None);
        page[0].id = "power".to_string();
        assert_eq!(item_control_index(&page[0]), None);
    }

    #[test]
    fn a_control_reads_a_missing_or_fractional_value_without_guessing() {
        let rows = controls_rows();
        let RowControl::List { actions, .. } = &rows[index_of(&rows, "lights")].control else {
            panic!("expected a list");
        };
        let empty = serde_json::json!({});
        let cases = [
            (0, &empty, serde_json::json!(false)),
            (1, &empty, serde_json::json!("")),
            (2, &empty, serde_json::json!(1)),
            (3, &empty, serde_json::json!("")),
        ];
        for (index, data, expected) in cases {
            let control = item_control(&actions.controls[index], data);
            assert_eq!(item_control_value(&control), Some(expected), "{index}");
        }
        let half = item_control(
            &actions.controls[2],
            &serde_json::json!({ "brightness": 12.5 }),
        );
        assert_eq!(item_control_value(&half), Some(serde_json::json!(12.5)));
        assert_eq!(item_control_value(&RowControl::Page), None);
    }

    #[test]
    fn a_detached_list_keeps_its_row_but_never_shows_it() {
        let rows = controls_rows();
        let presets = index_of(&rows, "presets");
        assert!(!row_is_visible(&rows, presets));
        assert!(row_is_visible(&rows, index_of(&rows, "lights")));
    }

    #[test]
    fn the_row_toggle_is_on_for_the_items_whose_flag_is_set() {
        let (mut rows, _) = collapse_rows();
        answer_devices(&mut rows);
        let list = index_of(&rows, "devices");
        let RowControl::List { actions, items, .. } = &rows[list].control else {
            panic!("expected a list");
        };
        let spec = actions.row_toggle.as_ref().expect("row toggle");
        let states = items
            .iter()
            .map(|item| qol_config::contract::resolve_row_toggle(spec, &item.data))
            .collect::<Vec<_>>();
        assert!(states[0].on && !states[1].on);
        assert_eq!(states[0].turn_off.action, "disconnect");
        assert_eq!(states[1].turn_on.action, "connect");
    }

    #[test]
    fn the_membership_toggle_adds_and_removes_the_string_and_writes_the_stored_array() {
        let (mut rows, _) = collapse_rows();
        let list = index_of(&rows, "devices");
        assert!(member_on(&rows, list, "managed", "AA:AA"));
        assert!(!member_on(&rows, list, "managed", "BB:BB"));
        assert!(set_member(&mut rows, list, "managed", "BB:BB", true));
        assert!(!set_member(&mut rows, list, "managed", "BB:BB", true));
        assert_eq!(
            merged_config(&serde_json::json!({}), &rows)["managed"],
            serde_json::json!(["AA:AA", "BB:BB"])
        );
        assert!(set_member(&mut rows, list, "managed", "AA:AA", false));
        assert!(!member_on(&rows, list, "managed", "AA:AA"));
        assert_eq!(
            merged_config(&serde_json::json!({}), &rows)["managed"],
            serde_json::json!(["BB:BB"])
        );
    }

    #[test]
    fn the_membership_toggle_edits_a_visible_string_array_row_in_place() {
        const SPEC: &str = r#"
schema_version = 1

[field.devices]
type = "list"
query = "devices"

[[field.devices.row_actions]]
label = "Keep"
member_of = "kept"
member = "{address}"

[field.kept]
type = "string_array"
default = ["AA:AA"]
"#;
        let spec = qol_config::contract::parse_spec_str(SPEC).unwrap();
        let resolved =
            qol_config::normalized::resolve_config(&spec, &serde_json::json!({})).unwrap();
        let mut rows = rows_from_resolved(&resolved, 0);
        let list = index_of(&rows, "devices");
        assert!(set_member(&mut rows, list, "kept", "BB:BB", true));
        let kept = index_of(&rows, "kept");
        assert!(matches!(
            &rows[kept].control,
            RowControl::TextList(values) if values == &["AA:AA".to_string(), "BB:BB".to_string()]
        ));
        assert_eq!(
            merged_config(&serde_json::json!({}), &rows)["kept"],
            serde_json::json!(["AA:AA", "BB:BB"])
        );
    }

    #[test]
    fn a_list_that_hides_when_empty_is_drawn_until_it_answers_with_no_items() {
        let (mut rows, _) = collapse_rows();
        let recent = index_of(&rows, "recent");
        assert!(row_is_visible(&rows, recent));
        apply_query(&mut rows, "recent", Ok(serde_json::json!([])));
        assert!(!row_is_visible(&rows, recent));
        apply_query(
            &mut rows,
            "recent",
            Ok(serde_json::json!([{ "address": "CC:CC", "name": "Pad" }])),
        );
        assert!(row_is_visible(&rows, recent));
    }

    #[test]
    fn a_danger_row_action_resolves_with_its_flag() {
        let (mut rows, _) = collapse_rows();
        answer_devices(&mut rows);
        let list = index_of(&rows, "devices");
        let RowControl::List { actions, items, .. } = &rows[list].control else {
            panic!("expected a list");
        };
        let resolved = list_item_actions(actions, &items[0]);
        assert_eq!(
            resolved
                .iter()
                .map(|action| action.danger)
                .collect::<Vec<_>>(),
            vec![false, true]
        );
        assert_eq!(resolved[0].member_of.as_deref(), Some("managed"));
        assert_eq!(resolved[0].member.as_deref(), Some("AA:AA"));
    }
}
