pub mod commit;
mod devices;
mod display_layout;
mod entry_form;
mod form_nav;
mod navigation;
pub mod number_slider;
mod object_array_row;
mod pages;
mod persistence;
mod query_events;
mod rows;
mod stream;
mod view;

pub mod components;
pub use components::{
    settings_action_spinner, settings_action_word, settings_busy_message,
    settings_connection_spinner, settings_description, settings_list, settings_query_spinner,
    settings_rows, settings_tag, SettingsGroupHeader, SettingsRow, SettingsValueTone,
    SETTINGS_LIST_GAP,
};
pub use form_nav::{
    adjacent_visible_row, escape_step, intent, wrapping_visible_row, EscapeStep, Intent,
};
pub use navigation::{
    CustomHints, CustomPanelInvalidator, CustomSettingsBreadcrumbs, SettingsDestination,
};

use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::*;

use crate::monitor::{ActiveMonitor, MonitorTracker};
use crate::surface::{OpenedSurface, Surface, SurfaceDismisser, SurfaceKind, WindowMemory};

const SETTINGS_WINDOW_KEY: &str = "settings";
pub use rows::LEAD_SECTION_ID;
use rows::{
    apply_runtime_query, rows_from_resolved, runtime_query_names, sections_from_resolved, Row,
    RowControl, RowQueryState, RowSection,
};
use view::{SettingsPanelState, SettingsPanelView};

const PANEL_COMPACT_WIDTH: f32 = 420.0;
const PANEL_WIDTH: f32 = 520.0;
const PANEL_WIDE_WIDTH: f32 = 760.0;
const PANEL_GAMEPAD_WIDTH: f32 = 860.0;
const PANEL_WIDE_DESCRIPTION_CHARS: usize = 90;
const PANEL_RAIL_WIDTH: f32 = 196.0;
const PANEL_RAIL_ITEM_HEIGHT: f32 = qol_theme::HEIGHT_CONTROL;
const PANEL_RAIL_MARK_SIZE: f32 = 16.0;
const PANEL_ROW_HEIGHT: f32 = qol_theme::HEIGHT_SETTING_ROW;
const PANEL_LIST_HEADER_HEIGHT: f32 = 24.0;
const PANEL_LIST_DESCRIPTION_HEIGHT: f32 = 20.0;
const PANEL_LIST_ITEM_HEIGHT: f32 = qol_theme::HEIGHT_RULE_ROW;
const PANEL_LIST_GAP: f32 = qol_theme::SPACE_TIGHT;
const PANEL_LIST_PADDING_Y: f32 = qol_theme::SPACE_INSET;
const PANEL_QR_CODE_HEIGHT: f32 = 180.0;
const PANEL_QR_URL_HEIGHT: f32 = 20.0;
const PANEL_SECTION_HEADER_HEIGHT: f32 = 26.0;
const PANEL_COLUMN_GAP: f32 = qol_theme::SPACE_TIGHT;
const PANEL_BAND_HEIGHT: f32 = qol_theme::HEIGHT_SETTING_ROW;
const PANEL_GROUP_HEADER_HEIGHT: f32 = qol_theme::HEIGHT_CONTROL;
const PANEL_HINT_BAR_HEIGHT: f32 = qol_theme::HEIGHT_HINT_BAR;
const PANEL_FILTER_HEIGHT: f32 = qol_theme::HEIGHT_CONTROL;
const PANEL_MAX_HEIGHT: f32 = 720.0;
const PANEL_MIN_ROWS: f32 = 3.0;
const PANEL_MIN_HEIGHT: f32 = PANEL_BAND_HEIGHT
    + PANEL_HINT_BAR_HEIGHT
    + PANEL_GROUP_HEADER_HEIGHT
    + PANEL_MIN_ROWS * PANEL_ROW_HEIGHT
    + qol_theme::SPACE_PAD;
const PANEL_CUSTOM_WIDTH: f32 = 560.0;
const PANEL_CUSTOM_HEIGHT: f32 = PANEL_MAX_HEIGHT;

fn chrome_height(_sections: &[RowSection]) -> f32 {
    PANEL_BAND_HEIGHT + PANEL_HINT_BAR_HEIGHT
}
const PANEL_GAMEPAD_HEIGHT: f32 = 650.0;
const PANEL_DISPLAY_LAYOUT_HEIGHT: f32 = 368.0;
const PANEL_PLACEMENT_HEIGHT: f32 = 280.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelSourceGroup {
    Core,
    Plugin,
}

#[derive(Clone)]
pub struct PanelSource {
    pub plugin_id: String,
    pub contract: String,
    pub heading: String,
    pub group: PanelSourceGroup,
    pub custom: bool,
    pub mark: qol_theme::Mark,
}

#[derive(Clone)]
pub struct SettingsPanel {
    pub sources: Vec<PanelSource>,
    pub heading: String,
    pub focus: Option<String>,
    pub attention: Option<AttentionFeed>,
    pub version: Option<SharedString>,
    pub installed_plugins: Option<usize>,
    pub dev: bool,
}

impl SettingsPanel {
    pub fn single(plugin_id: String, contract: String, heading: String) -> SettingsPanel {
        let (group, mark) = if plugin_id == qol_conventions::CORE_PANEL_ID {
            (PanelSourceGroup::Core, qol_theme::Mark::Settings)
        } else {
            (PanelSourceGroup::Plugin, qol_theme::Mark::Qol)
        };
        SettingsPanel {
            sources: vec![PanelSource {
                plugin_id,
                contract,
                heading: heading.clone(),
                group,
                custom: false,
                mark,
            }],
            heading,
            focus: None,
            attention: None,
            version: None,
            installed_plugins: None,
            dev: cfg!(debug_assertions),
        }
    }

    fn focused_index(&self) -> usize {
        self.sources
            .iter()
            .position(|source| self.focus.as_deref() == Some(source.plugin_id.as_str()))
            .unwrap_or(0)
    }

    pub fn primary_plugin_id(&self) -> &str {
        self.sources
            .first()
            .map(|source| source.plugin_id.as_str())
            .unwrap_or_default()
    }
}

pub type CustomPanelCallback = Rc<dyn Fn(&mut Window, &mut App)>;

type CustomBreadcrumbReader = Rc<dyn Fn(&App) -> Vec<SettingsDestination>>;
type CustomHintsReader = Rc<dyn Fn(&App) -> Option<CustomHints>>;
type CustomShownNotice = Rc<dyn Fn(&mut App)>;

pub struct CustomPanelView {
    view: AnyView,
    focus_handle: gpui::FocusHandle,
    breadcrumbs: CustomBreadcrumbReader,
    hints: CustomHintsReader,
    shown: CustomShownNotice,
    _observation: gpui::Subscription,
}

impl CustomPanelView {
    pub fn new<T>(
        entity: gpui::Entity<T>,
        on_change: CustomPanelInvalidator,
        cx: &mut gpui::App,
    ) -> Self
    where
        T: gpui::Render + gpui::Focusable + CustomSettingsBreadcrumbs + 'static,
    {
        let focus_handle = entity.read(cx).focus_handle(cx);
        let observed = entity.downgrade();
        let breadcrumbs: CustomBreadcrumbReader = Rc::new(move |cx| {
            observed
                .upgrade()
                .map(|entity| entity.read(cx).settings_breadcrumbs())
                .unwrap_or_default()
        });
        let hints_observed = entity.downgrade();
        let hints: CustomHintsReader = Rc::new(move |cx| {
            hints_observed
                .upgrade()
                .and_then(|entity| entity.read(cx).settings_hints())
        });
        let shown_entity = entity.downgrade();
        let shown: CustomShownNotice = Rc::new(move |cx| {
            let _ = shown_entity.update(cx, |view, cx| view.settings_page_shown(cx));
        });
        let observation = cx.observe(&entity, move |_, cx| on_change(cx));
        Self {
            view: entity.into(),
            focus_handle,
            breadcrumbs,
            hints,
            shown,
            _observation: observation,
        }
    }

    fn shown_notice(&self) -> CustomShownNotice {
        Rc::clone(&self.shown)
    }

    fn breadcrumb_labels(&self, cx: &App) -> Vec<String> {
        (self.breadcrumbs)(cx)
            .iter()
            .map(|destination| destination.label().to_string())
            .collect()
    }

    fn hints(&self, cx: &App) -> Option<CustomHints> {
        (self.hints)(cx)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CustomPanelNoticeTone {
    Success,
    Failure,
}

pub type CustomPanelNotifier = Rc<dyn Fn(CustomPanelNoticeTone, String, &mut App)>;

pub struct CustomPanelContext {
    pub dismisser: SurfaceDismisser,
    pub on_back: CustomPanelCallback,
    pub notify: CustomPanelNotifier,
    pub on_change: CustomPanelInvalidator,
}

pub type CustomPanelFactory = Rc<dyn Fn(CustomPanelContext, &mut App) -> CustomPanelView>;

type QueryHandler = dyn Fn(&str) -> Result<serde_json::Value, String> + Send + Sync;
type InputQueryHandler =
    dyn Fn(&str, serde_json::Value) -> Result<serde_json::Value, String> + Send + Sync;
type ActionHandler =
    dyn Fn(&str, serde_json::Value) -> Result<Option<serde_json::Value>, String> + Send + Sync;

#[derive(Clone)]
pub struct AttentionFeed {
    pub runtime: SettingsRuntime,
    pub query: String,
}

pub fn attention_plugin_ids(value: &serde_json::Value) -> std::collections::HashSet<String> {
    let Some(object) = value.as_object() else {
        return std::collections::HashSet::new();
    };
    object
        .iter()
        .filter(|(_, value)| attention_value_is_truthy(value))
        .map(|(plugin_id, _)| plugin_id.clone())
        .collect()
}

fn attention_value_is_truthy(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Bool(flag) => *flag,
        serde_json::Value::Number(number) => number.as_f64().is_some_and(|value| value != 0.0),
        serde_json::Value::String(text) => !text.is_empty(),
        _ => false,
    }
}

const DEFAULT_STREAM_THROTTLE: Duration = Duration::from_millis(100);

#[derive(Clone)]
pub struct SettingsRuntime {
    query: Arc<QueryHandler>,
    input_query: Arc<InputQueryHandler>,
    action: Arc<ActionHandler>,
    poll_interval: Duration,
    query_intervals: std::collections::HashMap<String, Duration>,
    stream_intervals: std::collections::HashMap<String, Duration>,
    pushed_queries: std::collections::HashSet<String>,
    event_plugin: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsActivation {
    Focused,
    Opened,
    Replaced,
}

#[derive(Default)]
pub struct SettingsWindowHost {
    active: Option<ActivePanel>,
    notify: Option<CustomPanelNotifier>,
}

impl SettingsWindowHost {
    pub fn set_custom_notifier(&mut self, notify: CustomPanelNotifier) {
        self.notify = Some(notify);
    }

    fn notifier(&self) -> CustomPanelNotifier {
        self.notify.clone().unwrap_or_else(|| Rc::new(|_, _, _| {}))
    }
}

struct ActivePanel {
    plugin_id: String,
    surface: OpenedSurface<SettingsPanelView>,
}

pub struct PreparedSettingsPanel {
    panel: SettingsPanel,
    rows: Vec<Row>,
    sections: Vec<RowSection>,
    sources: Vec<SourceState>,
    query_states: QueryStates,
    opening_answers: OpeningAnswers,
}

type QueryStates = std::collections::HashMap<(usize, String), RowQueryState>;
type OpeningAnswers = Vec<(String, Result<serde_json::Value, String>)>;

#[derive(Clone, Debug, Default)]
pub(super) struct FieldCopy {
    pub(super) card_description: Option<String>,
    pub(super) item_label: Option<String>,
    pub(super) lookup_label: Option<String>,
    pub(super) add_label: Option<String>,
    pub(super) row_label: Option<String>,
    pub(super) reorder: bool,
    pub(super) lists: std::collections::BTreeMap<String, qol_config::contract::NestedListSpec>,
}

pub(super) struct SourceState {
    pub(super) plugin_id: String,
    pub(super) values: serde_json::Value,
    pub(super) path: Option<std::path::PathBuf>,
    pub(super) runtime: SettingsRuntime,
    pub(super) daemon_port: Option<u16>,
    pub(super) copy: std::collections::BTreeMap<String, FieldCopy>,
    pub(super) pages: Option<qol_config::contract::PagesSpec>,
    pub(super) devices: Option<devices::DevicePane>,
}

struct PreparedPanel {
    panel: SettingsPanel,
    state: SettingsPanelState,
    size: Size<Pixels>,
    min_size: Size<Pixels>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ActivationDecision {
    Focus,
    Open,
    Replace,
}

impl SettingsWindowHost {
    pub fn hide_active(&mut self, cx: &mut App) {
        if let Some(active) = self.active.as_ref() {
            active.surface.dismisser.dismiss(cx);
        }
    }

    pub fn present_active(
        &mut self,
        plugin_id: &str,
        tracker: &MonitorTracker,
        cx: &mut App,
    ) -> bool {
        if !self.active_is_open(cx) {
            return false;
        }
        let Some(active) = self.active.as_mut() else {
            return false;
        };
        let retargeted = active
            .surface
            .handle
            .update(cx, |root, window, cx| {
                root.inner
                    .update(cx, |view, cx| view.retarget_focus(plugin_id, window, cx))
            })
            .ok()
            .unwrap_or(false);
        if retargeted {
            return self.present(tracker, cx);
        }
        if active.plugin_id != plugin_id {
            return false;
        }
        self.present(tracker, cx)
    }

    pub fn activate_prepared(
        &mut self,
        prepared: PreparedSettingsPanel,
        tracker: &MonitorTracker,
        cx: &mut App,
    ) -> anyhow::Result<SettingsActivation> {
        self.activate_prepared_with_custom(prepared, Vec::new(), tracker, cx)
    }

    pub fn activate_prepared_with_custom(
        &mut self,
        prepared: PreparedSettingsPanel,
        custom_factories: Vec<(String, CustomPanelFactory)>,
        tracker: &MonitorTracker,
        cx: &mut App,
    ) -> anyhow::Result<SettingsActivation> {
        self.activate_prepared_with_custom_mode(prepared, custom_factories, false, tracker, cx)
    }

    pub fn activate_prepared_with_custom_force(
        &mut self,
        prepared: PreparedSettingsPanel,
        custom_factories: Vec<(String, CustomPanelFactory)>,
        tracker: &MonitorTracker,
        cx: &mut App,
    ) -> anyhow::Result<SettingsActivation> {
        self.activate_prepared_with_custom_mode(prepared, custom_factories, true, tracker, cx)
    }

    fn activate_prepared_with_custom_mode(
        &mut self,
        prepared: PreparedSettingsPanel,
        custom_factories: Vec<(String, CustomPanelFactory)>,
        force_replace: bool,
        tracker: &MonitorTracker,
        cx: &mut App,
    ) -> anyhow::Result<SettingsActivation> {
        let plugin_id = prepared.panel.primary_plugin_id().to_string();
        let requested_focus = prepared.panel.focus.clone();
        let decision = activation_decision(
            self.active.as_ref().map(|active| active.plugin_id.as_str()),
            &plugin_id,
        );
        let can_focus = if !force_replace && decision == ActivationDecision::Focus {
            requested_focus
                .as_deref()
                .is_none_or(|focus| self.retarget_active_source(focus, cx))
        } else {
            false
        };
        if can_focus && self.present(tracker, cx) {
            return Ok(SettingsActivation::Focused);
        }

        let monitor = panel_monitor(self.active.as_ref(), tracker, cx);
        let prepared = size_prepared_panel(prepared, monitor)?;
        if (force_replace || decision == ActivationDecision::Replace || !can_focus)
            && self.active_is_open(cx)
        {
            self.replace(prepared, custom_factories, tracker, cx)?;
            return Ok(SettingsActivation::Replaced);
        }

        self.active = Some(open_prepared(
            prepared,
            custom_factories,
            self.notifier(),
            tracker,
            cx,
        )?);
        Ok(SettingsActivation::Opened)
    }

    /// The plugin id of the rail row the open panel has selected.
    pub fn remember_active_page(&mut self, cx: &mut App) {
        let Some(page) = self.active_source_id(cx) else {
            return;
        };
        if let Some(active) = self.active.as_ref() {
            active.surface.dismisser.remember_reopen_page(page);
        }
    }

    pub fn active_source_id(&mut self, cx: &mut App) -> Option<String> {
        if !self.active_is_open(cx) {
            return None;
        }
        let active = self.active.as_ref()?;
        active
            .surface
            .handle
            .update(cx, |root, _, cx| {
                root.inner.read(cx).selected_source_id().map(str::to_string)
            })
            .ok()
            .flatten()
    }

    /// Rebuilds the open panel from a freshly loaded one, so the rail matches
    /// the installed plugins. Custom pages move over with their state, and the
    /// selected rail row and focus stay where they were. Returns false when no
    /// panel is open.
    pub fn refresh_prepared(
        &mut self,
        prepared: PreparedSettingsPanel,
        custom_factories: Vec<(String, CustomPanelFactory)>,
        tracker: &MonitorTracker,
        cx: &mut App,
    ) -> anyhow::Result<bool> {
        if !self.active_is_open(cx) {
            return Ok(false);
        }
        let monitor = panel_monitor(self.active.as_ref(), tracker, cx);
        let prepared = size_prepared_panel(prepared, monitor)?;
        let notify = self.notifier();
        let Some(active) = self.active.as_mut() else {
            return Ok(false);
        };
        let dismisser = active.surface.dismisser.clone();
        let visible = active.surface.is_visible();
        fit_to_page(&mut active.surface, &prepared, cx)?;
        active.surface.handle.update(cx, move |root, window, cx| {
            let carried = root.inner.update(cx, |view, cx| {
                view.window_left(cx);
                view.pause_runtime_poll();
                view.take_pages()
            });
            let inner = cx.new(|cx| {
                SettingsPanelView::new_carrying(
                    prepared.panel,
                    prepared.state,
                    dismisser,
                    custom_factories,
                    notify,
                    carried,
                    cx,
                )
            });
            if !visible {
                inner.update(cx, |view, _| view.pause_runtime_poll());
            }
            inner.read(cx).take_focus(window);
            root.inner = inner;
            cx.notify();
        })?;
        Ok(true)
    }

    fn retarget_active_source(&mut self, plugin_id: &str, cx: &mut App) -> bool {
        let Some(active) = self.active.as_mut() else {
            return false;
        };
        active
            .surface
            .handle
            .update(cx, |root, window, cx| {
                root.inner
                    .update(cx, |view, cx| view.retarget_focus(plugin_id, window, cx))
            })
            .ok()
            .unwrap_or(false)
    }

    fn present(&mut self, tracker: &MonitorTracker, cx: &mut App) -> bool {
        if !self.active_is_open(cx) {
            return false;
        }
        let Some(active) = self.active.as_mut() else {
            return false;
        };
        let resume_runtime_poll = !active.surface.is_visible();
        let updated = active.surface.present(tracker, cx);
        if updated {
            let _ = active.surface.handle.update(cx, |root, _, cx| {
                root.inner.update(cx, |view, cx| {
                    view.reload_stored_values(cx);
                    if resume_runtime_poll {
                        view.resume_runtime_poll(cx);
                        view.answer_other_pages(cx);
                    }
                    cx.notify();
                });
            });
        }
        if updated {
            cx.activate(true);
        }
        updated
    }

    fn active_is_open(&mut self, cx: &mut App) -> bool {
        let Some(active) = self.active.as_ref() else {
            return false;
        };
        if active.surface.handle.update(cx, |_, _, _| ()).is_ok() {
            return true;
        }
        self.active = None;
        false
    }

    fn replace(
        &mut self,
        prepared: PreparedPanel,
        custom_factories: Vec<(String, CustomPanelFactory)>,
        tracker: &MonitorTracker,
        cx: &mut App,
    ) -> anyhow::Result<()> {
        let notify = self.notifier();
        let Some(active) = self.active.as_mut() else {
            return Err(anyhow::anyhow!(
                "settings window disappeared before replacement"
            ));
        };
        let plugin_id = prepared.panel.primary_plugin_id().to_string();
        let heading = prepared.panel.heading.clone();
        let dismisser = active.surface.dismisser.clone();
        let visible = active.surface.is_visible();
        fit_to_page(&mut active.surface, &prepared, cx)?;
        active.surface.handle.update(cx, move |root, window, cx| {
            root.inner.update(cx, |view, cx| {
                view.window_left(cx);
                view.pause_runtime_poll();
            });
            dismisser.retitle(window, heading);
            let inner = cx.new(|cx| {
                SettingsPanelView::new(
                    prepared.panel,
                    prepared.state,
                    dismisser,
                    custom_factories,
                    notify,
                    cx,
                )
            });
            root.inner = inner;
            if visible {
                window.activate_window();
            }
            cx.notify();
        })?;
        active.plugin_id = plugin_id;
        if !active.surface.present(tracker, cx) {
            return Err(anyhow::anyhow!("settings window could not be presented"));
        }
        cx.activate(true);
        Ok(())
    }
}

impl SettingsRuntime {
    pub fn new(
        query: impl Fn(&str) -> Result<serde_json::Value, String> + Send + Sync + 'static,
    ) -> Self {
        let query: Arc<QueryHandler> = Arc::new(query);
        let plain = Arc::clone(&query);
        Self {
            query,
            input_query: Arc::new(move |name, _| plain(name)),
            action: Arc::new(|action, _| Err(format!("action `{action}` is unavailable"))),
            poll_interval: Duration::from_secs(2),
            query_intervals: std::collections::HashMap::new(),
            stream_intervals: std::collections::HashMap::new(),
            pushed_queries: std::collections::HashSet::new(),
            event_plugin: None,
        }
    }

    pub fn empty() -> Self {
        Self::new(|_| Ok(serde_json::Value::Null))
    }

    pub fn tray(plugin_id: impl Into<String>) -> Self {
        let plugin_id = plugin_id.into();
        let mut runtime = Self::tray_base(persistence::panel_base(&plugin_id));
        runtime.event_plugin = Some(plugin_id);
        runtime
    }

    pub fn tray_core() -> Self {
        Self::tray_base(persistence::panel_base(qol_conventions::CORE_PANEL_ID))
    }

    fn tray_base(base: String) -> Self {
        let query_base = base.clone();
        let input_base = base.clone();
        Self::new(move |query| persistence::query(&query_base, query))
            .with_input_query(move |query, input| {
                persistence::query_with_input(&input_base, query, &input)
            })
            .with_input_action_result(move |action, input| {
                persistence::run_action(&base, action, &input)
            })
    }

    pub fn with_input_query(
        mut self,
        query: impl Fn(&str, serde_json::Value) -> Result<serde_json::Value, String>
            + Send
            + Sync
            + 'static,
    ) -> Self {
        self.input_query = Arc::new(query);
        self
    }

    pub fn with_input_action(
        mut self,
        action: impl Fn(&str, serde_json::Value) -> Result<(), String> + Send + Sync + 'static,
    ) -> Self {
        self.action = Arc::new(move |name, input| action(name, input).map(|()| None));
        self
    }

    pub fn with_input_action_result(
        mut self,
        action: impl Fn(&str, serde_json::Value) -> Result<Option<serde_json::Value>, String>
            + Send
            + Sync
            + 'static,
    ) -> Self {
        self.action = Arc::new(action);
        self
    }

    pub fn poll_every(mut self, interval: Duration) -> Self {
        self.poll_interval = interval;
        self
    }

    pub fn poll_query_every(mut self, name: impl Into<String>, interval: Duration) -> Self {
        self.query_intervals.insert(name.into(), interval);
        self
    }

    pub fn pushed_query(mut self, name: impl Into<String>) -> Self {
        self.pushed_queries.insert(name.into());
        self
    }

    pub fn throttle_stream(mut self, name: impl Into<String>, interval: Duration) -> Self {
        self.stream_intervals.insert(name.into(), interval);
        self
    }

    fn query_interval(&self, name: &str) -> Duration {
        self.query_intervals
            .get(name)
            .copied()
            .unwrap_or(self.poll_interval)
    }

    fn pushed_feed(&self, queries: &[String]) -> Option<query_events::PushedFeed> {
        let plugin_id = self.event_plugin.as_deref()?;
        let pushed = queries
            .iter()
            .map(|query| self.pushed_queries.contains(query))
            .collect::<Vec<_>>();
        pushed
            .contains(&true)
            .then(|| query_events::PushedFeed::subscribe(plugin_id, pushed))
    }

    fn stream_interval(&self, name: &str) -> Duration {
        self.stream_intervals
            .get(name)
            .copied()
            .unwrap_or(DEFAULT_STREAM_THROTTLE)
    }

    fn query(&self, name: &str) -> Result<serde_json::Value, String> {
        (self.query)(name)
    }

    fn query_with(
        &self,
        name: &str,
        input: serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        (self.input_query)(name, input)
    }

    fn run_action(
        &self,
        name: &str,
        input: serde_json::Value,
    ) -> Result<Option<serde_json::Value>, String> {
        (self.action)(name, input)
    }
}

pub async fn prepare_from_async(
    panel: SettingsPanel,
    runtime: SettingsRuntime,
    cx: &AsyncApp,
) -> anyhow::Result<PreparedSettingsPanel> {
    prepare_many_from_async(panel, vec![runtime], cx).await
}

pub async fn prepare_many_from_async(
    panel: SettingsPanel,
    runtimes: Vec<SettingsRuntime>,
    cx: &AsyncApp,
) -> anyhow::Result<PreparedSettingsPanel> {
    #[cfg(debug_assertions)]
    let plugin_id = panel.primary_plugin_id().to_string();
    #[cfg(not(debug_assertions))]
    let plugin_id = String::new();
    #[cfg(debug_assertions)]
    let started = Some(std::time::Instant::now());
    #[cfg(not(debug_assertions))]
    let started = None::<std::time::Instant>;
    let prepared = cx
        .background_spawn(async move { prepare_panel(panel, runtimes) })
        .await;
    qol_runtime::probe!(
        "SURFACE_ACTIVATION",
        "plugin={plugin_id} phase=prepared outcome={} elapsed_ms={}",
        if prepared.is_ok() { "ready" } else { "failed" },
        started
            .map(|started| started.elapsed().as_millis())
            .unwrap_or(0)
    );
    prepared
}

pub async fn open_from_async(
    panel: SettingsPanel,
    tracker: MonitorTracker,
    runtime: SettingsRuntime,
    cx: &AsyncApp,
) -> anyhow::Result<()> {
    let prepared = prepare_from_async(panel, runtime, cx).await?;
    cx.update(move |cx| {
        let prepared = size_prepared_panel(prepared, panel_monitor(None, &tracker, cx))?;
        open_prepared(prepared, Vec::new(), Rc::new(|_, _, _| {}), &tracker, cx).map(|_| ())
    })?
}

pub async fn open_plugin_settings(
    plugin_id: impl Into<String>,
    heading: impl Into<String>,
    contract: impl Into<String>,
    tracker: MonitorTracker,
    runtime: SettingsRuntime,
    cx: &AsyncApp,
) -> anyhow::Result<()> {
    open_from_async(
        SettingsPanel::single(plugin_id.into(), contract.into(), heading.into()),
        tracker,
        runtime,
        cx,
    )
    .await
}

fn prepare_panel(
    mut panel: SettingsPanel,
    runtimes: Vec<SettingsRuntime>,
) -> anyhow::Result<PreparedSettingsPanel> {
    let mut prepared_sources = Vec::new();
    let mut paged = Vec::new();
    for (index, (source, runtime)) in panel.sources.iter().zip(runtimes).enumerate() {
        match prepare_source(source, runtime, panel.dev) {
            Ok(prepared) => {
                if prepared.state.pages.is_some() {
                    paged.push(index);
                }
                prepared_sources.push(prepared);
            }
            Err(error) if panel.sources.len() > 1 => {
                log::warn!("skipping broken source {}: {error:#}", source.plugin_id);
            }
            Err(error) => return Err(error),
        }
    }
    for index in paged {
        panel.sources[index].custom = true;
    }
    let mut rows = Vec::new();
    let mut sections = Vec::new();
    let mut sources = Vec::new();
    for (source_index, prepared) in prepared_sources.into_iter().enumerate() {
        let base_row = rows.len();
        for mut row in prepared.rows {
            row.source = source_index;
            rows.push(row);
        }
        for mut section in prepared.sections {
            section.source = source_index;
            for index in &mut section.rows {
                *index += base_row;
            }
            sections.push(section);
        }
        sources.push(prepared.state);
    }
    let (query_states, opening_answers) =
        answer_opening_page(panel.focused_index(), &mut rows, &sources);
    Ok(PreparedSettingsPanel {
        panel,
        rows,
        sections,
        sources,
        query_states,
        opening_answers,
    })
}

fn answer_opening_page(
    focused: usize,
    rows: &mut [Row],
    sources: &[SourceState],
) -> (QueryStates, OpeningAnswers) {
    let mut states = QueryStates::new();
    let mut answers_seen = OpeningAnswers::new();
    let queries = source_queries(rows, focused, sources);
    let Some(source) = sources.get(focused).filter(|_| !queries.is_empty()) else {
        return (states, answers_seen);
    };
    let runtime = source.runtime.clone();
    let (sender, answers) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for query in queries {
            let result = runtime.query(&query);
            if sender.send((query, result)).is_err() {
                return;
            }
        }
    });
    let deadline = std::time::Instant::now() + qol_theme::WAIT_BEFORE_BUSY;
    while let Ok((query, result)) =
        answers.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
    {
        let state = match &result {
            Ok(_) => RowQueryState::Ready,
            Err(message) => RowQueryState::Unavailable(message.clone()),
        };
        states.insert((focused, query.clone()), state);
        answers_seen.push((query.clone(), result.clone()));
        apply_runtime_query(rows, focused, &query, result, &|_, _| false);
    }
    (states, answers_seen)
}

fn source_queries(rows: &[Row], source: usize, sources: &[SourceState]) -> Vec<String> {
    let mut queries = runtime_query_names(rows.iter().filter(|row| row.source == source));
    let devices = sources
        .get(source)
        .and_then(|state| state.devices.as_ref())
        .map(|pane| pane.query.clone());
    if let Some(query) = devices.filter(|query| !queries.contains(query)) {
        queries.push(query);
    }
    queries
}

type PageAnswer = (usize, String, Result<serde_json::Value, String>);

fn ask_other_pages(
    open: usize,
    rows: &[Row],
    sources: &[SourceState],
) -> futures::channel::mpsc::UnboundedReceiver<PageAnswer> {
    let (sender, answers) = futures::channel::mpsc::unbounded();
    for (index, source) in sources.iter().enumerate() {
        let queries = source_queries(rows, index, sources);
        if index == open || queries.is_empty() {
            continue;
        }
        let runtime = source.runtime.clone();
        let sender = sender.clone();
        std::thread::spawn(move || {
            for query in queries {
                let result = runtime.query(&query);
                if sender.unbounded_send((index, query, result)).is_err() {
                    return;
                }
            }
        });
    }
    answers
}

struct PreparedSource {
    rows: Vec<Row>,
    sections: Vec<RowSection>,
    state: SourceState,
}

fn prepare_source(
    source: &PanelSource,
    runtime: SettingsRuntime,
    dev: bool,
) -> anyhow::Result<PreparedSource> {
    if source.custom {
        return Ok(bare_source(source, runtime, None));
    }
    let spec = qol_config::contract::parse_spec_str(&source.contract)
        .map_err(|error| anyhow::anyhow!("contract parse failed: {error:?}"))?;
    if let Some(pages) = spec.pages {
        return Ok(bare_source(source, runtime, Some(pages)));
    }
    let base = persistence::panel_base(&source.plugin_id);
    let path = if persistence::keeps_a_config_file(&source.plugin_id) {
        Some(persistence::config_path(&source.plugin_id)?)
    } else {
        None
    };
    let values = persistence::load_values(&base, path.as_deref());
    let resolved = qol_config::normalized::resolve_config_for(&spec, &values, dev)
        .map_err(|errors| anyhow::anyhow!("contract resolve failed: {errors:?}"))?;
    let copy: std::collections::BTreeMap<String, FieldCopy> = resolved
        .fields
        .iter()
        .chain(
            resolved
                .sections
                .iter()
                .flat_map(|section| section.fields.iter()),
        )
        .map(|field| {
            (
                field.id.clone(),
                FieldCopy {
                    card_description: field.card_description.clone(),
                    item_label: field.item_label.clone(),
                    lookup_label: field.lookup_label.clone(),
                    add_label: field.add_label.clone(),
                    row_label: field.row_label.clone(),
                    reorder: field.reorder,
                    lists: field.lists.clone(),
                },
            )
        })
        .collect();
    let daemon_port = persistence::daemon_port(&base);
    let rows = rows_from_resolved(&resolved, 0);
    let sections = sections_from_resolved(&resolved, &rows, 0);
    Ok(PreparedSource {
        rows,
        sections,
        state: SourceState {
            plugin_id: source.plugin_id.clone(),
            values,
            path,
            runtime,
            daemon_port,
            copy,
            pages: None,
            devices: spec.devices.as_ref().map(devices::DevicePane::new),
        },
    })
}

fn bare_source(
    source: &PanelSource,
    runtime: SettingsRuntime,
    pages: Option<qol_config::contract::PagesSpec>,
) -> PreparedSource {
    PreparedSource {
        rows: Vec::new(),
        sections: Vec::new(),
        state: SourceState {
            plugin_id: source.plugin_id.clone(),
            values: serde_json::json!({}),
            path: None,
            runtime,
            daemon_port: None,
            copy: std::collections::BTreeMap::new(),
            pages,
            devices: None,
        },
    }
}

fn settings_surface() -> Surface {
    Surface::new(SurfaceKind::Panel)
        .app_id(qol_conventions::SETTINGS_SURFACE_APP_ID)
        .retain_on_dismiss()
        .remember(WindowMemory::reopened_by_settings(SETTINGS_WINDOW_KEY))
}

fn panel_monitor(
    active: Option<&ActivePanel>,
    tracker: &MonitorTracker,
    cx: &mut App,
) -> Option<ActiveMonitor> {
    let shown = active.filter(|active| active.surface.is_visible());
    shown
        .and_then(|active| active.surface.remembered_monitor(cx))
        .or_else(|| tracker.snapshot_monitor())
        .or_else(|| active.and_then(|active| active.surface.remembered_monitor(cx)))
        .or_else(|| settings_surface().remembered_monitor(cx))
}

fn push_page_rows(panel: &SettingsPanel, rows: &mut Vec<Row>, sections: &mut Vec<RowSection>) {
    for (source, entry) in panel
        .sources
        .iter()
        .enumerate()
        .filter(|(_, entry)| entry.custom)
    {
        let index = rows.len();
        rows.push(rows::page_row(&entry.plugin_id, &entry.heading, source));
        sections.push(RowSection {
            label: entry.heading.clone(),
            description: None,
            rows: vec![index],
            source,
            device_kind: None,
            page: None,
        });
    }
}

fn size_prepared_panel(
    prepared: PreparedSettingsPanel,
    monitor: Option<ActiveMonitor>,
) -> anyhow::Result<PreparedPanel> {
    let monitor = monitor
        .ok_or_else(|| anyhow::anyhow!("no monitor state available for the settings panel"))?;
    let work_area = monitor.logical_work_area().size;
    let available = room_on(work_area.height.to_f64() as f32).min(PANEL_MAX_HEIGHT);
    let (screen_width, screen_height) = monitor.size();
    let has_custom_source = prepared.panel.sources.iter().any(|source| source.custom);
    let body_width = panel_width(&prepared.rows).max(if has_custom_source {
        PANEL_CUSTOM_WIDTH
    } else {
        0.0
    });
    let device_list = if prepared
        .sources
        .iter()
        .any(|source| source.devices.is_some())
    {
        components::DEVICE_LIST_WIDTH
    } else {
        0.0
    };
    let rail = rail_width(prepared.sources.len());
    let width = panel_width_on(
        body_width,
        device_list + rail,
        work_area.width.to_f64() as f32,
    );
    let height = panel_height(&prepared.rows, &prepared.sections)
        .max(if has_custom_source {
            PANEL_CUSTOM_HEIGHT
        } else {
            0.0
        })
        .min(available);
    let min_size = panel_min_size(rail, size(px(width), px(height)));
    let mut rows = prepared.rows;
    let mut sections = prepared.sections;
    push_page_rows(&prepared.panel, &mut rows, &mut sections);
    Ok(PreparedPanel {
        panel: prepared.panel,
        state: SettingsPanelState {
            rows,
            sections,
            sources: prepared.sources,
            query_states: prepared.query_states,
            opening_answers: prepared.opening_answers,
            height_cap: available,
            screen_aspect: screen_width / screen_height.max(1.0),
            min_size,
            width_room: room_on(work_area.width.to_f64() as f32),
        },
        size: size(px(width), px(height)),
        min_size,
    })
}

fn panel_min_size(side_columns: f32, page: Size<Pixels>) -> Size<Pixels> {
    size(
        px(PANEL_COMPACT_WIDTH + side_columns).min(page.width),
        px(PANEL_MIN_HEIGHT).min(page.height),
    )
}

fn fit_to_page(
    surface: &mut OpenedSurface<SettingsPanelView>,
    prepared: &PreparedPanel,
    cx: &mut App,
) -> anyhow::Result<()> {
    let dismisser = &surface.dismisser;
    dismisser.set_min_size(prepared.min_size);
    let target = page_size_target(
        dismisser.user_sized(),
        prepared.size,
        dismisser.window_size(),
        prepared.min_size,
    );
    match target {
        Some(target) => surface.resize(target, cx),
        None => Ok(()),
    }
}

fn page_size_target(
    user_sized: bool,
    page: Size<Pixels>,
    current: Size<Pixels>,
    min_size: Size<Pixels>,
) -> Option<Size<Pixels>> {
    if !user_sized {
        return Some(page);
    }
    let grown = size(
        current.width.max(min_size.width),
        current.height.max(min_size.height),
    );
    (grown != current).then_some(grown)
}

fn panel_width_on(body: f32, side_columns: f32, work_area_width: f32) -> f32 {
    (body + side_columns).min(room_on(work_area_width))
}

fn room_on(work_area: f32) -> f32 {
    work_area - 2.0 * crate::placement::CORNER_MARGIN
}

fn open_prepared(
    prepared: PreparedPanel,
    custom_factories: Vec<(String, CustomPanelFactory)>,
    notify: CustomPanelNotifier,
    tracker: &MonitorTracker,
    cx: &mut App,
) -> anyhow::Result<ActivePanel> {
    let plugin_id = prepared.panel.primary_plugin_id().to_string();
    let title = prepared.panel.heading.clone();
    let opened = settings_surface()
        .title(title)
        .size(prepared.size)
        .min_size(prepared.min_size)
        .show_focused(tracker, cx, move |dismisser, _window, cx| {
            SettingsPanelView::new(
                prepared.panel,
                prepared.state,
                dismisser,
                custom_factories,
                notify,
                cx,
            )
        })?;
    Ok(ActivePanel {
        plugin_id,
        surface: opened,
    })
}

fn activation_decision(active: Option<&str>, requested: &str) -> ActivationDecision {
    match active {
        None => ActivationDecision::Open,
        Some(active) if active == requested => ActivationDecision::Focus,
        Some(_) => ActivationDecision::Replace,
    }
}

fn panel_height(rows: &[Row], sections: &[RowSection]) -> f32 {
    let kinds: std::collections::BTreeSet<&str> = sections
        .iter()
        .filter_map(|section| section.device_kind.as_deref())
        .collect();
    if kinds.is_empty() {
        return stacked_height(rows, &sections.iter().collect::<Vec<_>>());
    }
    kinds
        .into_iter()
        .map(|kind| {
            let shown = sections
                .iter()
                .filter(|section| section.device_kind.as_deref().is_none_or(|own| own == kind))
                .collect::<Vec<_>>();
            stacked_height(rows, &shown)
        })
        .fold(0.0, f32::max)
}

fn stacked_height(rows: &[Row], sections: &[&RowSection]) -> f32 {
    let show_section_headers = sections.len() <= 1;
    let mut children = 0usize;
    let mut body = 0.0;
    for section in sections {
        let visible = section
            .rows
            .iter()
            .copied()
            .filter(|index| rows::row_is_visible(rows, *index))
            .collect::<Vec<_>>();
        if visible.is_empty() {
            continue;
        }
        let rows_height = visible
            .iter()
            .map(|index| view::row_height(&rows[*index], show_section_headers))
            .sum::<f32>();
        children += 1 + visible.len();
        body += PANEL_GROUP_HEADER_HEIGHT + rows_height;
    }
    let gaps = children.saturating_sub(1) as f32 * PANEL_COLUMN_GAP;
    chrome_height(&[]) + body + gaps + qol_theme::SPACE_PAD
}

/// Sized against the same predicate the view opens the rail with, so a panel
/// never reserves rail width the body will not show. Sources that failed to
/// prepare are already gone from `source_count`, and a panel opens unfiltered.
fn rail_width(source_count: usize) -> f32 {
    if view::rail_open(source_count, false) {
        PANEL_RAIL_WIDTH
    } else {
        0.0
    }
}

fn panel_width(rows: &[Row]) -> f32 {
    if rows
        .iter()
        .any(|row| matches!(row.control, RowControl::Gamepad { .. }))
    {
        return PANEL_GAMEPAD_WIDTH;
    }
    if rows.iter().any(row_wants_a_wide_panel) {
        return PANEL_WIDE_WIDTH;
    }
    if rows.iter().all(row_fits_a_compact_panel) {
        return PANEL_COMPACT_WIDTH;
    }
    PANEL_WIDTH
}

fn row_wants_a_wide_panel(row: &Row) -> bool {
    if matches!(
        row.control,
        RowControl::TextList(_)
            | RowControl::ObjectArray(_)
            | RowControl::List { .. }
            | RowControl::QrCode { .. }
            | RowControl::DisplayLayout(_)
            | RowControl::Placement(_)
    ) {
        return true;
    }
    row.description
        .as_deref()
        .is_some_and(|text| text.chars().count() > PANEL_WIDE_DESCRIPTION_CHARS)
}

fn row_fits_a_compact_panel(row: &Row) -> bool {
    row.description.is_none()
        && matches!(
            row.control,
            RowControl::Toggle(_) | RowControl::Number { .. } | RowControl::Select { .. }
        )
}

#[cfg(test)]
mod tests {
    use super::{
        activation_decision, panel_height, panel_width, rail_width, ActivationDecision,
        PanelSource, PanelSourceGroup, Row, RowSection, SettingsPanel, SettingsRuntime,
        PANEL_GAMEPAD_WIDTH, PANEL_ROW_HEIGHT, PANEL_WIDTH,
    };
    use crate::gamepad::GamepadMonitor;
    use crate::settings_panel::display_layout::{DisplayLayoutBindings, DisplayLayoutState};
    use crate::settings_panel::rows::{rows_from_resolved, RowControl, RowQueryState};

    fn source(runtime: SettingsRuntime) -> super::SourceState {
        super::SourceState {
            plugin_id: "plugin".into(),
            values: serde_json::json!({}),
            path: None,
            runtime,
            daemon_port: None,
            copy: std::collections::BTreeMap::new(),
            pages: None,
            devices: None,
        }
    }

    #[test]
    fn a_query_with_input_falls_back_to_the_plain_query_until_one_is_given() {
        let plain = SettingsRuntime::new(|query| Ok(serde_json::json!(query)));
        assert_eq!(
            plain.query_with("pages", serde_json::json!({"open": ["main"]})),
            Ok(serde_json::json!("pages"))
        );
        let scoped = plain.with_input_query(|query, input| {
            Ok(serde_json::json!({"query": query, "input": input}))
        });
        assert_eq!(
            scoped.query_with("pages", serde_json::json!({"open": ["main"]})),
            Ok(serde_json::json!({"query": "pages", "input": {"open": ["main"]}}))
        );
        assert_eq!(scoped.query("pages"), Ok(serde_json::json!("pages")));
    }

    #[test]
    fn the_opening_page_is_answered_before_the_window_shows_and_no_other_page_is_asked() {
        let spec = qol_config::contract::parse_spec_str(
            r#"
schema_version = 1

[field.switch]
type = "action"
action = "start"
active_action = "stop"
active_query = "status"
active_value_from = "active"
"#,
        )
        .unwrap();
        let resolved =
            qol_config::normalized::resolve_config(&spec, &serde_json::json!({})).unwrap();
        let mut rows = rows_from_resolved(&resolved, 0);
        rows.extend(rows_from_resolved(&resolved, 1));
        let sources = [
            source(SettingsRuntime::new(|_| {
                Ok(serde_json::json!({"active": true}))
            })),
            source(SettingsRuntime::new(|query| {
                panic!("page that is not open was asked for {query}")
            })),
        ];
        let (states, answers) = super::answer_opening_page(0, &mut rows, &sources);
        assert_eq!(
            states.into_iter().collect::<Vec<_>>(),
            vec![((0, "status".to_string()), RowQueryState::Ready)]
        );
        assert_eq!(
            answers,
            vec![(
                "status".to_string(),
                Ok(serde_json::json!({"active": true}))
            )]
        );
        let active = |row: &Row| matches!(row.control, RowControl::Action { active: true, .. });
        assert!(active(&rows[0]));
        assert!(!active(&rows[1]));
    }

    #[test]
    fn every_page_but_the_open_one_is_asked_once_the_window_shows() {
        use futures::StreamExt as _;
        let spec = qol_config::contract::parse_spec_str(
            r#"
schema_version = 1

[field.switch]
type = "action"
action = "start"
active_query = "status"
"#,
        )
        .unwrap();
        let resolved =
            qol_config::normalized::resolve_config(&spec, &serde_json::json!({})).unwrap();
        let rows = (0..3)
            .flat_map(|index| rows_from_resolved(&resolved, index))
            .collect::<Vec<_>>();
        let sources = [
            source(SettingsRuntime::new(|_| Ok(serde_json::json!("open")))),
            source(SettingsRuntime::new(|_| Ok(serde_json::json!("ready")))),
            source(SettingsRuntime::new(|_| Err("offline".to_string()))),
        ];
        let mut answers = futures::executor::block_on(
            super::ask_other_pages(0, &rows, &sources).collect::<Vec<_>>(),
        );
        answers.sort_by_key(|(source, _, _)| *source);
        assert_eq!(
            answers,
            vec![
                (1, "status".to_string(), Ok(serde_json::json!("ready"))),
                (2, "status".to_string(), Err("offline".to_string())),
            ]
        );
    }

    fn row(control: RowControl) -> Row {
        Row {
            id: "field".into(),
            section_id: None,
            section_label: None,
            label: "Label".into(),
            description: None,
            placeholder: None,
            variant: None,
            config_key: "key".into(),
            default: qol_config::contract::FieldDefault::String(String::new()),
            stream: None,
            action: None,
            visibility: None,
            control,
            source: 0,
        }
    }

    #[test]
    fn overlay_controls_do_not_change_parent_panel_height() {
        let toggle = vec![row(RowControl::Toggle(false))];
        let color = vec![row(RowControl::Color("#ffffff".into()))];
        let sections = vec![RowSection {
            label: "General".into(),
            description: None,
            rows: vec![0],
            source: 0,
            device_kind: None,
            page: None,
        }];
        let expected = super::chrome_height(&sections)
            + super::PANEL_GROUP_HEADER_HEIGHT
            + PANEL_ROW_HEIGHT
            + super::PANEL_COLUMN_GAP
            + qol_theme::SPACE_PAD;
        assert_eq!(panel_height(&toggle, &sections), expected);
        assert_eq!(panel_height(&color, &sections), expected);
    }

    #[test]
    fn a_device_panel_is_as_tall_as_its_tallest_device() {
        let rows = (0..5)
            .map(|_| row(RowControl::Toggle(false)))
            .collect::<Vec<_>>();
        let section = |rows: Vec<usize>, kind: &str| RowSection {
            label: kind.into(),
            description: None,
            rows,
            source: 0,
            device_kind: Some(kind.into()),
            page: None,
        };
        let mouse = section(vec![0, 1, 2], "mouse");
        let keyboard = section(vec![3, 4], "keyboard");
        assert_eq!(
            panel_height(&rows, &[mouse.clone(), keyboard]),
            panel_height(
                &rows,
                &[RowSection {
                    device_kind: None,
                    page: None,
                    ..mouse
                }]
            )
        );
    }

    #[test]
    fn the_filter_overlay_never_changes_the_window_height() {
        let rows = vec![row(RowControl::Toggle(false))];
        let sections = vec![RowSection {
            label: "General".into(),
            description: None,
            rows: vec![0],
            source: 0,
            device_kind: None,
            page: None,
        }];
        assert_eq!(
            panel_height(&rows, &sections),
            super::PANEL_BAND_HEIGHT
                + super::PANEL_HINT_BAR_HEIGHT
                + super::PANEL_GROUP_HEADER_HEIGHT
                + PANEL_ROW_HEIGHT
                + super::PANEL_COLUMN_GAP
                + qol_theme::SPACE_PAD
        );
        assert_eq!(
            super::chrome_height(&sections),
            super::PANEL_BAND_HEIGHT + super::PANEL_HINT_BAR_HEIGHT,
            "the chrome must not carry a filter row, so the window height cannot differ between filter states"
        );
    }

    #[test]
    fn gamepad_fields_expand_only_their_shared_settings_surface() {
        let regular = vec![row(RowControl::Toggle(false))];
        let gamepad = vec![row(RowControl::Gamepad {
            query: "controller_input".into(),
            monitor: GamepadMonitor::default(),
        })];

        assert_eq!(panel_width(&regular), super::PANEL_COMPACT_WIDTH);
        assert_eq!(panel_width(&gamepad), PANEL_GAMEPAD_WIDTH);
    }

    #[test]
    fn the_panel_never_asks_for_more_room_than_the_work_area_has() {
        let side_columns = super::components::DEVICE_LIST_WIDTH + super::PANEL_RAIL_WIDTH;
        let widest = PANEL_GAMEPAD_WIDTH + side_columns;
        assert_eq!(
            super::panel_width_on(PANEL_GAMEPAD_WIDTH, side_columns, 1280.0),
            1232.0
        );
        assert_eq!(
            super::panel_width_on(PANEL_GAMEPAD_WIDTH, side_columns, 1920.0),
            widest
        );
    }

    #[test]
    fn gamepad_rows_no_longer_resize_the_window() {
        let plain = vec![row(RowControl::Toggle(false))];
        let gamepad = vec![row(RowControl::Gamepad {
            query: "controller_input".into(),
            monitor: GamepadMonitor::default(),
        })];
        let sections = vec![RowSection {
            label: "General".into(),
            description: None,
            rows: vec![0],
            source: 0,
            device_kind: None,
            page: None,
        }];
        assert_eq!(
            panel_height(&gamepad, &sections),
            panel_height(&plain, &sections)
        );
    }

    #[test]
    fn panel_width_steps_up_for_the_content_it_has_to_hold() {
        let bare = vec![row(RowControl::Toggle(false))];
        let mut described = row(RowControl::Toggle(false));
        described.description = Some("a short one".into());
        let mut verbose = row(RowControl::Toggle(false));
        verbose.description = Some("x".repeat(super::PANEL_WIDE_DESCRIPTION_CHARS + 1));
        let listy = vec![row(RowControl::TextList(Vec::new()))];
        let layout_state = DisplayLayoutState::new(DisplayLayoutBindings::new(
            "layout",
            Some("modes".to_string()),
            "arrange",
            Some("set_mode".to_string()),
            None,
        ));
        let layout = vec![row(RowControl::DisplayLayout(Box::new(layout_state)))];

        assert_eq!(panel_width(&bare), super::PANEL_COMPACT_WIDTH);
        assert_eq!(panel_width(&[described]), PANEL_WIDTH);
        assert_eq!(panel_width(&[verbose]), super::PANEL_WIDE_WIDTH);
        assert_eq!(panel_width(&listy), super::PANEL_WIDE_WIDTH);
        assert_eq!(panel_width(&layout), super::PANEL_WIDE_WIDTH);
    }

    #[test]
    fn every_section_stacks_onto_one_page() {
        let rows = vec![
            row(RowControl::Toggle(false)),
            row(RowControl::Toggle(false)),
            row(RowControl::Toggle(false)),
        ];
        let plain = |label: &str, rows: Vec<usize>| RowSection {
            label: label.into(),
            description: None,
            rows,
            source: 0,
            device_kind: None,
            page: None,
        };
        let sections = vec![
            plain("One", vec![0]),
            plain("Two", vec![1]),
            plain("Three", vec![2]),
        ];

        assert_eq!(
            panel_height(&rows, &sections),
            super::chrome_height(&sections)
                + 3.0 * (super::PANEL_GROUP_HEADER_HEIGHT + PANEL_ROW_HEIGHT)
                + 5.0 * super::PANEL_COLUMN_GAP
                + qol_theme::SPACE_PAD
        );
        assert_eq!(rail_width(2), super::PANEL_RAIL_WIDTH);
        assert_eq!(rail_width(1), 0.0);
    }

    #[test]
    fn a_section_with_no_visible_rows_takes_no_room() {
        let rows = vec![row(RowControl::Toggle(false))];
        let plain = |label: &str, rows: Vec<usize>| RowSection {
            label: label.into(),
            description: None,
            rows,
            source: 0,
            device_kind: None,
            page: None,
        };
        let sections = vec![plain("One", vec![0]), plain("Empty", Vec::new())];

        assert_eq!(
            panel_height(&rows, &sections),
            super::chrome_height(&sections)
                + super::PANEL_GROUP_HEADER_HEIGHT
                + PANEL_ROW_HEIGHT
                + super::PANEL_COLUMN_GAP
                + qol_theme::SPACE_PAD
        );
    }

    #[test]
    fn stacked_sections_each_carry_their_own_header() {
        let rows = (0..12)
            .map(|_| row(RowControl::Toggle(false)))
            .collect::<Vec<_>>();
        let plain = |label: &str, rows: Vec<usize>| RowSection {
            label: label.into(),
            description: None,
            rows,
            source: 0,
            device_kind: None,
            page: None,
        };
        let sections = vec![
            plain("One", vec![0]),
            plain("Two", (1..12).collect::<Vec<_>>()),
        ];

        let first = super::PANEL_GROUP_HEADER_HEIGHT + PANEL_ROW_HEIGHT;
        let second = super::PANEL_GROUP_HEADER_HEIGHT + 11.0 * PANEL_ROW_HEIGHT;
        assert_eq!(
            panel_height(&rows, &sections),
            super::chrome_height(&sections)
                + first
                + second
                + 13.0 * super::PANEL_COLUMN_GAP
                + qol_theme::SPACE_PAD
        );
    }

    #[test]
    fn the_page_height_counts_every_gap_and_the_bottom_padding() {
        let rows = vec![
            row(RowControl::Toggle(false)),
            row(RowControl::Toggle(false)),
            row(RowControl::Toggle(false)),
        ];
        let sections = vec![RowSection {
            label: "General".into(),
            description: None,
            rows: vec![0, 1, 2],
            source: 0,
            device_kind: None,
            page: None,
        }];

        assert_eq!(
            panel_height(&rows, &sections),
            super::chrome_height(&sections)
                + super::PANEL_GROUP_HEADER_HEIGHT
                + 3.0 * PANEL_ROW_HEIGHT
                + 3.0 * super::PANEL_COLUMN_GAP
                + qol_theme::SPACE_PAD
        );
    }

    #[test]
    fn query_intervals_override_only_their_declared_query() {
        let runtime = super::SettingsRuntime::empty()
            .poll_every(std::time::Duration::from_secs(3))
            .poll_query_every("controller_input", std::time::Duration::from_millis(16));

        assert_eq!(
            runtime.query_interval("controller_input"),
            std::time::Duration::from_millis(16)
        );
        assert_eq!(
            runtime.query_interval("controllers_snapshot"),
            std::time::Duration::from_secs(3)
        );
    }

    #[test]
    fn stream_intervals_override_only_their_declared_stream() {
        let runtime = super::SettingsRuntime::empty()
            .throttle_stream("live_color", std::time::Duration::from_millis(250));

        assert_eq!(
            runtime.stream_interval("live_color"),
            std::time::Duration::from_millis(250)
        );
        assert_eq!(
            runtime.stream_interval("motor"),
            std::time::Duration::from_millis(100)
        );
    }

    #[test]
    fn activation_reuses_the_single_panel_window() {
        let cases = [
            (None, "plugin-a", ActivationDecision::Open),
            (Some("plugin-a"), "plugin-a", ActivationDecision::Focus),
            (Some("plugin-a"), "plugin-b", ActivationDecision::Replace),
        ];
        for (active, requested, expected) in cases {
            assert_eq!(
                activation_decision(active, requested),
                expected,
                "active={active:?} requested={requested}"
            );
        }
    }

    #[test]
    fn attention_payload_names_only_truthy_sources() {
        let payload = serde_json::json!({
            "qol-alt-tab": true,
            "qol-lights": false,
            "qol-launcher": 0,
            "qol-cli-sessions": 3,
            "qol-voice": "",
            "qol-shot": "1.63.1 -> 1.64.0",
            "qol-pointz": null,
            "qol-removeapp": [],
            "qol-keyremap": {},
        });

        let ids = super::attention_plugin_ids(&payload);

        assert!(ids.contains("qol-alt-tab"));
        assert!(ids.contains("qol-cli-sessions"));
        assert!(ids.contains("qol-shot"));
        assert_eq!(ids.len(), 3);
        for absent in [
            "qol-lights",
            "qol-launcher",
            "qol-voice",
            "qol-pointz",
            "qol-removeapp",
            "qol-keyremap",
        ] {
            assert!(!ids.contains(absent), "{absent} is not attention");
        }
    }

    #[test]
    fn attention_payload_outside_an_object_names_nothing() {
        for payload in [
            serde_json::Value::Null,
            serde_json::json!(true),
            serde_json::json!(2),
            serde_json::json!("updates"),
            serde_json::json!(["qol-lights"]),
        ] {
            assert!(super::attention_plugin_ids(&payload).is_empty());
        }
    }

    #[test]
    fn a_single_panel_marks_core_as_settings() {
        let core = SettingsPanel::single(
            qol_conventions::CORE_PANEL_ID.into(),
            String::new(),
            "qol".into(),
        );
        let plugin = SettingsPanel::single("plugin-x".into(), String::new(), "X".into());

        assert_eq!(core.sources[0].mark, qol_theme::Mark::Settings);
        assert_eq!(plugin.sources[0].mark, qol_theme::Mark::Qol);
    }

    #[test]
    fn custom_sources_do_not_require_a_settings_contract() {
        let source = PanelSource {
            plugin_id: "__core-shortcuts".into(),
            contract: String::new(),
            heading: "Shortcuts".into(),
            group: PanelSourceGroup::Core,
            custom: true,
            mark: qol_theme::Mark::Shortcuts,
        };
        let prepared = super::prepare_source(&source, SettingsRuntime::empty(), false).unwrap();

        assert!(prepared.rows.is_empty());
        assert!(prepared.sections.is_empty());
        assert_eq!(prepared.state.plugin_id, "__core-shortcuts");
    }

    #[test]
    fn a_skipped_source_reserves_no_rail_width() {
        let panel = SettingsPanel {
            sources: vec![
                PanelSource {
                    plugin_id: "__core-shortcuts".into(),
                    contract: String::new(),
                    heading: "Shortcuts".into(),
                    group: PanelSourceGroup::Core,
                    custom: true,
                    mark: qol_theme::Mark::Shortcuts,
                },
                PanelSource {
                    plugin_id: "plugin-broken".into(),
                    contract: "this is not a contract".into(),
                    heading: "Broken".into(),
                    group: PanelSourceGroup::Plugin,
                    custom: false,
                    mark: qol_theme::Mark::Qol,
                },
            ],
            heading: "Settings".into(),
            focus: None,
            attention: None,
            version: None,
            installed_plugins: None,
            dev: false,
        };

        let prepared = super::prepare_panel(
            panel,
            vec![SettingsRuntime::empty(), SettingsRuntime::empty()],
        )
        .expect("a broken source is skipped, not fatal");

        assert_eq!(prepared.sources.len(), 1, "the broken source is dropped");
        assert_eq!(
            rail_width(prepared.sources.len()),
            0.0,
            "sizing must not reserve a rail the body will not open"
        );
    }

    #[test]
    fn a_pages_contract_turns_its_source_into_a_custom_page() {
        let panel = SettingsPanel::single(
            "plugin-pages".into(),
            "schema_version = 1\n\n[pages]\nquery = \"pages\"\naction = \"press\"\n".into(),
            "Pages".into(),
        );

        let prepared = super::prepare_panel(panel, vec![SettingsRuntime::empty()])
            .expect("a pages contract prepares");

        assert!(prepared.panel.sources[0].custom);
        assert!(prepared.rows.is_empty());
        assert_eq!(
            prepared.sources[0].pages,
            Some(qol_config::contract::PagesSpec {
                query: "pages".into(),
                action: "press".into(),
            })
        );
    }

    #[test]
    fn settings_body_scroll_region_lets_content_exceed_viewport() {
        use taffy::geometry::Point;
        use taffy::style::{Dimension, LengthPercentage, Overflow};
        use taffy::{AvailableSpace, FlexDirection, NodeId, TaffyTree};

        fn dim(w: f32, h: f32) -> taffy::geometry::Size<Dimension> {
            taffy::geometry::Size {
                width: Dimension::length(w),
                height: Dimension::length(h),
            }
        }

        fn wide(h: f32) -> taffy::geometry::Size<Dimension> {
            taffy::geometry::Size {
                width: Dimension::percent(1.0),
                height: Dimension::length(h),
            }
        }

        fn gap4() -> taffy::geometry::Size<LengthPercentage> {
            taffy::geometry::Size {
                width: LengthPercentage::length(4.0),
                height: LengthPercentage::length(4.0),
            }
        }

        fn layout(rows_in_flex_viewport: bool) -> f32 {
            let mut tree: TaffyTree<()> = TaffyTree::new();
            let body = tree
                .new_leaf(if rows_in_flex_viewport {
                    taffy::style::Style {
                        size: wide(400.0),
                        overflow: Point {
                            x: Overflow::Visible,
                            y: Overflow::Scroll,
                        },
                        flex_direction: FlexDirection::Column,
                        gap: gap4(),
                        ..Default::default()
                    }
                } else {
                    taffy::style::Style {
                        display: taffy::style::Display::Block,
                        size: wide(400.0),
                        overflow: Point {
                            x: Overflow::Visible,
                            y: Overflow::Scroll,
                        },
                        ..Default::default()
                    }
                })
                .unwrap();

            let row_nodes: Vec<NodeId> = (0..12)
                .map(|_| {
                    tree.new_leaf(taffy::style::Style {
                        size: dim(500.0, 40.0),
                        ..Default::default()
                    })
                    .unwrap()
                })
                .collect();

            let list: Vec<NodeId> = if rows_in_flex_viewport {
                row_nodes
            } else {
                let wrapper = tree
                    .new_leaf(taffy::style::Style {
                        flex_direction: FlexDirection::Column,
                        gap: gap4(),
                        ..Default::default()
                    })
                    .unwrap();
                tree.set_children(wrapper, &row_nodes).unwrap();
                vec![wrapper]
            };
            tree.set_children(body, &list).unwrap();
            let root = tree
                .new_leaf(taffy::style::Style {
                    overflow: Point {
                        x: Overflow::Hidden,
                        y: Overflow::Hidden,
                    },
                    ..Default::default()
                })
                .unwrap();
            tree.set_children(root, &[body]).unwrap();
            tree.compute_layout(
                root,
                taffy::geometry::Size {
                    width: AvailableSpace::Definite(500.0),
                    height: AvailableSpace::Definite(500.0),
                },
            )
            .unwrap();
            let layout = tree.layout(body).unwrap();
            layout.content_size.height - layout.size.height
        }

        let direct_overflow = layout(true);
        let wrapped_overflow = layout(false);
        assert_eq!(
            direct_overflow, 0.0,
            "rows attached to a flex_col scroll viewport shrink to fit and lose all scroll room"
        );
        assert!(
            wrapped_overflow > 0.0,
            "a block scroll viewport over a flex_col wrapper must keep scroll room"
        );
    }

    #[test]
    fn pages_pick_the_size_until_the_user_resizes_then_only_the_minimum_can_grow_it() {
        use super::page_size_target;
        use gpui::{px, size};
        let page = size(px(760.0), px(640.0));
        let min = size(px(616.0), px(300.0));
        let cases = [
            (
                false,
                size(px(900.0), px(700.0)),
                Some(page),
                "never resized: the page decides",
            ),
            (
                true,
                size(px(900.0), px(700.0)),
                None,
                "resized and above the minimum: kept",
            ),
            (
                true,
                size(px(500.0), px(700.0)),
                Some(size(px(616.0), px(700.0))),
                "resized below a wider page minimum: only the width grows",
            ),
            (
                true,
                size(px(500.0), px(200.0)),
                Some(min),
                "resized below both minimums: grows to the minimum",
            ),
        ];
        for (user_sized, current, expected, note) in cases {
            assert_eq!(
                page_size_target(user_sized, page, current, min),
                expected,
                "{note}"
            );
        }
    }

    #[test]
    fn the_minimum_keeps_the_compact_body_beside_the_rail_and_device_list() {
        use super::{panel_min_size, PANEL_COMPACT_WIDTH, PANEL_MIN_HEIGHT, PANEL_RAIL_WIDTH};
        use crate::settings_panel::components::DEVICE_LIST_WIDTH;
        use gpui::{px, size};
        let roomy = size(px(1400.0), px(720.0));
        assert_eq!(PANEL_MIN_HEIGHT, 300.0);
        assert_eq!(
            panel_min_size(PANEL_RAIL_WIDTH + DEVICE_LIST_WIDTH, roomy),
            size(
                px(PANEL_COMPACT_WIDTH + PANEL_RAIL_WIDTH + DEVICE_LIST_WIDTH),
                px(PANEL_MIN_HEIGHT)
            )
        );
        let small_page = size(px(420.0), px(240.0));
        assert_eq!(panel_min_size(0.0, small_page), small_page);
    }
}

#[cfg(test)]
mod design_conformance {
    use super::{PANEL_RAIL_WIDTH, PANEL_WIDE_WIDTH};

    #[test]
    fn panel_wide_width_matches_deck() {
        assert_eq!(PANEL_WIDE_WIDTH, 760.0, "deck settings mock is w760");
    }

    #[test]
    fn rail_width_matches_deck() {
        assert_eq!(PANEL_RAIL_WIDTH, 196.0, "deck rail is 196");
    }
}
