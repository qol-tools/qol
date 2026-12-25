mod card_slider;
mod choose_card;
mod display_frame;
mod display_layout_card;
mod entries_carry;
mod list_card;
mod placement_card;
mod slider_flights;
mod stored_values;
mod structured_list_editor;
mod subpages;

use crate::key::Key;
use list_card::{SLIDER_DISPATCH_INTERVAL, SLIDER_HOLD_DURATION};
use slider_flights::SliderFlights;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use futures::StreamExt as _;
use gpui::prelude::FluentBuilder;
use gpui::*;

use super::components::{
    floating_card, rail_scrim_layer, settings_band_bar, settings_card, settings_filter_field,
    settings_filter_overlay,
};
use super::components::{
    one_line, paint_settings_selection, qr_code_display, rail_caption, rail_caption_height,
    rail_item_label, settings_accent_dot, settings_action_spinner, settings_action_word,
    settings_block_header, settings_destroy_label_group, settings_error_line,
    settings_finder_empty, settings_page, settings_query_spinner, settings_selected_text,
    settings_swatch, settings_tag, settings_tagged_label_group, settings_value_text, ChoiceArt,
    RowGround, SettingsFeedback, SettingsGroupHeader, SettingsHint, SettingsHintBar,
    SettingsQuestion, SettingsRow, SettingsToggle, SettingsValueTone, SettingsWell, SliderFlavor,
};
use super::components::{
    settings_device_kind, settings_device_list, DeviceLight, SettingsDeviceEntry,
};
use super::devices::Presence;
use super::display_layout::DisplayLayoutState;
use super::form_nav::{adjacent_visible_row, escape_step, intent, EscapeStep, Intent};
use super::number_slider::edit::horizontal_step_direction;
use super::number_slider::numbers::{
    format_number, parsed_number, pending_edit_on_scrub, slider_fraction, PendingEdit,
};
use super::number_slider::{
    compact_track, number_key, FieldLook, NumberEdit, NumberKey, NumberRelease, NumberSlider,
    NumberSpec, Scrub, SliderField,
};
use super::object_array_row::ObjectArrayState;
use super::persistence::{panel_base, save_values};
use super::rows::{
    absent_reason, answers_absent, apply_level_query, apply_runtime_query, filtered_list_items,
    inline_row_matches, inline_selected_ids, is_inline_list, item_control_index,
    item_control_value, level_query_names, merged_config, query_flag_value,
    restore_inline_selected, retire_number_holds, row_action, row_query_names, row_streams,
    row_value_source, stream_gated, Row, RowControl, RowQueryState, RowSection, SliderHold,
    ITEM_ROW_DANGER, ITEM_ROW_MEMBER,
};
use super::scroll_memory::ScrollMemory;
use super::{
    AttentionFeed, CustomPanelCallback, CustomPanelContext, CustomPanelFactory,
    CustomPanelInvalidator, CustomPanelNotifier, CustomPanelView, PanelSourceGroup,
    SettingsDestination, SettingsPanel, SettingsRuntime, SourceState,
};
use crate::color_wheel::{ColorWheel, ColorWheelPopup, WheelCallbacks, WheelStyle};
use crate::crumb_trail::CrumbTrail;
use crate::deck::{self, Motion as DeckMotion, Slide as DeckSlide};
use crate::gamepad::gamepad_panel;
use crate::kit::Kit;
use crate::phantom_nav::{NavAxis, PhantomNavGuard};
use crate::pictures::PictureContext;
use crate::status_indicator::StatusIndicator;
use crate::surface::{DragGestureState, PanelDragArea, SurfaceDismisser};

type QueryResult = Result<serde_json::Value, String>;
type SampledQueryResults = std::sync::Arc<qol_sync::Mutex<Vec<(String, QueryResult)>>>;

const FAST_QUERY_INTERVAL: std::time::Duration = std::time::Duration::from_millis(100);
const LEVEL_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(100);
struct SamplerControl {
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    visible: std::sync::Arc<std::sync::atomic::AtomicBool>,
    nudges: futures::channel::mpsc::UnboundedReceiver<()>,
}

const PUSHED_QUERY_IDLE: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);
const FILTER_OVERLAY_HEIGHT: f32 = super::PANEL_FILTER_HEIGHT + qol_theme::SPACE_GUTTER;
const LIST_FIT_MIN_VISIBLE: usize = 3;
const RAIL_CARD_OVERLAP: f32 = 98.0;
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum PanelFocus {
    Sources,
    Body,
}

fn focus_level(source_menu: bool, sources: usize) -> PanelFocus {
    if source_menu && sources > 1 {
        PanelFocus::Sources
    } else {
        PanelFocus::Body
    }
}

fn rail_covered(focus: PanelFocus, rail_kept: bool) -> bool {
    focus == PanelFocus::Body && !rail_kept
}

const RAIL_SECTION_OPACITY: f32 = qol_theme::OPACITY_REST;
const RAIL_ITEM_MIN_HEIGHT: f32 = qol_theme::HEIGHT_INLINE;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum TransitionAction {
    Animate,
    Snap,
}

#[derive(Debug, Default)]
struct TransitionTracker {
    step: usize,
    started: Option<std::time::Instant>,
    snapped: bool,
}

impl TransitionTracker {
    fn state_changed(&mut self, changed: bool, now: std::time::Instant) {
        let Some(action) = transition_policy(transition_in_flight(self.started, now), changed)
        else {
            return;
        };
        match action {
            TransitionAction::Animate => {
                self.step = self.step.wrapping_add(1);
                self.started = Some(now);
                self.snapped = false;
            }
            TransitionAction::Snap => self.snapped = true,
        }
    }
}

fn transition_policy(in_flight: bool, state_changed: bool) -> Option<TransitionAction> {
    if !state_changed {
        return None;
    }
    if in_flight {
        return Some(TransitionAction::Snap);
    }
    Some(TransitionAction::Animate)
}

fn transition_in_flight(started: Option<std::time::Instant>, now: std::time::Instant) -> bool {
    started.is_some_and(|started| now.duration_since(started) < qol_theme::Motion::SETTLE.duration)
}

/// Collapses the states of every query a row depends on into the one the row
/// should show. Unavailable wins over loading and loading wins over ready. A
/// query the polled source has not answered yet is loading, so the row never
/// passes its contract default off as the live value.
fn rollup_query_state<'a>(
    states: impl Iterator<Item = Option<&'a RowQueryState>>,
    polled: bool,
) -> RowQueryState {
    let mut rolled = RowQueryState::Idle;
    for state in states {
        match state {
            Some(RowQueryState::Unavailable(message)) => {
                return RowQueryState::Unavailable(message.clone());
            }
            Some(RowQueryState::Loading) => rolled = RowQueryState::Loading,
            None | Some(RowQueryState::Idle) if polled => rolled = RowQueryState::Loading,
            Some(RowQueryState::Ready) if rolled == RowQueryState::Idle => {
                rolled = RowQueryState::Ready
            }
            _ => {}
        }
    }
    rolled
}

/// A row that heard back but whose own value came back null controls
/// something that is not there, so it is unavailable rather than at its default.
fn absent_when_null(
    state: RowQueryState,
    row: &Row,
    applied: &AppliedQueryPayloads,
) -> RowQueryState {
    let absent = row_value_source(&row.control)
        .is_some_and(|(query, path)| applied.answered_absent(row.source, query, path));
    if state == RowQueryState::Ready && absent {
        return RowQueryState::Absent;
    }
    state
}

fn row_description(
    row: &Row,
    state: &RowQueryState,
    applied: &AppliedQueryPayloads,
) -> Option<SharedString> {
    let reason = row_value_source(&row.control)
        .filter(|_| *state == RowQueryState::Absent)
        .and_then(|(query, path)| applied.absent_reason(row.source, query, path));
    reason
        .or(row.description.as_deref())
        .map(|text| SharedString::from(text.to_owned()))
}

fn query_is_due(due: Option<std::time::Instant>, now: std::time::Instant) -> bool {
    due.is_none_or(|due| due <= now)
}

fn due_query_indices(due: &[Option<std::time::Instant>], now: std::time::Instant) -> Vec<usize> {
    due.iter()
        .enumerate()
        .filter_map(|(index, due)| query_is_due(*due, now).then_some(index))
        .collect()
}

#[derive(Debug, Default)]
struct HeightCache {
    revision: u64,
    cached: Option<f32>,
}

impl HeightCache {
    fn value(&mut self, revision: u64, compute: impl FnOnce() -> f32) -> f32 {
        if self.cached.is_none() || self.revision != revision {
            self.revision = revision;
            self.cached = Some(compute());
        }
        self.cached.unwrap()
    }
}

#[derive(Default)]
struct SampleSignal {
    state: qol_sync::Mutex<SampleSignalState>,
    requested: qol_sync::Condvar,
}

#[derive(Default)]
struct SampleSignalState {
    requested: bool,
    stopped: bool,
}

impl SampleSignal {
    fn request(&self) {
        let mut state = self.state.lock();
        state.requested = true;
        self.requested.notify_one();
    }

    fn stop(&self) {
        let mut state = self.state.lock();
        state.stopped = true;
        self.requested.notify_one();
    }

    fn wait_for_request(&self) -> bool {
        let mut state = self.state.lock();
        while !state.requested && !state.stopped {
            state = self.requested.wait(state);
        }
        state.requested = false;
        !state.stopped
    }
}

type ParentLink = Rc<RefCell<WeakEntity<SettingsPanelView>>>;

/// The custom pages of a panel that is being rebuilt, so the rebuilt panel
/// shows the same page instances with their state intact.
#[derive(Default)]
pub(super) struct CarriedPages {
    link: Option<ParentLink>,
    views: Vec<(String, CustomPanelView)>,
    source_menu: bool,
}

pub(super) struct SettingsPanelView {
    panel: SettingsPanel,
    parent_link: ParentLink,
    stack: Vec<Level>,
    runtime: SettingsRuntime,
    runtime_queries: Vec<String>,
    sources: Vec<SourceState>,
    selected_source: usize,
    /// The source the body is actually showing. It lags `selected_source`
    /// while the rail is moving, so scrolling past a plugin never materialises
    /// its page.
    materialized_source: usize,
    source_settle_generation: u64,
    source_menu: bool,
    rail_kept: bool,
    rail_transition: TransitionTracker,
    rail_scroll: crate::scroll_list::SelectionScroll,
    deck_transition: TransitionTracker,
    deck_motion: Option<DeckMotion>,
    closing: bool,
    back_target: Option<usize>,
    pending_toggle: Option<subpages::PendingToggle>,
    drag_gesture: Rc<RefCell<DragGestureState>>,
    card_marks: Vec<Option<f32>>,
    render_level: std::cell::Cell<usize>,
    height_cap: f32,
    screen_aspect: f32,
    min_size: Size<Pixels>,
    width_room: f32,
    height_revision: u64,
    height_cache: HeightCache,
    save_error: Option<String>,
    filter: String,
    filter_open: bool,
    wheel_generation: u64,
    runtime_poll_generation: u64,
    slider_dispatch_generation: std::collections::HashMap<(usize, String), u64>,
    slider_drag: Option<(usize, String)>,
    number_slider: NumberSlider<(usize, String)>,
    card_slider: NumberSlider<(usize, String)>,
    slider_pending: std::collections::HashSet<(usize, String)>,
    slider_holds: std::collections::HashMap<(usize, String), SliderHold>,
    slider_flights: SliderFlights<(usize, String), SliderDispatch>,
    frame_paced_samples: Option<SampledQueryResults>,
    applied_query_payloads: AppliedQueryPayloads,
    /// Per-source query freshness, so a row backed by a wedged daemon can say
    /// so instead of silently rendering its contract default. Keyed by source
    /// because query names repeat across plugins.
    query_states: std::collections::HashMap<(usize, String), RowQueryState>,
    frame_pump_armed: bool,
    subscriptions: Vec<Subscription>,
    motion_tick: Option<std::time::Instant>,
    sample_signal: Option<std::sync::Arc<SampleSignal>>,
    sampler_stop: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    sampler_nudges: Vec<futures::channel::mpsc::UnboundedSender<()>>,
    poll_visible: std::sync::Arc<std::sync::atomic::AtomicBool>,
    dismisser: SurfaceDismisser,
    scroll_memory: ScrollMemory,
    kit: Kit,
    streams: Vec<super::stream::StreamClient>,
    focus_handle: FocusHandle,
    nav_guard: PhantomNavGuard,
    custom_views: Vec<Option<CustomPanelView>>,
    body_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    device_scroll: ScrollHandle,
    display_layout_stage: Rc<Cell<(f32, f32)>>,
    display_layout_press: Option<(String, Point<Pixels>)>,
    placement_stage: Rc<Cell<Option<Bounds<Pixels>>>>,
    placement_drag: Option<placement_card::PlacementDrag>,
    placement_presses: u64,
    display_layout_motion: display_layout_card::DisplayLayoutMotion,
    display_settle: super::commit::Settle,
    display_layout_left: Option<display_layout_card::DisplayLayoutLeft>,
    monitor_frame: Option<crate::monitor_frame::MonitorFrame>,
    frame_asked: Option<crate::MonitorBounds>,
    frame_warned: bool,
    attention: std::collections::HashSet<String>,
    attention_error_logged: bool,
    values_generation: u64,
}

pub(super) struct SettingsPanelState {
    pub(super) rows: Vec<Row>,
    pub(super) sections: Vec<RowSection>,
    pub(super) sources: Vec<SourceState>,
    pub(super) query_states: std::collections::HashMap<(usize, String), RowQueryState>,
    /// What the focused source answered while the panel was prepared, so a
    /// row whose value came back null is unavailable from the first frame.
    pub(super) opening_answers: Vec<(String, QueryResult)>,
    pub(super) height_cap: f32,
    pub(super) screen_aspect: f32,
    pub(super) min_size: Size<Pixels>,
    pub(super) width_room: f32,
}

enum ActiveControl {
    Edit(NumberEdit),
    Wheel(WheelControl),
}

struct Level {
    rows: Vec<Row>,
    sections: Vec<RowSection>,
    selected: usize,
    active_section: Option<usize>,
    selected_section: usize,
    body_scroll: crate::scroll_list::SelectionScroll,
    active_control: Option<ActiveControl>,
    row_bounds: Vec<Rc<Cell<Option<Bounds<Pixels>>>>>,
    header: LevelHeader,
    origin_row: Option<usize>,
    object_array: Option<ObjectArrayState>,
    display_layout: Option<DisplayLayoutState>,
    list_card: bool,
    live_card: bool,
    choose: Option<choose_card::ChooseState>,
    entries: Option<structured_list_editor::EntriesCard>,
    form: Option<super::entry_form::EntryForm>,
    question: Option<SettingsQuestion<super::entry_form::FormAnswer>>,
    list_item: Option<ListItemCard>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum LevelHeader {
    Root,
    Card(SettingsDestination),
    Page(SettingsDestination),
}

impl Level {
    fn is_page(&self) -> bool {
        matches!(self.header, LevelHeader::Page(_))
    }
}

struct ListItemCard {
    origin_row: usize,
    item_id: String,
}

struct WheelControl {
    generation: u64,
    row: usize,
    value: String,
    popup: WindowHandle<ColorWheelPopup>,
}

const FILTER_KEY: Key = Key::symbol('/');

fn closes_window(keystroke: &gpui::Keystroke) -> bool {
    let modifiers = &keystroke.modifiers;
    keystroke.key == "w"
        && modifiers.platform
        && !modifiers.control
        && !modifiers.alt
        && !modifiers.shift
}

impl SettingsPanelView {
    pub(super) fn new(
        panel: SettingsPanel,
        state: SettingsPanelState,
        dismisser: SurfaceDismisser,
        custom_factories: Vec<(String, CustomPanelFactory)>,
        notify: CustomPanelNotifier,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new_carrying(
            panel,
            state,
            dismisser,
            custom_factories,
            notify,
            CarriedPages::default(),
            cx,
        )
    }

    pub(super) fn new_carrying(
        panel: SettingsPanel,
        state: SettingsPanelState,
        dismisser: SurfaceDismisser,
        custom_factories: Vec<(String, CustomPanelFactory)>,
        notify: CustomPanelNotifier,
        carried: CarriedPages,
        cx: &mut Context<Self>,
    ) -> Self {
        let CarriedPages {
            link,
            views: mut carried_views,
            source_menu: carried_source_menu,
        } = carried;
        let parent_link = link.unwrap_or_else(|| Rc::new(RefCell::new(cx.weak_entity())));
        *parent_link.borrow_mut() = cx.weak_entity();
        let row_bounds = (0..state.rows.len())
            .map(|_| Rc::new(Cell::new(None)))
            .collect();
        let focused_source = panel.focused_index();
        let has_many_sources = state.sources.len() > 1;
        let runtime_queries = super::source_queries(&state.rows, focused_source, &state.sources);
        cx.on_release(|view, cx| view.close_wheel_popup(cx))
            .detach();
        let mut sources = state.sources;
        if let Some(pane) = sources
            .get_mut(focused_source)
            .and_then(|source| source.devices.as_mut())
        {
            for (query, answer) in &state.opening_answers {
                if let (true, Ok(value)) = (query == &pane.query, answer) {
                    pane.answer(value);
                }
            }
        }
        let root = Level {
            rows: state.rows,
            sections: state.sections,
            selected: 0,
            active_section: None,
            selected_section: 0,
            body_scroll: crate::scroll_list::SelectionScroll::new(),
            active_control: None,
            row_bounds,
            header: LevelHeader::Root,
            origin_row: None,
            object_array: None,
            display_layout: None,
            list_card: false,
            live_card: false,
            choose: None,
            entries: None,
            form: None,
            question: None,
            list_item: None,
        };
        let stream_token = std::env::var(qol_conventions::ENV_HTTP_TOKEN)
            .ok()
            .filter(|token| !token.is_empty());
        let mut view = Self {
            panel,
            parent_link: Rc::clone(&parent_link),
            runtime: sources
                .get(focused_source)
                .map(|source| source.runtime.clone())
                .unwrap_or_else(SettingsRuntime::empty),
            runtime_queries,
            streams: sources
                .iter()
                .map(|source| {
                    super::stream::StreamClient::new(
                        source
                            .daemon_port
                            .map(|port| format!("ws://127.0.0.1:{port}")),
                        stream_token.clone(),
                    )
                })
                .collect(),
            sources,
            selected_source: focused_source,
            materialized_source: focused_source,
            source_settle_generation: 0,
            source_menu: has_many_sources,
            rail_kept: false,
            rail_transition: TransitionTracker::default(),
            rail_scroll: crate::scroll_list::SelectionScroll::new(),
            deck_transition: TransitionTracker::default(),
            closing: false,
            back_target: None,
            pending_toggle: None,
            drag_gesture: Rc::new(RefCell::new(DragGestureState::new(4.0))),
            card_marks: Vec::new(),
            render_level: std::cell::Cell::new(usize::MAX),
            deck_motion: None,
            height_cap: state.height_cap,
            screen_aspect: state.screen_aspect,
            min_size: state.min_size,
            width_room: state.width_room,
            height_revision: 0,
            height_cache: HeightCache::default(),
            save_error: None,
            filter: String::new(),
            filter_open: false,
            stack: vec![root],
            wheel_generation: 0,
            runtime_poll_generation: 0,
            slider_dispatch_generation: std::collections::HashMap::new(),
            slider_drag: None,
            number_slider: NumberSlider::default(),
            card_slider: NumberSlider::default(),
            slider_pending: std::collections::HashSet::new(),
            slider_holds: std::collections::HashMap::new(),
            slider_flights: SliderFlights::default(),
            frame_paced_samples: None,
            applied_query_payloads: AppliedQueryPayloads::seeded(
                focused_source,
                state.opening_answers,
            ),
            query_states: state.query_states,
            frame_pump_armed: false,
            subscriptions: Vec::new(),
            motion_tick: None,
            sample_signal: None,
            sampler_stop: None,
            sampler_nudges: Vec::new(),
            poll_visible: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)),
            dismisser: dismisser.clone(),
            scroll_memory: dismisser.view_state(),
            kit: crate::kit::kit(),
            focus_handle: cx.focus_handle(),
            nav_guard: PhantomNavGuard::new(),
            custom_views: Vec::new(),
            body_bounds: Rc::new(Cell::new(None)),
            device_scroll: ScrollHandle::new(),
            display_layout_stage: Rc::new(Cell::new((0.0, 0.0))),
            display_layout_press: None,
            placement_stage: Rc::new(Cell::new(None)),
            placement_drag: None,
            placement_presses: 0,
            display_layout_motion: Default::default(),
            display_settle: super::commit::Settle::default(),
            display_layout_left: None,
            monitor_frame: None,
            frame_asked: None,
            frame_warned: false,
            attention: std::collections::HashSet::new(),
            attention_error_logged: false,
            values_generation: 0,
        };
        let hidden = cx.weak_entity();
        dismisser.on_dismiss(move |app| {
            let _ = hidden.update(app, |view, cx| view.window_left(cx));
        });
        let change_link = Rc::clone(&parent_link);
        let on_change: CustomPanelInvalidator = Rc::new(move |app| {
            let parent = change_link.borrow().clone();
            app.defer(move |app| {
                let _ = parent.update(app, |_, cx| cx.notify());
            });
        });
        view.custom_views = view
            .panel
            .sources
            .iter()
            .enumerate()
            .map(|(index, source)| {
                if let Some(carried) = carried_views
                    .iter()
                    .position(|(plugin_id, _)| plugin_id == &source.plugin_id)
                {
                    return Some(carried_views.swap_remove(carried).1);
                }
                custom_factories
                    .iter()
                    .find(|(plugin_id, _)| plugin_id == &source.plugin_id)
                    .map(|(_, factory)| Rc::clone(factory))
                    .or_else(|| {
                        let state = view.sources.get(index)?;
                        let spec = state.pages.clone()?;
                        Some(super::pages::factory(
                            source.heading.clone(),
                            spec,
                            state.runtime.clone(),
                        ))
                    })
                    .map(|factory| {
                        let back_link = Rc::clone(&parent_link);
                        let on_back: CustomPanelCallback = Rc::new(move |window, app| {
                            let parent = back_link.borrow().clone();
                            let _ = parent.update(app, |view, cx| view.custom_back(window, cx));
                        });
                        factory(
                            CustomPanelContext {
                                dismisser: dismisser.clone(),
                                on_back,
                                notify: Rc::clone(&notify),
                                on_change: Rc::clone(&on_change),
                            },
                            cx,
                        )
                    })
            })
            .collect();
        let focused_source = view.panel.focused_index();
        let fallback_section = (0..view.level().sections.len())
            .find(|index| !view.section_visible_rows(*index).is_empty());
        let selected_section = (0..view.level().sections.len())
            .find(|index| {
                let section = &view.level().sections[*index];
                section.source == focused_source && !view.section_visible_rows(*index).is_empty()
            })
            .or(fallback_section)
            .unwrap_or(0);
        view.level_mut().selected_section = selected_section;
        let first_visible = view.current_visible_rows().into_iter().next().unwrap_or(0);
        view.level_mut().selected = first_visible;
        if view.panel_names_a_source() && !carried_source_menu {
            view.set_source_menu(false);
            view.open_selected_section();
        }
        view.resume_runtime_poll(cx);
        view.answer_other_pages(cx);
        view.restore_page_scroll();
        view
    }

    fn restore_page_scroll(&self) {
        let Some(page) = self.selected_source_id() else {
            return;
        };
        let offset = self.scroll_memory.offset(page);
        if offset > 0.0 {
            self.stack[0]
                .body_scroll
                .handle()
                .set_offset(point(px(0.0), px(-offset)));
        }
    }

    fn remember_page_scroll(&mut self, cx: &mut Context<Self>) {
        let Some(page) = self.selected_source_id().map(str::to_string) else {
            return;
        };
        let offset = -f32::from(self.stack[0].body_scroll.handle().offset().y);
        if self.scroll_memory.set(&page, offset) {
            self.dismisser.record_view_state(&self.scroll_memory, cx);
        }
    }

    fn level(&self) -> &Level {
        let index = self.render_level.get().min(self.stack.len() - 1);
        &self.stack[index]
    }

    fn level_mut(&mut self) -> &mut Level {
        self.stack.last_mut().expect("stack never empty")
    }

    fn root(&self) -> &Level {
        self.stack.first().expect("stack never empty")
    }

    fn root_mut(&mut self) -> &mut Level {
        self.stack.first_mut().expect("stack never empty")
    }

    fn rows_of(&self, level: usize) -> &[Row] {
        let index = level.min(self.stack.len() - 1);
        let owner = if self.stack[index].is_page() {
            0
        } else {
            index
        };
        &self.stack[owner].rows
    }

    fn rows_of_mut(&mut self, level: usize) -> &mut [Row] {
        let index = level.min(self.stack.len() - 1);
        let owner = if self.stack[index].is_page() {
            0
        } else {
            index
        };
        &mut self.stack[owner].rows
    }

    fn level_rows(&self) -> &[Row] {
        self.rows_of(self.render_level.get())
    }

    fn level_rows_mut(&mut self) -> &mut [Row] {
        let top = self.stack.len() - 1;
        self.rows_of_mut(top)
    }

    fn source_for(&self, row: usize) -> Option<&SourceState> {
        let source = self.level_rows().get(row)?.source;
        self.sources.get(source)
    }

    fn root_source_for(&self, row: usize) -> Option<&SourceState> {
        let source = self.root().rows.get(row)?.source;
        self.sources.get(source)
    }

    fn stream_for(&self, row: usize) -> Option<&super::stream::StreamClient> {
        let source = self.level_rows().get(row)?.source;
        self.streams.get(source)
    }

    fn send_stream_frame(&self, row: usize, frame: String) {
        let Some(row) = self.level_rows().get(row) else {
            return;
        };
        let (Some(stream), Some(source), Some(name)) = (
            self.streams.get(row.source),
            self.sources.get(row.source),
            row.stream.as_deref(),
        ) else {
            return;
        };
        stream.send(name, source.runtime.stream_interval(name), frame);
    }

    fn current_visible_rows(&self) -> Vec<usize> {
        let visible = filtered_visible_rows(
            self.level_rows(),
            &self.level().sections,
            self.sources.len(),
            self.filter_needle().as_deref(),
            self.materialized_source,
        );
        let hidden: Vec<usize> = self
            .level()
            .sections
            .iter()
            .filter(|section| !self.section_shown(section))
            .flat_map(|section| section.rows.iter().copied())
            .collect();
        visible
            .into_iter()
            .filter(|row| !hidden.contains(row))
            .collect()
    }

    fn filtering(&self) -> bool {
        self.filter_needle().is_some()
    }

    fn filter_needle(&self) -> Option<String> {
        let needle = self.filter.trim().to_lowercase();
        if needle.is_empty() {
            return None;
        }
        Some(needle)
    }

    fn section_filtered_rows(&self, index: usize) -> Vec<usize> {
        let visible = self.section_visible_rows(index);
        let Some(needle) = self.filter_needle() else {
            return visible;
        };
        visible
            .into_iter()
            .filter(|row| row_matches(&self.level_rows()[*row], &needle))
            .collect()
    }

    fn set_panel_filter(&mut self, next: String) {
        self.filter = next;
        let visible = self.current_visible_rows();
        let selected = self.level().selected;
        let filtering = self.filtering();
        let first_item = self.list_card_offset();
        self.level_mut().selected = filtered_selection(&visible, selected, filtering, first_item);
        self.resync_scroll();
    }

    fn open_filter(&mut self, seed: Option<String>) {
        self.filter_open = true;
        if self.rail_has_key_focus() {
            self.set_source_menu(false);
        }
        if let Some(seed) = seed {
            self.set_panel_filter(seed);
        }
        self.resync_scroll();
    }

    fn handle_panel_filter_key(&mut self, key: &str, key_char: Option<&str>) -> bool {
        match key {
            "escape" => {
                self.filter_open = false;
                self.set_panel_filter(String::new());
                if self.sources.len() > 1 && self.finder().is_none() {
                    self.set_source_menu(true);
                }
                true
            }
            "enter" | "return" | "tab" => {
                self.filter_open = false;
                self.resync_scroll();
                !filter_close_activates(key)
            }
            "backspace" => {
                let mut next = self.filter.clone();
                next.pop();
                self.set_panel_filter(next);
                true
            }
            "up" | "down" => false,
            _ => match key_char.filter(|text| !text.chars().any(char::is_control)) {
                Some(text) => {
                    let next = format!("{}{text}", self.filter);
                    self.set_panel_filter(next);
                    true
                }
                None => false,
            },
        }
    }

    fn fit_lists(&mut self) {
        for (index, visible_items) in list_fit_updates(
            &self.root().rows,
            &self.root().sections,
            self.materialized_source,
            self.height_cap,
        ) {
            if let RowControl::List { list, .. } = &mut self.root_mut().rows[index].control {
                list.max_visible = visible_items;
            }
        }
    }

    fn window_height(&mut self) -> f32 {
        let revision = self.height_revision;
        self.height_cache.value(revision, || {
            let rows = &self.stack[0].rows;
            let sections = &self.stack[0].sections;
            let source_count = self.sources.len();
            let height_cap = self.height_cap;
            (0..source_count.max(1))
                .map(|source| source_window_height_for(rows, sections, source, height_cap))
                .fold(0.0f32, f32::max)
        })
    }

    fn rail_is_open(&self) -> bool {
        rail_open(self.sources.len(), self.filtering())
    }

    fn focus_level(&self) -> PanelFocus {
        focus_level(self.source_menu, self.sources.len())
    }

    /// Where keyboard focus belongs, decided from panel state alone: the custom body while a core
    /// tool page is open, otherwise the panel itself (rail or contract body).
    /// Hands the custom pages to the panel that replaces this one.
    pub(super) fn take_pages(&mut self) -> CarriedPages {
        let views = self
            .panel
            .sources
            .iter()
            .zip(std::mem::take(&mut self.custom_views))
            .filter_map(|(source, view)| view.map(|view| (source.plugin_id.clone(), view)))
            .collect();
        CarriedPages {
            link: Some(Rc::clone(&self.parent_link)),
            views,
            source_menu: self.source_menu,
        }
    }

    pub(super) fn selected_source_id(&self) -> Option<&str> {
        self.sources
            .get(self.selected_source)
            .map(|source| source.plugin_id.as_str())
    }

    /// Focuses this panel after it replaced another one in the same window,
    /// whose focus handle no longer exists.
    pub(super) fn take_focus(&self, window: &mut Window) {
        self.focus_the_target(window);
    }

    fn focus_target(&self) -> FocusHandle {
        if self.body_has_focus() && self.custom_page_shown() {
            if let Some(custom) = self.custom_view() {
                return custom.focus_handle.clone();
            }
        }
        self.focus_handle.clone()
    }

    /// The only place settings scope moves gpui focus. Runs after every transition and on every
    /// render: when focus is inside the panel but not on the target, move it there.
    fn reconcile_focus(&self, window: &mut Window, cx: &App) {
        if self.focus_handle.contains_focused(window, cx) {
            self.focus_the_target(window);
        }
    }

    fn focus_the_target(&self, window: &mut Window) {
        let target = self.focus_target();
        if !target.is_focused(window) {
            window.focus(&target);
        }
    }

    fn can_ascend(&self) -> bool {
        !matches!(self.focus_level(), PanelFocus::Sources) && self.sources.len() > 1
    }

    fn ascend(&mut self) -> bool {
        if !self.can_ascend() {
            return false;
        }
        self.set_source_menu(true);
        true
    }

    fn pop_card(&mut self, cx: &mut Context<Self>) {
        self.drop_slider_press();
        if self.level().display_layout.is_some() {
            self.close_display_layout(cx);
        }
        self.put_down();
        if self.closing {
            self.closing = false;
            self.finish_pop(cx);
        }
        if self.stack.len() < 2 {
            return;
        }
        if self.custom_view().is_some() {
            self.finish_pop(cx);
            return;
        }
        self.closing = true;
        self.deck_transition
            .state_changed(true, std::time::Instant::now());
        self.deck_motion = Some(DeckMotion::Pop);
        deck::after_transition(cx, |this, cx| {
            if !this.closing {
                return;
            }
            this.closing = false;
            this.finish_pop(cx);
        });
        cx.notify();
    }

    fn finish_pop(&mut self, cx: &mut Context<Self>) {
        self.drop_slider_press();
        if self.stack.len() > 1 && self.level().live_card {
            self.sync_live_card_to_root();
        }
        if pop_level(&mut self.stack).is_some() {
            self.card_marks.pop();
            #[cfg(debug_assertions)]
            qol_runtime::probe!(
                "SETTINGS_NAV",
                "phase=card-pop depth={}",
                self.stack.len() - 1
            );
            let visible = self.current_visible_rows();
            let selected = self.level().selected;
            self.level_mut().selected = clamp_selected(&visible, selected);
            self.sync_scroll();
            cx.notify();
        }
        if let Some(target) = self.back_target {
            if target < self.stack.len() - 1 {
                if !self.raise_top_form_question(cx) {
                    self.pop_card(cx);
                }
            } else {
                self.back_target = None;
            }
        }
    }

    fn back_to(&mut self, level: usize, _window: &mut Window, cx: &mut Context<Self>) {
        if level >= self.stack.len() - 1 {
            return;
        }
        self.back_target = Some(level);
        if self.raise_top_form_question(cx) {
            cx.notify();
            return;
        }
        self.pop_card(cx);
    }

    fn rail_has_key_focus(&self) -> bool {
        !matches!(self.focus_level(), PanelFocus::Body)
    }

    fn section_visible_rows(&self, index: usize) -> Vec<usize> {
        let Some(section) = self.level().sections.get(index) else {
            return Vec::new();
        };
        if !self.section_shown(section) {
            return Vec::new();
        }
        section
            .rows
            .iter()
            .copied()
            .filter(|row| super::rows::row_is_visible(self.level_rows(), *row))
            .filter(|row| self.filtering() || !is_page_row(self.level_rows(), *row))
            .collect()
    }

    fn open_selected_section(&mut self) {
        if self.level().sections.is_empty() {
            return;
        }
        let target = self
            .level()
            .selected_section
            .min(self.level().sections.len() - 1);
        let Some(first) = self.section_visible_rows(target).into_iter().next() else {
            return;
        };
        self.drop_edit();
        self.level_mut().active_section = Some(target);
        self.level_mut().selected = first;
        self.sync_scroll();
    }

    pub(super) fn retarget_focus(
        &mut self,
        plugin_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(source_index) = self
            .sources
            .iter()
            .position(|source| source.plugin_id == plugin_id)
        else {
            return false;
        };
        self.forget_last_visit(cx);
        self.select_source(source_index, cx);
        self.materialize_source(cx);
        if self.current_source_is_custom() {
            self.filter.clear();
            self.filter_open = false;
            self.set_source_menu(false);
            self.reconcile_focus(window, cx);
            cx.notify();
            return true;
        }
        let Some(section_index) = (0..self.level().sections.len()).find(|index| {
            let section = &self.level().sections[*index];
            section.source == source_index && !self.section_visible_rows(*index).is_empty()
        }) else {
            return false;
        };
        self.level_mut().selected_section = section_index;
        if focus_enters_the_body(plugin_id) {
            self.set_source_menu(false);
            self.open_selected_section();
        } else {
            self.set_source_menu(self.sources.len() > 1);
        }
        self.sync_scroll();
        self.reconcile_focus(window, cx);
        cx.notify();
        true
    }

    fn panel_names_a_source(&self) -> bool {
        let Some(focus) = self.panel.focus.as_deref() else {
            return false;
        };
        focus_enters_the_body(focus) && self.sources.iter().any(|source| source.plugin_id == focus)
    }

    fn current_source_is_custom(&self) -> bool {
        self.panel
            .sources
            .get(self.materialized_source)
            .is_some_and(|source| source.custom)
    }

    fn custom_view(&self) -> Option<&CustomPanelView> {
        self.custom_views
            .get(self.materialized_source)
            .and_then(Option::as_ref)
    }

    fn custom_page_shown(&self) -> bool {
        custom_page_shown(
            self.current_source_is_custom(),
            self.filter_open,
            self.filtering(),
        )
    }

    fn shown_custom_view(&self) -> Option<&CustomPanelView> {
        self.custom_view().filter(|_| self.custom_page_shown())
    }

    fn custom_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.current_source_is_custom() {
            return;
        }
        self.pause_runtime_poll();
        self.set_source_menu(true);
        self.reconcile_focus(window, cx);
        cx.notify();
    }

    /// A card opened from a search hit would inherit the needle and filter
    /// its own rows away, so the search ends on the hit's own page first:
    /// the card's rows show in full and its queries reach the hit's plugin.
    fn land_on_search_hit(&mut self, row: usize, cx: &mut Context<Self>) {
        let Some(source) = self.level_rows().get(row).map(|row| row.source) else {
            return;
        };
        let section = self
            .level()
            .sections
            .iter()
            .position(|section| section.rows.contains(&row));
        self.filter.clear();
        self.filter_open = false;
        self.select_source(source, cx);
        self.set_source_menu(false);
        if let Some(section) = section {
            self.level_mut().selected_section = section;
            self.level_mut().active_section = Some(section);
        }
        self.level_mut().selected = row;
        self.resync_scroll();
    }

    fn land_on_page(&mut self, row: usize, cx: &mut Context<Self>) {
        let Some(source) = self.level_rows().get(row).map(|row| row.source) else {
            return;
        };
        self.filter.clear();
        self.filter_open = false;
        self.select_source(source, cx);
        self.set_source_menu(false);
        self.resync_scroll();
        cx.notify();
    }

    fn forget_last_visit(&mut self, cx: &mut Context<Self>) {
        self.pending_toggle = None;
        self.drop_slider_press();
        self.close_display_layout(cx);
        self.stack.truncate(1);
        self.card_marks.clear();
        self.filter.clear();
        self.filter_open = false;
        self.drop_edit();
    }

    fn rail_source_level(&self) -> bool {
        matches!(self.focus_level(), PanelFocus::Sources)
    }

    fn step_selected_source(&mut self, direction: isize, cx: &mut Context<Self>) {
        let last = self.sources.len().saturating_sub(1);
        let next = if direction < 0 {
            self.selected_source.saturating_sub(1)
        } else {
            (self.selected_source + 1).min(last)
        };
        if next != self.selected_source {
            self.select_source(next, cx);
        }
    }

    /// Moves the rail highlight and the page together, instantly: a page
    /// build is microseconds, so every keystroke lands on the next frame.
    fn select_source(&mut self, next: usize, cx: &mut Context<Self>) {
        if next == self.selected_source {
            return;
        }
        #[cfg(debug_assertions)]
        let switch_started = std::time::Instant::now();
        self.close_display_layout(cx);
        self.selected_source = next;
        self.materialize_source(cx);
        if self.materialized_source_answered() {
            self.resume_poll_when_settled(cx);
        } else {
            self.source_settle_generation = self.source_settle_generation.wrapping_add(1);
            self.resume_runtime_poll(cx);
        }
        #[cfg(debug_assertions)]
        qol_runtime::probe!(
            "SETTINGS_NAV",
            "plugin={} phase=source-switch elapsed_us={}",
            self.sources
                .get(next)
                .map_or("unknown", |source| source.plugin_id.as_str()),
            switch_started.elapsed().as_micros()
        );
    }

    /// Builds the selected source's page: rows, selection, scroll, and the
    /// query list. Pauses the previous source's poller; the caller decides
    /// when the new source's queries start.
    fn materialize_source(&mut self, cx: &mut Context<Self>) {
        let next = self.selected_source;
        if next == self.materialized_source {
            return;
        }
        #[cfg(debug_assertions)]
        let started = std::time::Instant::now();
        self.materialized_source = next;
        self.height_revision += 1;
        self.runtime = self
            .sources
            .get(next)
            .map(|source| source.runtime.clone())
            .unwrap_or_else(SettingsRuntime::empty);
        self.runtime_queries = super::source_queries(&self.root().rows, next, &self.sources);
        self.drop_slider_press();
        self.drop_edit();
        let selected_section = (0..self.level().sections.len())
            .find(|index| {
                self.level().sections[*index].source == next
                    && !self.section_visible_rows(*index).is_empty()
            })
            .unwrap_or(0);
        self.level_mut().selected_section = selected_section;
        let first_visible = self.current_visible_rows().into_iter().next().unwrap_or(0);
        self.level_mut().selected = first_visible;
        self.level().body_scroll.rewind();
        self.pause_runtime_poll();
        if let Some(shown) = self.custom_view().map(|custom| custom.shown_notice()) {
            shown(cx);
        }
        #[cfg(debug_assertions)]
        qol_runtime::probe!(
            "SETTINGS_NAV",
            "plugin={} phase=materialize queries={} elapsed_us={}",
            self.sources
                .get(next)
                .map_or("unknown", |source| source.plugin_id.as_str()),
            self.runtime_queries.len(),
            started.elapsed().as_micros()
        );
        cx.notify();
    }

    fn materialized_source_answered(&self) -> bool {
        let source = self.materialized_source;
        self.runtime_queries
            .iter()
            .all(|query| self.query_states.contains_key(&(source, query.clone())))
    }

    /// Starts the landed source's queries once the rail stops moving.
    fn resume_poll_when_settled(&mut self, cx: &mut Context<Self>) {
        self.source_settle_generation = self.source_settle_generation.wrapping_add(1);
        let generation = self.source_settle_generation;
        cx.spawn(move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut async_cx = cx.clone();
            async move {
                async_cx
                    .background_executor()
                    .timer(qol_theme::SETTLE_INPUT)
                    .await;
                let _ = this.update(&mut async_cx, |this, cx| {
                    if this.source_settle_generation == generation {
                        this.resume_runtime_poll(cx);
                    }
                });
            }
        })
        .detach();
    }

    fn descend_source_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.drop_slider_press();
        self.materialize_source(cx);
        self.leave_device();
        self.source_settle_generation = self.source_settle_generation.wrapping_add(1);
        self.resume_runtime_poll(cx);
        self.set_source_menu(false);
        self.open_selected_section();
        self.reconcile_focus(window, cx);
    }

    fn set_source_menu(&mut self, open: bool) {
        self.move_rail(open, self.rail_kept && !open);
    }

    fn move_rail(&mut self, source_menu: bool, rail_kept: bool) {
        let covered = self.rail_covered();
        self.source_menu = source_menu;
        self.rail_kept = rail_kept;
        self.rail_transition
            .state_changed(covered != self.rail_covered(), std::time::Instant::now());
    }

    fn rail_covered(&self) -> bool {
        rail_covered(self.focus_level(), self.rail_kept)
    }

    fn press_body(&mut self, cx: &mut Context<Self>) {
        if self.closing {
            self.closing = false;
            self.finish_pop(cx);
        }
        self.take_pointer_keys();
        if self.stack.len() == 1 && self.device_list_shows() {
            if let Some(pane) = self.device_pane_mut() {
                pane.inside = true;
            }
        }
        cx.notify();
    }

    fn take_pointer_keys(&mut self) {
        let editing = matches!(self.level().active_control, Some(ActiveControl::Edit(..)));
        let (focus, filter_open) = pointer_keys(self.filter_open, editing);
        if self.focus_level() != focus {
            self.move_rail(focus == PanelFocus::Sources, true);
        }
        if self.filter_open != filter_open {
            self.filter_open = filter_open;
            self.resync_scroll();
        }
    }

    fn drop_slider_press(&mut self) {
        self.restore_number_drag();
        self.slider_drag = None;
        self.number_slider.clear();
        self.card_slider.clear();
        self.card_slider.take_drag_start();
    }

    fn restore_number_drag(&mut self) {
        let Some(((row, id), value)) = self.number_slider.take_drag_start() else {
            return;
        };
        if number_drag_effect(self.level_rows(), row) != NumberDragEffect::Preview {
            return;
        }
        let Some(target) = self.level_rows_mut().get_mut(row) else {
            return;
        };
        if target.id != id {
            return;
        }
        if let RowControl::Number { value: held, .. } = &mut target.control {
            *held = value;
        }
    }

    fn number_value_at(&self, row: usize, id: &str) -> Option<f64> {
        match self.level_rows().get(row) {
            Some(row) if row.id == id => match &row.control {
                RowControl::Number { value, .. } => Some(*value),
                _ => None,
            },
            _ => None,
        }
    }

    fn on_rail_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        match key {
            "up" => self.step_selected_source(-1, cx),
            "down" => self.step_selected_source(1, cx),
            "enter" | "return" => self.descend_source_menu(window, cx),
            "escape" => {
                self.drop_slider_press();
                self.pause_runtime_poll();
                self.dismisser.dismiss(cx);
                return;
            }
            _ => return,
        }
        cx.notify();
    }

    pub(super) fn resume_runtime_poll(&mut self, cx: &mut Context<Self>) {
        let initial_delay = self
            .level_rows()
            .iter()
            .any(|row| {
                matches!(&row.control, RowControl::Action { pending: true, .. })
                    || matches!(
                        &row.control,
                        RowControl::List { items, .. }
                            if items.iter().any(|item| item.pending)
                    )
            })
            .then_some(self.runtime.poll_interval);
        self.start_runtime_poll(initial_delay, cx);
    }

    pub(super) fn answer_other_pages(&mut self, cx: &mut Context<Self>) {
        let mut answers =
            super::ask_other_pages(self.materialized_source, &self.stack[0].rows, &self.sources);
        cx.spawn(move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut async_cx = cx.clone();
            async move {
                while let Some((source, query, result)) = answers.next().await {
                    let open = this.update(&mut async_cx, |this, cx| {
                        if source != this.materialized_source {
                            this.apply_query(source, &query, result, cx);
                        }
                    });
                    if open.is_err() {
                        return;
                    }
                }
            }
        })
        .detach();
    }

    fn start_runtime_poll(
        &mut self,
        initial_delay: Option<std::time::Duration>,
        cx: &mut Context<Self>,
    ) {
        let attention = self.panel.attention.clone();
        let source = self.materialized_source;
        let levels = level_query_names(self.root().rows.iter().filter(|row| row.source == source));
        if self.runtime_queries.is_empty() && attention.is_none() && levels.is_empty() {
            return;
        }
        self.pause_runtime_poll();
        let generation = self.runtime_poll_generation;
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.sampler_stop = Some(stop.clone());
        let visible = self.poll_visible.clone();
        if let Some(feed) = attention {
            let nudges = self.visibility_nudges();
            self.start_attention_poll(feed, generation, stop.clone(), visible.clone(), nudges, cx);
        }
        if !levels.is_empty() {
            let nudges = self.visibility_nudges();
            self.start_level_poll(
                levels,
                generation,
                stop.clone(),
                visible.clone(),
                nudges,
                cx,
            );
        }
        if self.runtime_queries.is_empty() {
            return;
        }
        let runtime = self.runtime.clone();
        let queries = self.runtime_queries.clone();
        let apply_tick = queries
            .iter()
            .map(|query| runtime.query_interval(query))
            .min()
            .unwrap_or(runtime.poll_interval);
        let samples = SampledQueryResults::default();
        self.frame_paced_samples = (apply_tick <= FAST_QUERY_INTERVAL).then(|| samples.clone());
        let frame_paced = self.frame_paced_samples.is_some();
        if frame_paced {
            let signal = std::sync::Arc::new(SampleSignal::default());
            self.sample_signal = Some(signal.clone());
            let runtime = runtime.clone();
            let queries = queries.clone();
            let samples = samples.clone();
            std::thread::spawn(move || {
                Self::sample_queries_on_demand(runtime, queries, signal, samples)
            });
        }
        let (wake_tx, mut wake_rx) = futures::channel::mpsc::unbounded::<()>();
        let nudges = self.visibility_nudges();
        cx.spawn(move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut async_cx = cx.clone();
            async move {
                if let Some(initial_delay) = initial_delay {
                    async_cx.background_executor().timer(initial_delay).await;
                }
                if stop.load(std::sync::atomic::Ordering::Relaxed) || frame_paced {
                    return;
                }
                async_cx
                    .background_spawn(Self::sample_queries_at_contract_cadence(
                        runtime,
                        queries,
                        SamplerControl {
                            stop: stop.clone(),
                            visible,
                            nudges,
                        },
                        samples.clone(),
                        async_cx.background_executor().clone(),
                        wake_tx,
                    ))
                    .detach();
                while wake_rx.next().await.is_some() {
                    let batch = std::mem::take(&mut *samples.lock());
                    let applied = this
                        .update(&mut async_cx, |this, cx| {
                            if this.runtime_poll_generation != generation {
                                return false;
                            }
                            if !batch.is_empty() {
                                for (query, result) in batch {
                                    this.apply_query(source, &query, result, cx);
                                }
                                cx.notify();
                            }
                            true
                        })
                        .unwrap_or(false);
                    if !applied {
                        break;
                    }
                }
                stop.store(true, std::sync::atomic::Ordering::Relaxed);
            }
        })
        .detach();
    }

    fn visibility_nudges(&mut self) -> futures::channel::mpsc::UnboundedReceiver<()> {
        let (nudge, nudges) = futures::channel::mpsc::unbounded::<()>();
        self.sampler_nudges.push(nudge);
        nudges
    }

    fn start_attention_poll(
        &mut self,
        feed: AttentionFeed,
        generation: u64,
        stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
        visible: std::sync::Arc<std::sync::atomic::AtomicBool>,
        mut nudges: futures::channel::mpsc::UnboundedReceiver<()>,
        cx: &mut Context<Self>,
    ) {
        let interval = feed.runtime.poll_interval;
        cx.spawn(move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut async_cx = cx.clone();
            async move {
                loop {
                    if stop.load(std::sync::atomic::Ordering::Relaxed) {
                        break;
                    }
                    if !visible.load(std::sync::atomic::Ordering::Relaxed) {
                        if nudges.next().await.is_none() {
                            break;
                        }
                        continue;
                    }
                    let runtime = feed.runtime.clone();
                    let query = feed.query.clone();
                    let result = async_cx
                        .background_spawn(async move { runtime.query(&query) })
                        .await;
                    let applied = this
                        .update(&mut async_cx, |this, cx| {
                            if this.runtime_poll_generation != generation {
                                return false;
                            }
                            if this.apply_attention(result) {
                                cx.notify();
                            }
                            true
                        })
                        .unwrap_or(false);
                    if !applied {
                        break;
                    }
                    async_cx.background_executor().timer(interval).await;
                }
            }
        })
        .detach();
    }

    fn start_level_poll(
        &mut self,
        queries: Vec<String>,
        generation: u64,
        stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
        visible: std::sync::Arc<std::sync::atomic::AtomicBool>,
        mut nudges: futures::channel::mpsc::UnboundedReceiver<()>,
        cx: &mut Context<Self>,
    ) {
        let source = self.materialized_source;
        let runtime = self.runtime.clone();
        cx.spawn(move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut async_cx = cx.clone();
            async move {
                loop {
                    if stop.load(std::sync::atomic::Ordering::Relaxed) {
                        break;
                    }
                    if !visible.load(std::sync::atomic::Ordering::Relaxed) {
                        if nudges.next().await.is_none() {
                            return;
                        }
                        continue;
                    }
                    for query in &queries {
                        let runtime = runtime.clone();
                        let name = query.clone();
                        let result = async_cx
                            .background_spawn(async move { runtime.query(&name) })
                            .await;
                        let applied = this
                            .update(&mut async_cx, |this, cx| {
                                if this.runtime_poll_generation != generation {
                                    return false;
                                }
                                let rows = &mut this.root_mut().rows;
                                if apply_level_query(rows, source, query, &result) {
                                    cx.notify();
                                }
                                true
                            })
                            .unwrap_or(false);
                        if !applied {
                            return;
                        }
                    }
                    async_cx
                        .background_executor()
                        .timer(LEVEL_POLL_INTERVAL)
                        .await;
                }
            }
        })
        .detach();
    }

    fn apply_attention(&mut self, result: Result<serde_json::Value, String>) -> bool {
        match result {
            Ok(value) => {
                self.attention_error_logged = false;
                let attention = super::attention_plugin_ids(&value);
                if attention == self.attention {
                    return false;
                }
                self.attention = attention;
                true
            }
            Err(error) => {
                if !self.attention_error_logged {
                    self.attention_error_logged = true;
                    log::warn!("attention feed unavailable: {error}");
                }
                false
            }
        }
    }

    fn pump_frame_paced_samples(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.frame_paced_samples.is_none() {
            self.frame_pump_armed = false;
            return;
        }
        self.frame_pump_armed = true;
        let entity = cx.entity().downgrade();
        window.on_next_frame(move |window, cx| {
            let _ = entity.update(cx, |this, cx| {
                let changed = this.apply_frame_paced_samples(cx);
                if this.step_gamepad_motion() || changed {
                    cx.notify();
                }
                this.pump_frame_paced_samples(window, cx);
            });
        });
    }

    fn step_gamepad_motion(&mut self) -> bool {
        let now = std::time::Instant::now();
        let dt = self
            .motion_tick
            .map(|tick| now.duration_since(tick).as_secs_f32())
            .unwrap_or_default();
        self.motion_tick = Some(now);
        let mut animating = false;
        if self.stack.len() > 1 {
            for row in &mut self.root_mut().rows {
                if let RowControl::Gamepad { monitor, .. } = &mut row.control {
                    animating |= monitor.step_motion(dt);
                }
            }
        }
        for row in self.level_rows_mut() {
            if let RowControl::Gamepad { monitor, .. } = &mut row.control {
                animating |= monitor.step_motion(dt);
            }
        }
        animating
    }

    fn apply_frame_paced_samples(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(samples) = self.frame_paced_samples.clone() else {
            return false;
        };
        let batch = std::mem::take(&mut *samples.lock());
        if let Some(signal) = &self.sample_signal {
            signal.request();
        }
        let mut changed = false;
        for (query, result) in batch {
            if !self
                .applied_query_payloads
                .changes(self.materialized_source, &query, &result)
            {
                continue;
            }
            self.apply_query(self.materialized_source, &query, result, cx);
            changed = true;
        }
        changed
    }

    fn apply_query(
        &mut self,
        source: usize,
        query: &str,
        result: Result<serde_json::Value, String>,
        cx: &mut Context<Self>,
    ) {
        let state = self.applied_query_payloads.record(source, query, &result);
        self.query_states.insert((source, query.to_string()), state);
        if let Ok(value) = &result {
            self.answer_devices(source, query, value);
        }
        retire_number_holds(
            &self.stack[0].rows,
            &mut self.slider_holds,
            source,
            query,
            &result,
        );
        let drag = self.slider_drag.clone();
        let pending = self.slider_pending.clone();
        let holds = self.slider_holds.clone();
        let now = std::time::Instant::now();
        let needle = self.filter_needle();
        let held = inline_selected_ids(&self.root().rows, needle.as_deref());
        apply_runtime_query(
            &mut self.root_mut().rows,
            source,
            query,
            result,
            &|index, id| slider_protected(drag.as_ref(), &pending, &holds, index, id, now),
        );
        restore_inline_selected(&mut self.root_mut().rows, needle.as_deref(), &held);
        self.height_revision += 1;
        if source != self.materialized_source {
            return;
        }
        self.sync_list_card(query, cx);
        self.sync_item_card_input(query);
        self.sync_live_card(query);
        self.sync_display_layout_card(query);
    }

    fn answer_devices(&mut self, source: usize, query: &str, value: &serde_json::Value) {
        let Some(pane) = self
            .sources
            .get_mut(source)
            .and_then(|state| state.devices.as_mut())
            .filter(|pane| pane.query == query)
        else {
            return;
        };
        if !pane.answer(value) {
            return;
        }
        self.height_revision += 1;
        if source == self.materialized_source && self.stack.len() == 1 {
            self.settle_on_the_chosen_device();
        }
    }

    fn device_pane(&self) -> Option<&super::devices::DevicePane> {
        self.sources.get(self.materialized_source)?.devices.as_ref()
    }

    fn device_pane_mut(&mut self) -> Option<&mut super::devices::DevicePane> {
        self.sources
            .get_mut(self.materialized_source)?
            .devices
            .as_mut()
    }

    fn device_list_shows(&self) -> bool {
        self.device_pane().is_some() && !self.filtering()
    }

    fn inside_a_device(&self) -> bool {
        !self.filter_open
            && self.stack.len() == 1
            && self.device_list_shows()
            && self.device_pane().is_some_and(|pane| pane.inside)
    }

    fn device_list_has_focus(&self) -> bool {
        self.stack.len() == 1
            && matches!(self.focus_level(), PanelFocus::Body)
            && self.device_list_shows()
            && self.device_pane().is_some_and(|pane| !pane.inside)
    }

    fn section_shown(&self, section: &RowSection) -> bool {
        if self.filtering() {
            return true;
        }
        if section.page.is_some() && !self.level().is_page() {
            return false;
        }
        self.sources
            .get(section.source)
            .and_then(|state| state.devices.as_ref())
            .is_none_or(|pane| pane.shows(section.device_kind.as_deref()))
    }

    fn settle_on_the_chosen_device(&mut self) {
        self.drop_edit();
        let first = (0..self.level().sections.len())
            .find(|index| {
                self.level().sections[*index].source == self.materialized_source
                    && !self.section_visible_rows(*index).is_empty()
            })
            .unwrap_or(0);
        self.level_mut().selected_section = first;
        let visible = self.current_visible_rows();
        let selected = self.level().selected;
        self.level_mut().selected = clamp_selected(&visible, selected);
        self.level().body_scroll.rewind();
        self.height_revision += 1;
    }

    fn step_device(&mut self, direction: isize) {
        if self
            .device_pane_mut()
            .is_some_and(|pane| pane.step(direction))
        {
            self.settle_on_the_chosen_device();
        }
    }

    fn choose_device(&mut self, index: usize) {
        let Some(pane) = self.device_pane_mut() else {
            return;
        };
        let moved = pane.selected != index && index < pane.devices.len();
        if moved {
            pane.selected = index;
            self.settle_on_the_chosen_device();
        }
    }

    fn enter_device(&mut self) {
        let Some(pane) = self.device_pane_mut() else {
            return;
        };
        pane.inside = true;
        let first = self.current_visible_rows().into_iter().next();
        if let Some(first) = first {
            self.level_mut().selected = first;
            self.sync_scroll();
        }
    }

    fn leave_device(&mut self) {
        self.drop_edit();
        if let Some(pane) = self.device_pane_mut() {
            pane.inside = false;
        }
    }

    fn on_device_list_key(&mut self, key: &str) -> bool {
        match key {
            "up" => self.step_device(-1),
            "down" => self.step_device(1),
            "right" | "enter" | "return" | "space" => self.enter_device(),
            _ => return false,
        }
        true
    }

    fn sync_live_card(&mut self, query: &str) {
        if self.stack.len() <= 1 || !self.level().live_card {
            return;
        }
        let Some(origin_row) = self.level().origin_row else {
            return;
        };
        let Some(parent) = self.root().rows.get(origin_row) else {
            return;
        };
        let row_query = match &parent.control {
            RowControl::Gamepad { query, .. } | RowControl::QrCode { query, .. } => query,
            _ => return,
        };
        if row_query != query {
            return;
        }
        let (root, front) = self.stack.split_at_mut(1);
        live_card_sync(&mut root[0].rows, front.last_mut().expect("front level"));
        self.height_revision += 1;
    }

    fn sync_item_card_input(&mut self, query: &str) {
        if self.stack.len() <= 1 {
            return;
        }
        let (root, front) = self.stack.split_at_mut(1);
        if list_card::item_card_input_sync(
            &root[0].rows,
            front.last_mut().expect("front level"),
            query,
        ) {
            self.height_revision += 1;
        }
    }

    fn sync_live_card_to_root(&mut self) {
        let (root, front) = self.stack.split_at_mut(1);
        live_card_sync_back(&mut root[0].rows, front.last_mut().expect("front level"));
        self.height_revision += 1;
    }

    pub(super) fn window_left(&mut self, cx: &mut Context<Self>) {
        self.pending_toggle = None;
        self.leave_display_layout(cx);
        self.drop_monitor_frame();
        cx.notify();
    }

    pub(super) fn pause_runtime_poll(&mut self) {
        self.runtime_poll_generation = self.runtime_poll_generation.wrapping_add(1);
        if let Some(stop) = self.sampler_stop.take() {
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        self.sampler_nudges.clear();
        if let Some(signal) = self.sample_signal.take() {
            signal.stop();
        }
        self.frame_paced_samples = None;
    }

    fn sample_queries_on_demand(
        runtime: SettingsRuntime,
        queries: Vec<String>,
        signal: std::sync::Arc<SampleSignal>,
        latest: SampledQueryResults,
    ) {
        let intervals = queries
            .iter()
            .map(|query| runtime.query_interval(query))
            .collect::<Vec<_>>();
        let mut due = vec![None::<std::time::Instant>; queries.len()];
        while signal.wait_for_request() {
            let started = std::time::Instant::now();
            let mut fresh = Vec::new();
            for index in due_query_indices(&due, started) {
                let query = &queries[index];
                fresh.push((query.clone(), runtime.query(query)));
                due[index] = Some(started + intervals[index]);
            }
            let mut latest = latest.lock();
            for (query, result) in fresh {
                latest.retain(|(name, _)| name != &query);
                latest.push((query, result));
            }
        }
    }

    async fn sample_queries_at_contract_cadence(
        runtime: SettingsRuntime,
        queries: Vec<String>,
        mut control: SamplerControl,
        latest: SampledQueryResults,
        executor: BackgroundExecutor,
        wake: futures::channel::mpsc::UnboundedSender<()>,
    ) {
        let mut pushed = runtime.pushed_feed(&queries);
        let intervals = queries
            .iter()
            .map(|query| runtime.query_interval(query))
            .collect::<Vec<_>>();
        let mut due = vec![std::time::Instant::now(); queries.len()];
        while !control.stop.load(std::sync::atomic::Ordering::Relaxed) {
            if let Some(pushed) = pushed.as_mut() {
                pushed.drain(&queries, &mut due);
            }
            let shown = control.visible.load(std::sync::atomic::Ordering::Relaxed);
            let started = std::time::Instant::now();
            let mut fresh = Vec::new();
            for (index, query) in queries.iter().enumerate() {
                let woken = pushed
                    .as_mut()
                    .is_some_and(|pushed| pushed.take_woken(index));
                if due[index] <= started && (shown || woken) {
                    let result = runtime.query(query);
                    let waits_for_push = result.is_ok()
                        && pushed
                            .as_ref()
                            .is_some_and(|pushed| pushed.is_pushed(index));
                    due[index] = started
                        + if waits_for_push {
                            PUSHED_QUERY_IDLE
                        } else {
                            intervals[index]
                        };
                    fresh.push((query.clone(), result));
                }
            }
            let sampled = !fresh.is_empty();
            {
                let mut latest = latest.lock();
                for (query, result) in fresh {
                    latest.retain(|(name, _)| name != &query);
                    latest.push((query, result));
                }
            }
            if sampled {
                let _ = wake.unbounded_send(());
            }
            let next_due = due.iter().min().copied().unwrap_or(started);
            let wait = next_due.saturating_duration_since(std::time::Instant::now());
            if shown && wait.is_zero() {
                continue;
            }
            let deadline = async {
                if shown {
                    executor.timer(wait).await;
                } else {
                    futures::future::pending::<()>().await;
                }
            };
            let pushed_event = async {
                match pushed.as_mut() {
                    Some(pushed) => pushed.next(&queries, &mut due).await,
                    None => futures::future::pending::<()>().await,
                }
            };
            let deadline = futures::FutureExt::fuse(deadline);
            let pushed_event = futures::FutureExt::fuse(pushed_event);
            futures::pin_mut!(deadline, pushed_event);
            futures::select_biased! {
                nudge = control.nudges.next() => if nudge.is_none() {
                    return;
                },
                () = pushed_event => {}
                () = deadline => {}
            }
        }
    }

    fn on_capture_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if closes_window(&event.keystroke) {
            cx.stop_propagation();
            self.pending_toggle = None;
            self.drop_edit();
            self.drop_slider_press();
            self.pause_runtime_poll();
            self.dismisser.dismiss(cx);
        } else if let Some(pending) = &mut self.pending_toggle {
            cx.stop_propagation();
            window.prevent_default();
            if let Some(answer) = pending.prompt.on_key(&event.keystroke.key, event.is_held) {
                self.answer_pending_toggle(answer, cx);
            } else {
                cx.notify();
            }
        }
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let walking = self.back_target.take();
        if self.closing {
            self.closing = false;
            self.finish_pop(cx);
        }
        let key = event.keystroke.key.as_str();
        let key_char = event.keystroke.key_char.as_deref();
        if self.custom_page_shown() && self.body_has_focus() {
            return;
        }
        if !self.filter_open && self.stack.len() > 1 && !self.rail_has_key_focus() {
            if self.level().question.is_some() && self.on_question_card_key(event, walking, cx) {
                cx.notify();
                return;
            }
            if self.level().form.is_some() && self.on_form_card_key(event, cx) {
                cx.notify();
                return;
            }
            if self.level().entries.is_some() && self.on_entries_card_key(event, cx) {
                cx.notify();
                return;
            }
        }
        if !event.keystroke.modifiers.modified() && !self.filter_open {
            let editing = matches!(self.level().active_control, Some(ActiveControl::Edit(..)));
            if !editing && self.level().active_control.is_none() {
                if key == "/" || key_char == Some("/") {
                    self.open_filter(None);
                    cx.notify();
                    return;
                }
                if let Some(text) = bare_filter_seed(key, key_char) {
                    self.open_filter(Some(text));
                    cx.notify();
                    return;
                }
            }
        }
        if self.rail_has_key_focus() {
            self.on_rail_key(key, window, cx);
            return;
        }
        if !self.filter_open && self.device_list_has_focus() && self.on_device_list_key(key) {
            cx.notify();
            return;
        }
        if let Some(ActiveControl::Wheel(wheel)) = &self.level().active_control {
            let popup = wheel.popup;
            let _ = popup.update(cx, |popup, popup_window, popup_cx| {
                popup.handle_key(key, event.keystroke.modifiers.shift, popup_window, popup_cx);
            });
            return;
        }
        if !self.filter_open
            && self.stack.len() > 1
            && self.level().choose.is_some()
            && self.on_choose_card_key(event, cx)
        {
            return;
        }
        if !self.filter_open
            && self.stack.len() > 1
            && self.level().display_layout.is_some()
            && self.on_display_layout_card_key(key, event.keystroke.modifiers.shift, cx)
        {
            return;
        }
        if !self.filter_open
            && self.stack.len() > 1
            && self.level().list_card
            && self.on_list_card_key(key, key_char, cx)
        {
            return;
        }
        if !self.filter_open
            && self.stack.len() > 1
            && self.level().live_card
            && self.on_live_card_key(key, key_char, cx)
        {
            return;
        }
        let editing = matches!(self.level().active_control, Some(ActiveControl::Edit(..)));
        if self.filter_open && self.handle_panel_filter_key(key, key_char) {
            cx.notify();
            return;
        }
        if editing {
            if let Some(direction) = horizontal_step_direction(key) {
                if self.nav_guard.swallow(NavAxis::Horizontal, direction) {
                    return;
                }
                let step = NumberKey::Step {
                    direction,
                    coarse: event.keystroke.modifiers.shift,
                };
                if self.press_number_edit(step, cx) {
                    cx.notify();
                    return;
                }
            }
            if let Some(bound @ (NumberKey::Lowest | NumberKey::Highest)) =
                number_key(key, None, false)
            {
                if self.press_number_edit(bound, cx) {
                    cx.notify();
                    return;
                }
            }
            if matches!(key, "up" | "down") {
                self.commit_edit(cx);
            }
        }
        if key == "left"
            && !editing
            && !self.filter_open
            && self.stack.len() == 1
            && self.device_list_shows()
        {
            self.leave_device();
            cx.notify();
            return;
        }
        if !editing
            && !self.filter_open
            && matches!(key, "left" | "right")
            && self.on_switch_key(key, cx)
        {
            cx.notify();
            return;
        }
        let Some(intent) = intent(key, key_char, editing) else {
            return;
        };
        let edit_number_before = self.selected_number_preview();
        let text_change = matches!(intent, Intent::Backspace | Intent::Insert(_));
        match intent {
            Intent::Up => {
                if self.nav_guard.swallow(NavAxis::Vertical, -1.0) {
                    return;
                }
                self.step_selection(-1);
            }
            Intent::Down => {
                if self.nav_guard.swallow(NavAxis::Vertical, 1.0) {
                    return;
                }
                self.step_selection(1);
            }
            Intent::Activate => self.activate(window, cx),
            Intent::Tab => return,
            Intent::CommitEdit => self.commit_edit(cx),
            Intent::Backspace => {
                if let Some(ActiveControl::Edit(edit)) = self.level_mut().active_control.as_mut() {
                    edit.erase();
                    self.stream_edit();
                }
            }
            Intent::Insert(ch) => {
                let number = self.selected_number_spec();
                if let Some(ActiveControl::Edit(edit)) = self.level_mut().active_control.as_mut() {
                    match number {
                        Some(number) => {
                            edit.press(&NumberKey::Type(ch), &number);
                        }
                        None => edit.insert(&ch),
                    }
                    self.stream_edit();
                }
            }
            Intent::CancelEdit => self.drop_edit(),
            Intent::Close if self.inside_a_device() => self.leave_device(),
            Intent::Close if !self.filter_open && self.filtering() && self.finder().is_some() => {
                self.set_panel_filter(String::new());
            }
            Intent::Close => {
                match escape_step(self.stack.len() - 1, self.filter_open, self.can_ascend()) {
                    EscapeStep::CloseFilter => {
                        self.handle_panel_filter_key("escape", None);
                    }
                    EscapeStep::PopCard => self.pop_card(cx),
                    EscapeStep::AscendRail => {
                        if self.ascend() {
                            cx.notify();
                            return;
                        }
                    }
                    EscapeStep::Dismiss => {
                        self.drop_slider_press();
                        self.pause_runtime_poll();
                        self.dismisser.dismiss(cx);
                        return;
                    }
                }
            }
        }
        if text_change
            && edit_number_before.is_some()
            && edit_number_before != self.selected_number_preview()
        {
            self.glow_number_key(cx);
        }
        cx.notify();
    }

    fn open_color_wheel(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.level_rows().get(index) else {
            return;
        };
        let RowControl::Color(value) = &row.control else {
            return;
        };
        let Some(anchor) = self
            .level()
            .row_bounds
            .get(index)
            .and_then(|bounds| bounds.get())
        else {
            return;
        };
        let value = value.clone();
        self.close_wheel_popup(cx);
        self.level_mut().selected = index;
        if row_streams(self.level_rows(), index) && !stream_gated(self.level_rows()) {
            if let Some(stream) = self.stream_for(index) {
                stream.open();
            }
        }
        self.sync_scroll();
        self.wheel_generation = self.wheel_generation.wrapping_add(1);
        let generation = self.wheel_generation;
        let wheel = ColorWheel::open(&value);
        let preview = wheel.hex();
        let preview_parent = cx.weak_entity();
        let commit_parent = preview_parent.clone();
        let Some(popup) = ColorWheelPopup::open(
            wheel,
            self.wheel_style(),
            anchor,
            window,
            self.focus_handle.clone(),
            WheelCallbacks::new(
                move |value, cx| {
                    let _ = preview_parent.update(cx, |parent, cx| {
                        parent.preview_wheel(generation, value, cx);
                    });
                },
                move |value, cx| {
                    let _ = commit_parent.update(cx, |parent, cx| {
                        parent.commit_wheel(generation, value, cx);
                    });
                },
            ),
            cx,
        ) else {
            return;
        };
        self.level_mut().active_control = Some(ActiveControl::Wheel(WheelControl {
            generation,
            row: index,
            value: preview,
            popup,
        }));
        cx.notify();
    }

    fn preview_wheel(&mut self, generation: u64, value: String, cx: &mut Context<Self>) {
        let row = {
            let Some(ActiveControl::Wheel(wheel)) = self.level_mut().active_control.as_mut() else {
                return;
            };
            if wheel.generation != generation {
                return;
            }
            wheel.row
        };
        if row_streams(self.level_rows(), row) && !stream_gated(self.level_rows()) {
            if let Some(frame) = super::stream::color_frame(&value) {
                self.send_stream_frame(row, frame);
            }
        }
        let Some(ActiveControl::Wheel(wheel)) = self.level_mut().active_control.as_mut() else {
            return;
        };
        wheel.value = value;
        cx.notify();
    }

    fn commit_wheel(&mut self, generation: u64, value: String, cx: &mut Context<Self>) {
        let Some(ActiveControl::Wheel(wheel)) = self.level().active_control.as_ref() else {
            return;
        };
        if wheel.generation != generation {
            return;
        }
        let row_index = wheel.row;
        self.level_mut().active_control = None;
        let streams = row_streams(self.level_rows(), row_index);
        let action = row_action(self.level_rows(), row_index);
        let Some(row) = self.level_rows_mut().get_mut(row_index) else {
            return;
        };
        let RowControl::Color(row_value) = &mut row.control else {
            return;
        };
        *row_value = value;
        if streams {
            if let Some(stream) = self.stream_for(row_index) {
                stream.close();
            }
        }
        self.persist();
        if let Some(action) = action {
            self.dispatch_row_action(row_index, &action, serde_json::Value::Null, cx);
        }
        cx.notify();
    }

    fn close_wheel_popup(&mut self, cx: &mut App) {
        if !matches!(self.level().active_control, Some(ActiveControl::Wheel(_))) {
            return;
        }
        let Some(ActiveControl::Wheel(wheel)) = self.level_mut().active_control.take() else {
            return;
        };
        if row_streams(self.level_rows(), wheel.row) {
            if let Some(stream) = self.stream_for(wheel.row) {
                stream.close();
            }
        }
        let _ = wheel
            .popup
            .update(cx, |_, window, _| window.remove_window());
    }

    fn on_live_card_key(
        &mut self,
        key: &str,
        _key_char: Option<&str>,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.on_placement_card_key(key, cx) {
            return true;
        }
        match key {
            "escape" => {
                self.pop_card(cx);
                true
            }
            "enter" | "return" | "space" => {
                if matches!(
                    self.level_rows()
                        .get(self.level().selected)
                        .map(|row| &row.control),
                    Some(RowControl::Gamepad { .. })
                ) {
                    self.select_next_gamepad();
                }
                cx.notify();
                true
            }
            _ => false,
        }
    }

    fn toggle(&mut self, turn_on: Option<bool>) {
        let selected = self.level().selected;
        let Some(row) = self.level_rows_mut().get_mut(selected) else {
            return;
        };
        if flip_stored(&mut row.control, turn_on) {
            self.persist();
        }
    }

    fn click_row(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        qol_runtime::probe!(
            "SETTINGS_INPUT",
            "phase=click index={} depth={}",
            index,
            self.stack.len() - 1
        );
        if index != self.level().selected {
            self.commit_edit(cx);
        }
        self.level_mut().selected = index;
        self.activate(window, cx);
        self.take_pointer_keys();
        cx.notify();
    }

    fn activate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.current_visible_rows().contains(&self.level().selected) {
            return;
        }
        if self.level().entries.is_some() || self.level().form.is_some() {
            return;
        }
        if self.level().list_item.is_some() {
            if self.item_control_action(self.level().selected).is_some() {
                self.activate_item_control(window, cx);
            } else {
                self.run_item_card_action(cx);
            }
            return;
        }
        if self.level().list_card {
            self.open_list_card_item(cx);
            return;
        }
        let selected = self.level().selected;
        if self.filtering() && self.land_on_paged_hit(selected, cx) {
            if !self.opens_after_landing(selected) {
                cx.notify();
                return;
            }
        } else if self.filtering()
            && self
                .level_rows()
                .get(selected)
                .is_some_and(|row| opens_a_card(&row.control) || opens_a_page(&row.control))
        {
            self.land_on_search_hit(selected, cx);
        }
        let Some(row) = self.level_rows().get(selected) else {
            return;
        };
        match &row.control {
            RowControl::Page => self.land_on_page(selected, cx),
            RowControl::Subpage { .. } | RowControl::PageToggle(_) => {
                self.open_page(selected, cx);
                cx.notify();
            }
            RowControl::Toggle(_) => self.toggle(None),
            RowControl::Select { .. } | RowControl::MultiSelect { .. } => {
                self.open_choose_card(selected);
            }
            RowControl::Color(_) => self.open_color_wheel(selected, window, cx),
            RowControl::Action { .. } => self.dispatch_action(cx),
            RowControl::Status { .. } => {}
            RowControl::List { actions, .. } if actions.inline => {
                self.activate_inline_item(selected, cx);
                cx.notify();
            }
            RowControl::List { items, finder, .. } if !items.is_empty() || finder.is_some() => {
                self.open_list_card(selected, cx);
                cx.notify();
            }
            RowControl::List { .. } => {}
            RowControl::ObjectArray(_) => {
                self.open_object_array_card(selected, cx);
                cx.notify();
            }
            RowControl::DisplayLayout(_) => {
                self.open_display_layout_card(selected, cx);
                cx.notify();
            }
            RowControl::Gamepad { .. } | RowControl::QrCode { .. } | RowControl::Placement(_) => {
                self.open_live_card(selected, cx);
                cx.notify();
            }
            RowControl::Unsupported { .. } => {}
            RowControl::Number { .. } | RowControl::Text(_) => self.begin_edit(),
            RowControl::TextList(_) => {
                self.open_text_list_card(selected, cx);
                cx.notify();
            }
        }
    }

    fn select_next_gamepad(&mut self) {
        if self.level().live_card {
            if let Some(origin_row) = self.level().origin_row {
                if let Some(RowControl::Gamepad { monitor, .. }) = self
                    .root_mut()
                    .rows
                    .get_mut(origin_row)
                    .map(|row| &mut row.control)
                {
                    monitor.select_next();
                }
            }
        }
        let selected = self.level().selected;
        let Some(RowControl::Gamepad { monitor, .. }) = self
            .level_rows_mut()
            .get_mut(selected)
            .map(|row| &mut row.control)
        else {
            return;
        };
        monitor.select_next();
    }

    fn dispatch_action(&mut self, cx: &mut Context<Self>) {
        let row_index = self.level().selected;
        let Some(row) = self.level_rows().get(row_index) else {
            return;
        };
        let Some(action) =
            action_dispatch_plan(&row.control, &self.row_query_state(row_index)).map(str::to_owned)
        else {
            qol_runtime::probe!("SETTINGS_ACTION_STATE", "row={} outcome=blocked", row.id);
            return;
        };
        let source = row.source;
        let row_id = row.id.clone();
        let Some(runtime) = self
            .source_for(row_index)
            .map(|source| source.runtime.clone())
        else {
            return;
        };
        let Some(RowControl::Action {
            active_query,
            active_value_from,
            pending,
            error,
            ..
        }) = self
            .level_rows_mut()
            .get_mut(row_index)
            .map(|row| &mut row.control)
        else {
            return;
        };
        *pending = true;
        *error = None;
        let refresh_query = active_query.clone();
        let refresh_value_from = active_value_from.clone();
        #[cfg(debug_assertions)]
        let plugin_id = self.sources[source].plugin_id.clone();
        #[cfg(debug_assertions)]
        let dispatched_action = action.clone();
        let rearm_poll_generation = refresh_query.is_some().then(|| {
            self.pause_runtime_poll();
            self.runtime_poll_generation
        });
        #[cfg(debug_assertions)]
        qol_runtime::probe!(
            "SETTINGS_ACTION_STATE",
            "plugin={} row={} source={} action={} outcome=pending",
            plugin_id,
            row_id,
            source,
            dispatched_action
        );
        cx.spawn(move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut async_cx = cx.clone();
            async move {
                let result = async_cx
                    .background_spawn(async move {
                        let result = runtime.run_action(&action, serde_json::Value::Null);
                        let refreshed = if result.is_ok() {
                            refresh_query.map(|query| {
                                let payload =
                                    action_refresh_payload(&result, refresh_value_from.as_deref());
                                let result =
                                    payload.map(Ok).unwrap_or_else(|| runtime.query(&query));
                                (query, result)
                            })
                        } else {
                            None
                        };
                        (result, refreshed)
                    })
                    .await;
                let _ = this.update(&mut async_cx, |this, cx| {
                    let (result, refreshed) = result;
                    complete_action(&mut this.stack, source, &row_id, result.err());
                    if let Some((query, result)) = refreshed {
                        this.apply_query(source, &query, result, cx);
                    }
                    #[cfg(debug_assertions)]
                    if let Some(RowControl::Action { active, error, .. }) =
                        this.root().rows.iter()
                            .find(|row| row.source == source && row.id == row_id)
                            .map(|row| &row.control)
                    {
                        qol_runtime::probe!(
                            "SETTINGS_ACTION_STATE",
                            "plugin={} row={} source={} visible_source={} depth={} action={} active={} outcome={}",
                            plugin_id,
                            row_id,
                            source,
                            this.materialized_source,
                            this.stack.len() - 1,
                            dispatched_action,
                            active,
                            if error.is_some() { "error" } else { "applied" }
                        );
                    }
                    if rearm_poll_generation == Some(this.runtime_poll_generation) {
                        this.start_runtime_poll(Some(this.runtime.poll_interval), cx);
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn begin_edit(&mut self) {
        if let Some(ActiveControl::Edit(edit)) = self.level_mut().active_control.as_mut() {
            edit.select_all();
            return;
        }
        let selected = self.level().selected;
        if matches!(
            self.row_query_state(selected),
            RowQueryState::Unavailable(_) | RowQueryState::Absent
        ) {
            return;
        }
        let Some(row) = self.level_rows().get(selected) else {
            return;
        };
        let edit = match &row.control {
            RowControl::Text(value) => NumberEdit::with_text(value.clone()),
            RowControl::Number { value, .. } => NumberEdit::begin(*value),
            RowControl::Page
            | RowControl::Subpage { .. }
            | RowControl::Toggle(_)
            | RowControl::PageToggle(_)
            | RowControl::TextList(_)
            | RowControl::Select { .. }
            | RowControl::MultiSelect { .. }
            | RowControl::Color(_)
            | RowControl::Action { .. }
            | RowControl::Status { .. }
            | RowControl::List { .. }
            | RowControl::ObjectArray(_)
            | RowControl::DisplayLayout(_)
            | RowControl::Gamepad { .. }
            | RowControl::QrCode { .. }
            | RowControl::Placement(_)
            | RowControl::Unsupported { .. } => return,
        };
        self.level_mut().active_control = Some(ActiveControl::Edit(edit));
        if row_streams(self.level_rows(), self.level().selected) && !stream_gated(self.level_rows())
        {
            if let Some(stream) = self.stream_for(self.level().selected) {
                stream.open();
            }
        }
    }

    fn drop_edit(&mut self) {
        let selected = self.level().selected;
        if matches!(self.level().active_control, Some(ActiveControl::Edit(..)))
            && row_streams(self.level_rows(), selected)
        {
            if let Some(stream) = self.stream_for(selected) {
                stream.close();
            }
        }
        self.level_mut().active_control = None;
    }

    fn selected_number_spec(&self) -> Option<NumberSpec> {
        match &self.level_rows().get(self.level().selected)?.control {
            RowControl::Number {
                value,
                min,
                max,
                step,
                ..
            } => Some(NumberSpec {
                value: *value,
                min: *min,
                max: *max,
                step: *step,
            }),
            _ => None,
        }
    }

    fn press_number_edit(&mut self, key: NumberKey, cx: &mut Context<Self>) -> bool {
        let Some(number) = self.selected_number_spec() else {
            return false;
        };
        let Some(ActiveControl::Edit(edit)) = self.level_mut().active_control.as_mut() else {
            return false;
        };
        let changed = edit.press(&key, &number);
        self.stream_edit();
        if changed {
            self.glow_number_key(cx);
        }
        true
    }

    fn selected_number_preview(&self) -> Option<f64> {
        let number = self.selected_number_spec()?;
        let Some(ActiveControl::Edit(edit)) = &self.level().active_control else {
            return None;
        };
        Some(edit.preview(&number))
    }

    fn glow_number_key(&mut self, cx: &mut Context<Self>) {
        let row = self.level().selected;
        let Some(id) = self
            .level_rows()
            .get(row)
            .filter(|row| row.variant.as_deref() == Some("slider"))
            .map(|row| row.id.clone())
        else {
            return;
        };
        self.number_slider.glow((row, id), panel_number_slider, cx);
    }

    fn commit_edit(&mut self, cx: &mut Context<Self>) {
        let Some(ActiveControl::Edit(edit)) = self.level_mut().active_control.take() else {
            return;
        };
        let edit = edit.into_text();
        let streams = row_streams(self.level_rows(), self.level().selected);
        let action = row_action(self.level_rows(), self.level().selected);
        let selected = self.level().selected;
        let row_id = self.level_rows().get(selected).map(|row| row.id.clone());
        let Some(row) = self.level_rows_mut().get_mut(selected) else {
            return;
        };
        let mut live_number = false;
        match &mut row.control {
            RowControl::Text(value) => *value = edit,
            RowControl::Number {
                value,
                min,
                max,
                step,
                live,
                ..
            } => {
                let Some(parsed) = parsed_number(&edit, *min, *max, *step) else {
                    return;
                };
                *value = parsed;
                live_number = live.is_some();
                if streams {
                    if let Some(stream) = self.stream_for(self.level().selected) {
                        stream.close();
                    }
                }
            }
            RowControl::Page
            | RowControl::Subpage { .. }
            | RowControl::Toggle(_)
            | RowControl::PageToggle(_)
            | RowControl::TextList(_)
            | RowControl::Select { .. }
            | RowControl::MultiSelect { .. }
            | RowControl::Color(_)
            | RowControl::Action { .. }
            | RowControl::Status { .. }
            | RowControl::List { .. }
            | RowControl::ObjectArray(_)
            | RowControl::DisplayLayout(_)
            | RowControl::Gamepad { .. }
            | RowControl::QrCode { .. }
            | RowControl::Placement(_)
            | RowControl::Unsupported { .. } => return,
        }
        if live_number {
            if let (Some(_), Some(id)) = (action, row_id) {
                self.schedule_live_number(selected, id, cx);
            }
            cx.notify();
            return;
        }
        self.persist();
        if let Some(action) = action {
            self.dispatch_row_action(selected, &action, serde_json::Value::Null, cx);
        }
        cx.notify();
    }

    fn push_card(&mut self, destination: SettingsDestination, mut child: Level) {
        self.drop_slider_press();
        if !child.is_page() {
            child.header = LevelHeader::Card(destination);
        }
        let mark = self
            .level()
            .row_bounds
            .get(self.level().selected)
            .and_then(|bounds| bounds.get())
            .zip(self.body_bounds.get())
            .map(|(row, body)| {
                (row.origin.y + row.size.height / 2.0 - body.origin.y).to_f64() as f32
            });
        self.card_marks.push(mark);
        self.deck_transition
            .state_changed(true, std::time::Instant::now());
        self.deck_motion = Some(DeckMotion::Push);
        push_level(&mut self.stack, child);
        #[cfg(debug_assertions)]
        qol_runtime::probe!(
            "SETTINGS_NAV",
            "phase=card-push depth={}",
            self.stack.len() - 1
        );
    }

    fn card_destination(
        &mut self,
        label: &str,
        cx: &mut Context<Self>,
    ) -> Option<SettingsDestination> {
        match SettingsDestination::new(label) {
            Ok(destination) => Some(destination),
            Err(error) => {
                self.save_error = Some(format!("{error}"));
                cx.notify();
                None
            }
        }
    }

    fn open_live_card(&mut self, row_index: usize, cx: &mut Context<Self>) {
        let Some(row) = self.level_rows().get(row_index) else {
            return;
        };
        let control = match &row.control {
            RowControl::Gamepad { query, monitor } => RowControl::Gamepad {
                query: query.clone(),
                monitor: monitor.clone(),
            },
            RowControl::QrCode {
                query,
                value_from,
                url,
                modules,
                error,
            } => RowControl::QrCode {
                query: query.clone(),
                value_from: value_from.clone(),
                url: url.clone(),
                modules: modules.clone(),
                error: error.clone(),
            },
            RowControl::Placement(spot) => RowControl::Placement(*spot),
            _ => return,
        };
        let label = row.label.clone();
        let row_id = row.id.clone();
        let config_key = row.config_key.clone();
        let source = row.source;
        let description = row.description.clone();
        let card_description = self
            .sources
            .get(source)
            .and_then(|state| state.copy.get(&row_id))
            .and_then(|copy| copy.card_description.clone());
        let Some(destination) = self.card_destination(&label, cx) else {
            return;
        };
        let mut child = live_card_level(
            &label,
            description,
            &config_key,
            source,
            control,
            row_index,
            destination.clone(),
        );
        child.sections[0].description = card_description;
        self.push_card(destination, child);
        self.sync_scroll();
    }

    fn stream_edit(&mut self) {
        let Some(ActiveControl::Edit(edit)) = self.level().active_control.as_ref() else {
            return;
        };
        let Some(RowControl::Number { min, max, step, .. }) = self
            .level_rows()
            .get(self.level().selected)
            .map(|row| &row.control)
        else {
            return;
        };
        let Some(value) = parsed_number(edit.text(), *min, *max, *step) else {
            return;
        };
        let selected = self.level().selected;
        self.stream_level(selected, value);
    }

    fn stream_level(&self, row: usize, value: f64) {
        if !row_streams(self.level_rows(), row) || stream_gated(self.level_rows()) {
            return;
        }
        let level = value.clamp(0.0, 255.0) as u8;
        let hex = self.stream_hex();
        if let Some(frame) = super::stream::brightness_frame(level, &hex) {
            self.send_stream_frame(row, frame);
        }
    }

    fn stream_hex(&self) -> String {
        let Some(source) = self.source_for(self.level().selected) else {
            return format!(
                "{:06x}",
                qol_theme::DARK_TRAY_INTERNAL.config_live_color_fallback
            );
        };
        source
            .values
            .get("live_color_hex")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| {
                format!(
                    "{:06x}",
                    qol_theme::DARK_TRAY_INTERNAL.config_live_color_fallback
                )
            })
    }

    #[must_use]
    fn dispatch_live_number(
        &mut self,
        row: usize,
        id: &str,
        action: &str,
        value: f64,
        cx: &mut Context<Self>,
    ) -> Option<Task<()>> {
        let key = (row, id.to_string());
        self.slider_pending.remove(&key);
        let Some(runtime) = self.source_for(row).map(|source| source.runtime.clone()) else {
            self.slider_holds.remove(&key);
            return None;
        };
        let generation = self.slider_dispatch_generation.get(&key).copied();
        self.slider_holds.insert(
            key.clone(),
            SliderHold {
                value,
                dispatched: Some(value),
                until: std::time::Instant::now() + SLIDER_HOLD_DURATION,
            },
        );
        let action = action.to_string();
        Some(cx.spawn(move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut async_cx = cx.clone();
            async move {
                let result = async_cx
                    .background_spawn(
                        async move { runtime.run_action(&action, number_input(value)) },
                    )
                    .await;
                let _ = this.update(&mut async_cx, |this, cx| {
                    if let Err(error) = result {
                        if generation.is_some_and(|generation| {
                            slider_generation_current(
                                &this.slider_dispatch_generation,
                                &key,
                                generation,
                            )
                        }) {
                            this.slider_holds.remove(&key);
                        }
                        this.save_error = Some(error);
                    }
                    cx.notify();
                });
            }
        }))
    }

    fn begin_number_slider_drag(&mut self, row: usize, cx: &mut Context<Self>) {
        let start = self
            .level_rows()
            .get(row)
            .and_then(|row| match &row.control {
                RowControl::Number { value, .. } => Some((row.id.clone(), *value)),
                _ => None,
            })
            .map(|(id, value)| ((row, id), value));
        self.number_slider.begin_drag(start);
        if matches!(self.level().active_control, Some(ActiveControl::Edit(..))) {
            match pending_edit_on_scrub(row, self.level().selected) {
                PendingEdit::Commit => self.commit_edit(cx),
                PendingEdit::Drop => self.drop_edit(),
            }
        }
        if number_drag_effect(self.level_rows(), row) == NumberDragEffect::Preview {
            #[cfg(debug_assertions)]
            qol_runtime::probe!("SETTINGS_INPUT", "phase=number-drag-preview row={row}");
            return;
        }
        if row_streams(self.level_rows(), row) && !stream_gated(self.level_rows()) {
            if let Some(stream) = self.stream_for(row) {
                stream.open();
            }
        }
    }

    fn scrub_number_field(
        &mut self,
        row: usize,
        fraction: f32,
        coarse: bool,
        cx: &mut Context<Self>,
    ) {
        match self.number_slider.scrub(fraction) {
            Scrub::Still => return,
            Scrub::Began => self.begin_number_slider_drag(row, cx),
            Scrub::Moving => {}
        }
        self.set_number_slider(row, fraction, coarse, cx);
        let follow = self
            .level_rows()
            .get(row)
            .and_then(|row| match &row.control {
                RowControl::Number {
                    value, min, max, ..
                } => Some(slider_fraction(*value, *min, *max)),
                _ => None,
            });
        self.number_slider.follow(follow);
    }

    fn release_number_field(&mut self, row: usize, cx: &mut Context<Self>) {
        let editing = matches!(self.level().active_control, Some(ActiveControl::Edit(..)));
        let selected = self.level().selected;
        match self.number_slider.release(row, selected, editing) {
            NumberRelease::Finish => self.finish_number_slider(row, cx),
            NumberRelease::Edit { commit, begin } => {
                if commit {
                    self.commit_edit(cx);
                }
                self.level_mut().selected = row;
                if begin {
                    self.begin_edit();
                }
                self.take_pointer_keys();
            }
        }
    }

    fn set_number_slider(
        &mut self,
        row: usize,
        fraction: f32,
        coarse: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(target) = self.level_rows().get(row) else {
            return;
        };
        let RowControl::Number {
            min: Some(min),
            max: Some(max),
            step,
            ..
        } = &target.control
        else {
            return;
        };
        let bounds = (*min, *max, step.unwrap_or(1.0));
        let dragged =
            self.number_slider
                .drag_value(&(row, target.id.clone()), fraction, coarse, bounds);
        let effect = number_drag_effect(self.level_rows(), row);
        let Some(RowControl::Number { value, live, .. }) = self
            .level_rows_mut()
            .get_mut(row)
            .map(|row| &mut row.control)
        else {
            return;
        };
        let moved = *value != dragged;
        *value = dragged;
        let live = live.is_some();
        self.level_mut().selected = row;
        if moved && effect == NumberDragEffect::Apply {
            self.stream_level(row, dragged);
            if live {
                if let Some(id) = self.level_rows().get(row).map(|row| row.id.clone()) {
                    self.schedule_live_number(row, id, cx);
                }
            }
        }
        cx.notify();
    }

    fn schedule_live_number(&mut self, row: usize, id: String, cx: &mut Context<Self>) {
        self.schedule_slider_dispatch(row, id, cx, |this, row, id, cx| {
            match live_number_dispatch_plan(this.level_rows(), row) {
                LiveNumberDispatch::Fire { action, value } => {
                    this.dispatch_live_number(row, &id, &action, value, cx)
                }
                LiveNumberDispatch::Release => {
                    release_slider_dispatch(
                        &mut this.slider_pending,
                        &mut this.slider_holds,
                        &(row, id),
                    );
                    None
                }
            }
        });
    }

    fn schedule_slider_dispatch<D>(
        &mut self,
        row: usize,
        id: String,
        cx: &mut Context<Self>,
        dispatch: D,
    ) where
        D: FnOnce(
                &mut SettingsPanelView,
                usize,
                String,
                &mut Context<SettingsPanelView>,
            ) -> Option<Task<()>>
            + 'static,
    {
        let key = (row, id);
        schedule_slider_generation(&mut self.slider_dispatch_generation, &key);
        self.slider_pending.insert(key.clone());
        if let Some(dispatch) = self.slider_flights.offer(key.clone(), Box::new(dispatch)) {
            self.fly_slider(key, dispatch, cx);
        }
    }

    fn fly_slider(
        &mut self,
        key: (usize, String),
        dispatch: SliderDispatch,
        cx: &mut Context<Self>,
    ) {
        let started = std::time::Instant::now();
        let Some(flight) = dispatch(self, key.0, key.1.clone(), cx) else {
            if let Some(next) = self.slider_flights.land(&key) {
                self.fly_slider(key, next, cx);
            }
            return;
        };
        cx.spawn(move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut async_cx = cx.clone();
            async move {
                flight.await;
                if let Some(rest) = SLIDER_DISPATCH_INTERVAL.checked_sub(started.elapsed()) {
                    async_cx.background_executor().timer(rest).await;
                }
                let _ = this.update(&mut async_cx, |this, cx| {
                    if let Some(next) = this.slider_flights.land(&key) {
                        this.fly_slider(key, next, cx);
                    }
                });
            }
        })
        .detach();
    }

    fn finish_number_slider(&mut self, row: usize, cx: &mut Context<Self>) {
        #[cfg(debug_assertions)]
        qol_runtime::probe!("SETTINGS_INPUT", "phase=number-drag-release row={row}");
        if let Some(stream) = self.stream_for(row) {
            stream.close();
        }
        let started = self.number_slider.take_drag_start();
        match number_finish_plan(self.level_rows(), row) {
            NumberFinishPlan::Live => {}
            NumberFinishPlan::DispatchLive => {
                let moved = match &started {
                    Some(((start_row, id), value)) => {
                        self.number_value_at(*start_row, id) != Some(*value)
                    }
                    None => true,
                };
                if moved {
                    if let Some(id) = self.level_rows().get(row).map(|row| row.id.clone()) {
                        self.schedule_live_number(row, id, cx);
                    }
                }
            }
            NumberFinishPlan::Persist { action } => {
                self.persist();
                if let Some(action) = action {
                    self.dispatch_row_action(row, &action, serde_json::Value::Null, cx);
                }
            }
        }
    }

    fn dispatch_row_action(
        &self,
        row: usize,
        action: &str,
        input: serde_json::Value,
        cx: &mut Context<Self>,
    ) {
        let Some(runtime) = self.source_for(row).map(|source| source.runtime.clone()) else {
            return;
        };
        let (action, input) = match self.item_control_action(row) {
            Some(resolved) => (resolved.action, resolved.input),
            None => (action.to_string(), input),
        };
        cx.spawn(move |_this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let async_cx = cx.clone();
            async move {
                let _ = async_cx
                    .background_spawn(async move { runtime.run_action(&action, input) })
                    .await;
            }
        })
        .detach();
    }

    fn item_control_action(
        &self,
        row_index: usize,
    ) -> Option<qol_config::contract::ResolvedRowAction> {
        let level = self.level();
        let card = level.list_item.as_ref()?;
        let row = level.rows.get(row_index)?;
        let index = item_control_index(row)?;
        let value = item_control_value(&row.control)?;
        let RowControl::List { actions, items, .. } =
            &self.root().rows.get(card.origin_row)?.control
        else {
            return None;
        };
        let spec = actions.controls.get(index)?;
        let item = items.iter().find(|item| item.id == card.item_id)?;
        let turn_off = matches!(row.control, RowControl::Toggle(false));
        Some(qol_config::contract::resolve_row_control_action(
            spec, &item.data, value, turn_off,
        ))
    }

    fn activate_item_control(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let selected = self.level().selected;
        match self.level_rows().get(selected).map(|row| &row.control) {
            Some(RowControl::Toggle(_)) => {
                self.flip_item_control(None, cx);
            }
            Some(RowControl::Color(_)) => self.open_color_wheel(selected, window, cx),
            Some(RowControl::Number { .. } | RowControl::Text(_)) => self.begin_edit(),
            _ => {}
        }
    }

    fn persist(&mut self) {
        self.height_revision += 1;
        self.values_generation += 1;
        let Some(source_index) = self
            .root()
            .rows
            .get(self.root().selected)
            .map(|row| row.source)
        else {
            return;
        };
        let Some(source) = self.sources.get(source_index) else {
            return;
        };
        let previous_theme = (
            source.values.get("native_theme").cloned(),
            source.values.get("accent").cloned(),
        );
        let baseline = self.saved_baseline(source_index);
        let Some(source) = self.sources.get(source_index) else {
            return;
        };
        let rows = self
            .root()
            .rows
            .iter()
            .filter(|row| row.source == source_index);
        let merged = merged_config(&source.values, rows);
        let changed = match &baseline {
            Some(baseline) => {
                let keys = stored_values::changed_top_keys(&merged, baseline);
                (!keys.is_empty()).then(|| stored_values::subset(&merged, &keys))
            }
            None => Some(merged.clone()),
        };
        let Some(source) = self.sources.get_mut(source_index) else {
            return;
        };
        let saved = changed.map_or(Ok(()), |changed| {
            save_values(
                &panel_base(&source.plugin_id),
                source.path.as_deref(),
                &changed,
                &merged,
            )
        });
        self.save_error = saved.err();
        if self.save_error.is_none() {
            source.values = merged;
        }
        if source.plugin_id == qol_conventions::CORE_PANEL_ID
            && (source.values.get("native_theme") != previous_theme.0.as_ref()
                || source.values.get("accent") != previous_theme.1.as_ref())
        {
            let (native, accent) = theme_override_values(&source.values);
            qol_theme::set_runtime_theme_override(native, accent);
        }
    }

    fn sync_scroll(&mut self) {
        let selected = self.level().selected;
        let child = self.body_child_index(selected);
        let margin = match self.filter_open {
            true => crate::scrollbar::OVERFLOW_FADE_HEIGHT.max(FILTER_OVERLAY_HEIGHT),
            false => crate::scrollbar::OVERFLOW_FADE_HEIGHT,
        };
        let lead = self.body_lead_index(selected);
        self.level().body_scroll.follow(child, lead, px(margin));
    }

    /// Moves to the next visible row, or scrolls the body when the selection is
    /// already at that end, so a tall last row is readable without a mouse.
    fn step_selection(&mut self, direction: isize) {
        if self.step_inline_slot(direction) {
            return;
        }
        let visible = self.selectable_rows();
        let selected = self.level().selected;
        let next = adjacent_visible_row(&visible, selected, direction);
        if next == selected {
            self.level()
                .body_scroll
                .nudge(direction, px(super::PANEL_ROW_HEIGHT * 3.0));
            return;
        }
        self.level_mut().selected = next;
        self.enter_inline_row(direction);
        self.sync_scroll();
    }

    fn resync_scroll(&mut self) {
        self.level().body_scroll.refollow();
        self.sync_scroll();
    }

    fn group_header_shows(&self, title: &str, detail: Option<&str>, labels: &[&str]) -> bool {
        if !header_is_redundant(title, labels) {
            return true;
        }
        detail.is_some()
            && matches!(
                self.level().header,
                LevelHeader::Card(_) | LevelHeader::Page(_)
            )
    }

    fn labelled_rows(&self, rows: &[usize]) -> Vec<&str> {
        rows.iter()
            .map(|index| &self.level_rows()[*index])
            .filter(|row| !is_inline_list(&row.control))
            .map(|row| row.label.as_str())
            .collect()
    }

    fn body_sections(&self) -> (Vec<Vec<usize>>, Vec<bool>) {
        let groups = self.body_groups();
        let headers = groups
            .iter()
            .map(|(title, detail, rows)| {
                let labels = self.labelled_rows(rows);
                self.group_header_shows(title, detail.as_deref(), &labels)
            })
            .collect::<Vec<_>>();
        let sections = groups
            .into_iter()
            .map(|(_, _, rows)| rows)
            .collect::<Vec<_>>();
        (sections, headers)
    }

    fn body_child_index(&self, row: usize) -> Option<usize> {
        if self.level().choose.is_some() {
            return self.choose_child_index();
        }
        if self.level().display_layout.is_some() {
            return self
                .current_visible_rows()
                .iter()
                .position(|index| *index == row);
        }
        let (sections, headers) = self.body_sections();
        let weight = self.row_weights();
        body_child_offset_with(&sections, &headers, row, &weight)
            .map(|child| child + self.selected_inline_offset(row))
    }

    fn body_lead_index(&self, row: usize) -> Option<usize> {
        if self.level().choose.is_some() {
            return (self.choose_child_index() == Some(1)).then_some(0);
        }
        if self.level().display_layout.is_some() {
            return None;
        }
        let (sections, headers) = self.body_sections();
        let weight = self.row_weights();
        body_header_child_offset_with(&sections, &headers, row, &weight)
    }

    fn edit_selects_all(&self, index: usize) -> bool {
        index == self.level().selected
            && matches!(
                &self.level().active_control,
                Some(ActiveControl::Edit(edit)) if edit.selects_all()
            )
    }

    fn display_value(&self, index: usize) -> String {
        if index == self.level().selected {
            match &self.level().active_control {
                Some(ActiveControl::Edit(edit)) => return edit.display(),
                Some(ActiveControl::Wheel(wheel)) => return wheel.value.clone(),
                None => {}
            }
        }
        match &self.level_rows()[index].control {
            RowControl::Page | RowControl::Subpage { .. } => String::new(),
            RowControl::Toggle(value) | RowControl::PageToggle(value) => {
                binary_state_label(*value).into()
            }
            RowControl::Select { options, index, .. } => options
                .get(*index)
                .map(|option| option.label.clone())
                .unwrap_or_default(),
            RowControl::MultiSelect {
                options, selected, ..
            } => choose_card::multi_select_word(options, selected),
            RowControl::Number { value, .. } => format_number(*value),
            RowControl::Text(value) => {
                text_or_placeholder(value, self.level_rows()[index].placeholder.as_deref())
            }
            RowControl::TextList(values) => text_or_placeholder(
                &values.join(", "),
                self.level_rows()[index].placeholder.as_deref(),
            ),
            RowControl::Color(value) => color_display(value),
            RowControl::Action {
                active_action,
                active_query,
                state_labels,
                active,
                pending,
                error,
                ..
            } => action_value_label(
                *active,
                *pending,
                error.is_some(),
                active_query.is_some(),
                active_action.is_some(),
                state_labels,
            ),
            RowControl::Status { label, error, .. } => {
                if error.is_some() {
                    "unavailable".into()
                } else {
                    label
                        .clone()
                        .or_else(|| self.level_rows()[index].placeholder.clone())
                        .unwrap_or_else(|| "\u{2013}".into())
                }
            }
            RowControl::List {
                actions,
                items,
                filter,
                error,
                finder,
                empty_message,
                ..
            } => {
                if error.is_some() {
                    "unavailable".into()
                } else if let Some(message) = empty_message
                    .as_ref()
                    .filter(|_| items.is_empty() && finder.is_none() && filter.trim().is_empty())
                {
                    message.clone()
                } else if let Some(finder) = finder {
                    finder
                        .summary
                        .clone()
                        .or_else(|| finder.subtitle())
                        .unwrap_or_else(|| format!("{} found", items.len()))
                } else if filter.trim().is_empty() {
                    format!("{} found", items.len())
                } else {
                    let visible = filtered_list_items(actions, items, filter).len();
                    format!("{visible}/{}", items.len())
                }
            }
            RowControl::ObjectArray(state) => item_count_label(state.entries.len()),
            RowControl::DisplayLayout(state) => format!("{} connected", state.displays().len()),
            RowControl::Gamepad { monitor, .. } => monitor
                .selected()
                .map(|controller| controller.name.clone())
                .unwrap_or_else(|| "Waiting".into()),
            RowControl::QrCode { url, .. } => url.clone().unwrap_or_default(),
            RowControl::Placement(spot) => placement_card::spot_label(*spot),
            RowControl::Unsupported { reason, .. } => reason.clone(),
        }
    }

    fn value_tone(&self, index: usize) -> SettingsValueTone {
        if index == self.level().selected
            && matches!(self.level().active_control, Some(ActiveControl::Edit(..)))
        {
            return SettingsValueTone::Normal;
        }
        match &self.level_rows()[index].control {
            RowControl::Toggle(value) | RowControl::PageToggle(value) => binary_state_tone(*value),
            RowControl::Select { .. }
            | RowControl::MultiSelect { .. }
            | RowControl::Number { .. }
            | RowControl::Color(_) => SettingsValueTone::Normal,
            RowControl::Text(value) if value.is_empty() => SettingsValueTone::Muted,
            RowControl::TextList(values) if values.is_empty() => SettingsValueTone::Muted,
            RowControl::ObjectArray(state) if state.entries.is_empty() => SettingsValueTone::Muted,
            RowControl::Text(_) | RowControl::TextList(_) | RowControl::ObjectArray(_) => {
                SettingsValueTone::Normal
            }
            RowControl::Action { error: Some(_), .. }
            | RowControl::Status { error: Some(_), .. }
            | RowControl::List { error: Some(_), .. } => SettingsValueTone::Danger,
            RowControl::Action { state_labels, .. } if !state_labels.is_empty() => {
                SettingsValueTone::Normal
            }
            RowControl::Action {
                active_query: None, ..
            } => SettingsValueTone::Success,
            RowControl::Action { active, .. } => binary_state_tone(*active),
            RowControl::Status { .. } => SettingsValueTone::Normal,
            RowControl::List {
                finder: Some(finder),
                ..
            } => finder
                .tone
                .map_or(SettingsValueTone::Normal, list_card::value_tone),
            RowControl::List {
                items,
                filter,
                empty_message: Some(_),
                ..
            } if items.is_empty() && filter.trim().is_empty() => SettingsValueTone::Muted,
            RowControl::List { .. } | RowControl::Gamepad { .. } => SettingsValueTone::Normal,
            RowControl::DisplayLayout(_) => SettingsValueTone::Normal,
            RowControl::QrCode { .. } | RowControl::Placement(_) => SettingsValueTone::Normal,
            RowControl::Unsupported { .. } => SettingsValueTone::Muted,
            RowControl::Page | RowControl::Subpage { .. } => SettingsValueTone::Normal,
        }
    }

    fn wheel_style(&self) -> WheelStyle {
        WheelStyle {
            bg: self.kit.grounds.menu.bg,
            border: self.kit.grounds.pane.mark,
            thumb_border: self.kit.grounds.pane.ink,
        }
    }

    fn body_has_focus(&self) -> bool {
        matches!(self.focus_level(), PanelFocus::Body) && !self.device_list_has_focus()
    }

    fn mark_selected<E: Styled + ParentElement>(&self, row: E, selected: bool) -> E {
        if !selected || !self.body_has_focus() {
            return row;
        }
        self.paint_body_selection(row)
    }

    fn paint_selection<E: Styled>(&self, row: E) -> E {
        super::components::paint_rail_selection(row, self.kit, self.rail_source_level())
    }

    fn paint_body_selection<E: Styled + ParentElement>(&self, row: E) -> E {
        paint_settings_selection(row, self.kit)
    }

    /// The freshness of a row's value: unavailable wins over loading, and a row
    /// with no runtime query is always idle.
    fn row_query_state(&self, index: usize) -> RowQueryState {
        self.query_state_of(&self.level_rows()[index])
    }

    fn query_state_of(&self, row: &Row) -> RowQueryState {
        let state = rollup_query_state(
            row_query_names(row)
                .into_iter()
                .map(|query| self.query_states.get(&(row.source, query.to_string()))),
            row.source == self.materialized_source,
        );
        absent_when_null(state, row, &self.applied_query_payloads)
    }

    /// Replaces a query-backed value with a spinner or an unavailable marker
    /// while its plugin has not answered. Status rows keep their own tone and
    /// error text once unavailable, but draw the same loading spinner.
    fn render_query_state_cell(&self, index: usize, row: RowGround) -> Option<Div> {
        let cell = || {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(qol_theme::SPACE_INSET))
                .flex_none()
                .w(px(value_cell_width(&self.level_rows()[index].control)))
                .justify_end()
        };
        match self.row_query_state(index) {
            RowQueryState::Loading => Some(cell().child(settings_query_spinner(
                ("settings-query-spinner", index),
                row,
                self.kit,
            ))),
            RowQueryState::Unavailable(_) | RowQueryState::Absent
                if !matches!(self.level_rows()[index].control, RowControl::Status { .. }) =>
            {
                Some(cell().child(self.unavailable_indicator(index)))
            }
            RowQueryState::Idle
            | RowQueryState::Ready
            | RowQueryState::Unavailable(_)
            | RowQueryState::Absent => None,
        }
    }

    fn render_value_cell(&self, index: usize, row: RowGround, cx: &mut Context<Self>) -> Div {
        if let Some(cell) = self.render_query_state_cell(index, row) {
            return cell;
        }
        match &self.level_rows()[index].control {
            RowControl::Toggle(active) | RowControl::PageToggle(active) => {
                return self.render_toggle_value(*active, row)
            }
            RowControl::Select { .. } | RowControl::MultiSelect { .. } => {
                return self.render_select_value(index, row);
            }
            RowControl::Number {
                value,
                min,
                max,
                step,
                ..
            } => {
                let number = NumberSpec {
                    value: *value,
                    min: *min,
                    max: *max,
                    step: *step,
                };
                return self.render_number_value(index, row, number, cx);
            }
            RowControl::Action { active, .. }
                if self.level_rows()[index].variant.as_deref() == Some("toggle") =>
            {
                return self.render_toggle_value(*active, row);
            }
            RowControl::Action { .. } => return self.render_action_value(index, row),
            RowControl::TextList(_) | RowControl::Status { .. } => return div(),
            RowControl::Unsupported { reason, .. } => {
                return settings_tag(
                    format!("Unsupported: {reason}"),
                    SettingsValueTone::Muted,
                    row,
                    self.kit,
                );
            }
            RowControl::Page
            | RowControl::Subpage { .. }
            | RowControl::Text(_)
            | RowControl::Color(_)
            | RowControl::List { .. }
            | RowControl::ObjectArray(_)
            | RowControl::DisplayLayout(_)
            | RowControl::Gamepad { .. }
            | RowControl::QrCode { .. }
            | RowControl::Placement(_) => {}
        }
        let mut cell = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(qol_theme::SPACE_INSET));
        if let RowControl::List { error: Some(_), .. } = self.level_rows()[index].control {
            return cell.child(self.unavailable_indicator(index));
        }
        if self.action_is_busy(index) {
            cell = cell.child(settings_action_spinner(
                ("settings-action-spinner", index),
                self.kit,
            ));
        }
        if let Some(color) = self.swatch_color(index) {
            cell = cell.child(settings_swatch(color));
        }
        if let Some(accent) = self.option_accent(index) {
            cell = cell.child(settings_accent_dot(accent));
        }
        let edits = matches!(
            self.level_rows()[index].control,
            RowControl::Text(_) | RowControl::Color(_)
        );
        if !edits {
            let fact = self.display_value(index);
            return cell
                .flex_none()
                .max_w(relative(VALUE_CELL_MAX_FRACTION))
                .justify_end()
                .children(
                    (!fact.is_empty())
                        .then(|| settings_tag(fact, self.value_tone(index), row, self.kit)),
                );
        }
        let value = if self.edit_selects_all(index) {
            settings_selected_text(self.kit.value(self.display_value(index)), self.kit)
        } else {
            settings_value_text(
                self.display_value(index),
                self.value_tone(index),
                row,
                self.kit,
            )
        };
        cell.flex_none()
            .min_w(px(value_cell_width(&self.level_rows()[index].control)))
            .max_w(relative(VALUE_CELL_MAX_FRACTION))
            .justify_end()
            .child(one_line(value.flex_shrink().min_w_0()))
    }

    fn unavailable_indicator(&self, index: usize) -> StatusIndicator {
        StatusIndicator::new(
            ("settings-unavailable", index),
            "unavailable",
            rgb(self.kit.grounds.pane.faint),
        )
    }

    fn render_toggle_value(&self, active: bool, row: RowGround) -> Div {
        div().child(SettingsToggle::new(active, row, self.kit))
    }

    fn row_tag(&self, index: usize, ground: RowGround) -> Option<Div> {
        let row = &self.level_rows()[index];
        let status = matches!(row.control, RowControl::Status { .. });
        match self.row_query_state(index) {
            RowQueryState::Loading => return None,
            RowQueryState::Unavailable(_) | RowQueryState::Absent if !status => return None,
            _ => {}
        }
        let (text, tone) = match &row.control {
            RowControl::Select { .. } | RowControl::MultiSelect { .. } => {
                (self.display_value(index), SettingsValueTone::Normal)
            }
            RowControl::Status { error: Some(_), .. } => {
                ("unavailable".to_string(), SettingsValueTone::Muted)
            }
            RowControl::Status { tone, .. } => {
                (self.display_value(index), list_card::value_tone(*tone))
            }
            RowControl::TextList(values) => (
                format!("{} {}", values.len(), plural(values.len(), "item")),
                SettingsValueTone::Normal,
            ),
            _ => return None,
        };
        (!text.is_empty()).then(|| settings_tag(text, tone, ground, self.kit))
    }

    fn render_select_value(&self, index: usize, row: RowGround) -> Div {
        let art = match &self.level_rows()[index].control {
            RowControl::Select {
                options,
                index: chosen,
                ..
            } => ChoiceArt::Picture(choose_card::option_art(options, *chosen)),
            RowControl::MultiSelect {
                options, selected, ..
            } => choose_card::multi_select_art(options, selected),
            _ => return div(),
        };
        div().child(SettingsWell::new(art, row, self.kit))
    }

    fn render_number_value(
        &self,
        index: usize,
        row: RowGround,
        number: NumberSpec,
        cx: &mut Context<Self>,
    ) -> Div {
        let edit = match &self.level().active_control {
            Some(ActiveControl::Edit(edit)) if index == self.level().selected => Some(edit),
            _ => None,
        };
        let row_spec = &self.level_rows()[index];
        let level = match &row_spec.control {
            RowControl::Number {
                level: Some(level), ..
            } => Some(level.value),
            _ => None,
        };
        let flavor = SliderFlavor::from_variant(row_spec.variant.as_deref(), level);
        let id = row_spec.id.clone();
        let key = (index, id.clone());
        let dragging = self.slider_drag.as_ref() == Some(&key);
        let interact = move |element: Div| {
            element.child(compact_track(
                cx,
                (index, id),
                ("settings-number-hover", index),
                panel_slider_drag,
                panel_number_slider,
                move |panel: &mut SettingsPanelView,
                      fraction: f32,
                      coarse: bool,
                      cx: &mut Context<SettingsPanelView>| {
                    panel.scrub_number_field(index, fraction, coarse, cx);
                },
                move |panel: &mut SettingsPanelView, cx: &mut Context<SettingsPanelView>| {
                    panel.release_number_field(index, cx);
                },
            ))
        };
        self.number_slider.draw(
            SliderField {
                key,
                number,
                edit,
                dragging,
                unit: number_unit(&self.level_rows()[index]),
                zero: None,
                stops: None,
            },
            FieldLook {
                flavor,
                display: self.display_value(index),
            },
            interact,
            row,
            self.kit,
        )
    }

    fn render_action_value(&self, index: usize, row: RowGround) -> Div {
        settings_action_word(
            ("settings-action-spinner", index),
            RUN_VERB,
            self.action_is_busy(index),
            row,
            self.kit,
        )
    }

    fn action_is_busy(&self, index: usize) -> bool {
        action_shows_spinner(&self.level_rows()[index])
    }

    fn swatch_color(&self, index: usize) -> Option<u32> {
        let RowControl::Color(value) = &self.level_rows()[index].control else {
            return None;
        };
        let text = if index == self.level().selected {
            match &self.level().active_control {
                Some(ActiveControl::Edit(edit)) => edit.text(),
                Some(ActiveControl::Wheel(wheel)) => return parsed_color(&wheel.value),
                None => value,
            }
        } else {
            value
        };
        parsed_color(text)
    }

    fn option_accent(&self, index: usize) -> Option<u32> {
        let RowControl::Select { options, index, .. } = &self.level_rows()[index].control else {
            return None;
        };
        options.get(*index)?.accent
    }

    fn row_bounds_canvas(&self, index: usize) -> AnyElement {
        let row_bounds = Rc::clone(&self.level().row_bounds[index]);
        canvas(
            move |bounds, _, _| row_bounds.set(Some(bounds)),
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
        .into_any_element()
    }

    fn render_row(&self, index: usize, cx: &mut Context<Self>) -> Div {
        let row = &self.level_rows()[index];
        let mut container = div().flex().flex_col().gap(px(qol_theme::SPACE_TIGHT));

        if self.level().entries.is_some() {
            let offset = self.entries_offset(index, std::time::Instant::now());
            return container
                .relative()
                .top(px(offset))
                .child(self.render_entries_row(index, cx));
        }
        if self.level().form.is_some() {
            return container.child(self.render_form_row(index, cx));
        }
        if self.level().list_card {
            return container.child(self.render_list_card_item(index, cx));
        }
        if opens_a_page(&row.control) {
            return container.child(self.render_page_link(index, cx));
        }
        if matches!(row.control, RowControl::List { .. }) {
            return container.child(self.render_list(index, cx));
        }
        if matches!(row.control, RowControl::ObjectArray(_)) {
            return container.child(self.render_object_array(index, cx));
        }
        if matches!(row.control, RowControl::QrCode { .. }) && self.level().live_card {
            return container.child(self.render_qr_code(index));
        }
        if matches!(row.control, RowControl::Placement(_)) && self.level().live_card {
            return container.child(self.render_placement(index, cx));
        }
        if matches!(row.control, RowControl::Gamepad { .. })
            && (self.level().live_card || self.level().list_item.is_some())
        {
            return container.child(self.render_gamepad(index, cx));
        }
        let label = match &row.control {
            RowControl::Action {
                active: true,
                active_label: Some(label),
                ..
            } => label.clone(),
            _ => row.label.clone(),
        };
        let selected = index == self.level().selected;
        let ground = RowGround::of(selected, self.body_has_focus());
        let in_item_card = self.level().list_item.is_some();
        let danger = in_item_card && row.variant.as_deref() == Some(ITEM_ROW_DANGER);
        let member = in_item_card && row.variant.as_deref() == Some(ITEM_ROW_MEMBER);
        let control = in_item_card && item_control_index(row).is_some();
        let description =
            row_description(row, &self.query_state_of(row), &self.applied_query_payloads);
        let label_group = if danger {
            settings_destroy_label_group(label, description, ground, self.kit)
        } else {
            settings_tagged_label_group(
                label,
                self.row_tag(index, ground),
                description,
                ground,
                self.kit,
            )
        };
        let value_cell = self.render_value_cell(index, ground, cx);
        let opens = !in_item_card && row_opens(&row.control);
        let mut line = SettingsRow::setting(("settings-row", index), self.kit)
            .selected(selected, self.body_has_focus())
            .opens(opens)
            .destroys(danger)
            .child(label_group)
            .child(self.row_bounds_canvas(index))
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                if !event.standard_click() {
                    return;
                }
                this.click_row(index, window, cx);
            }));
        if !in_item_card || member || control {
            line = line.child(value_cell);
        }
        container = container.child(line);
        let error = match &row.control {
            RowControl::Action {
                error: Some(error), ..
            }
            | RowControl::Status {
                error: Some(error), ..
            } => Some(error),
            _ => None,
        };
        if let Some(error) = error {
            container = container.child(settings_error_line(error.clone(), self.kit));
        }
        container
    }

    fn render_gamepad(&self, index: usize, cx: &mut Context<Self>) -> Stateful<Div> {
        let row = &self.level_rows()[index];
        let RowControl::Gamepad { monitor, .. } = &row.control else {
            return div().id(("settings-gamepad-empty", index));
        };
        let selected = index == self.level().selected;
        div()
            .id(("settings-gamepad", index))
            .h(px(super::PANEL_GAMEPAD_HEIGHT))
            .map(|card| settings_card(card, selected, self.kit))
            .cursor(CursorStyle::PointingHand)
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                if !event.standard_click() {
                    return;
                }
                let already_selected = this.level().selected == index;
                this.level_mut().selected = index;
                if already_selected {
                    this.select_next_gamepad();
                }
                cx.notify();
            }))
            .child(gamepad_panel(
                monitor,
                &row.label,
                row.description.as_deref(),
                self.kit,
            ))
    }

    fn render_source_menu_item(
        &self,
        index: usize,
        quiet: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let label = self.plugin_title(index);
        let active = index == self.selected_source;
        let mark = self
            .panel
            .sources
            .get(index)
            .map_or(qol_theme::Mark::Qol, |source| source.mark);
        let line = qol_theme::Mark::line_on(if active {
            &self.kit.grounds.band
        } else {
            &self.kit.grounds.rail
        });
        let mut item = div()
            .id(("settings-source", index))
            .when(quiet, |item| item.opacity(RAIL_SECTION_OPACITY))
            .relative()
            .flex()
            .items_center()
            .w(px(super::PANEL_RAIL_WIDTH))
            .ml(px(-qol_theme::SPACE_INSET))
            .h(px(super::PANEL_RAIL_ITEM_HEIGHT))
            .min_h(px(RAIL_ITEM_MIN_HEIGHT))
            .px(px(qol_theme::SPACE_INSET + qol_theme::SPACE_CELL))
            .gap(px(qol_theme::SPACE_INSET))
            .child(crate::icon::mark(mark, super::PANEL_RAIL_MARK_SIZE, line))
            .child(rail_item_label(label, active, self.kit))
            .cursor(CursorStyle::PointingHand);
        if active {
            item = self.paint_selection(item);
        }
        item.on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
            if !event.standard_click() {
                return;
            }
            if this.raise_top_form_question(cx) {
                cx.notify();
                return;
            }
            this.forget_last_visit(cx);
            this.select_source(index, cx);
            this.move_rail(false, true);
            this.descend_source_menu(window, cx);
            cx.notify();
        }))
    }

    fn render_rail_plugin_caption(&self, quiet: bool) -> impl IntoElement {
        let plugins = self.panel.installed_plugins.unwrap_or_else(|| {
            self.panel
                .sources
                .iter()
                .filter(|source| source.group == PanelSourceGroup::Plugin)
                .count()
        });
        let detail = match plugins {
            1 => "1 installed".to_string(),
            count => format!("{count} installed"),
        };
        rail_caption(
            "Plugins",
            Some(SharedString::from(detail)),
            self.rail_source_level() && !quiet,
        )
        .when(quiet, |caption| caption.opacity(RAIL_SECTION_OPACITY))
        .id("settings-rail-plugin-caption")
    }

    fn rail_item_dot_spacer(&self, dot: Option<Div>) -> AnyElement {
        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_end()
            .w_full()
            .h(px(super::PANEL_RAIL_ITEM_HEIGHT))
            .min_h(px(RAIL_ITEM_MIN_HEIGHT))
            .px(px(qol_theme::SPACE_CELL))
            .children(dot)
            .into_any_element()
    }

    fn rail_caption_dot_spacer(&self) -> AnyElement {
        div()
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .justify_end()
            .w_full()
            .h(px(rail_caption_height()))
            .mb(px(qol_theme::SPACE_INSET))
            .px(px(qol_theme::SPACE_CELL))
            .into_any_element()
    }

    fn render_rail_dot(&self) -> Div {
        let halo = self.kit.washes.halo_attention.packed();
        self.kit.status_dot(self.kit.palette.warning, halo)
    }

    fn render_list(&self, index: usize, cx: &mut Context<Self>) -> Stateful<Div> {
        let row = &self.level_rows()[index];
        let RowControl::List {
            active_label,
            active: runtime_active,
            filter,
            ..
        } = &row.control
        else {
            return div().id(("settings-list", index));
        };
        let ground = RowGround::of(index == self.level().selected, self.body_has_focus());
        let mut header_status = div().flex().items_center().gap(px(qol_theme::SPACE_INSET));
        if *runtime_active {
            header_status = header_status.child(
                StatusIndicator::new(
                    ("settings-list-activity", index),
                    active_label.as_deref().unwrap_or("Live").to_string(),
                    rgb(self.kit.palette.success),
                )
                .pulse(),
            );
        }
        let loading = matches!(self.row_query_state(index), RowQueryState::Loading);
        if loading {
            header_status = header_status.child(settings_query_spinner(
                ("settings-list-query-spinner", index),
                ground,
                self.kit,
            ));
        }
        let value = self.display_value(index);
        let tag = (!loading && !value.is_empty())
            .then(|| settings_tag(value, self.value_tone(index), ground, self.kit));
        let mut container = div()
            .id(("settings-list", index))
            .relative()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |_, _: &MouseDownEvent, _, _| {
                    qol_runtime::probe!("SETTINGS_INPUT", "phase=list-mouse-down index={}", index);
                }),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                if !event.standard_click() {
                    return;
                }
                this.click_row(index, window, cx);
            }))
            .flex()
            .flex_col()
            .flex_none()
            .gap(px(qol_theme::SPACE_TIGHT))
            .h(px(row_body_height(row, false)))
            .justify_center()
            .overflow_hidden()
            .px(px(qol_theme::SPACE_INSET))
            .py(px(qol_theme::SPACE_TIGHT))
            .map(|card| settings_card(card, false, self.kit));
        if index == self.level().selected {
            container = self.mark_selected(container, true);
        }
        container = container.child(settings_block_header(
            list_header_height(row),
            settings_tagged_label_group(
                if filter.trim().is_empty() {
                    row.label.clone()
                } else {
                    filter.clone()
                },
                tag,
                row.description.clone().map(Into::into),
                ground,
                self.kit,
            ),
            header_status,
            row_opens(&row.control),
            ground,
            self.kit,
        ));
        container.child(self.row_bounds_canvas(index))
    }

    fn render_qr_code(&self, index: usize) -> Div {
        let row = &self.level_rows()[index];
        let highlighted = index == self.level().selected && self.body_has_focus();
        let loading = matches!(self.row_query_state(index), RowQueryState::Loading);
        qr_code_display(
            row,
            index,
            highlighted,
            loading,
            row_body_height(row, true),
            list_header_height(row),
            self.kit,
        )
    }

    fn render_object_array(&self, index: usize, cx: &mut Context<Self>) -> Div {
        let row = &self.level_rows()[index];
        let RowControl::ObjectArray(_) = &row.control else {
            return div();
        };
        self.render_block_frame(index, row, self.display_value(index), cx)
    }

    fn render_block_frame(
        &self,
        index: usize,
        row: &Row,
        value: String,
        cx: &mut Context<Self>,
    ) -> Div {
        let ground = RowGround::of(index == self.level().selected, self.body_has_focus());
        let mut container = div()
            .flex()
            .flex_col()
            .flex_none()
            .gap(px(qol_theme::SPACE_TIGHT))
            .h(px(row_body_height(row, false)))
            .relative()
            .justify_center()
            .overflow_hidden()
            .px(px(qol_theme::SPACE_INSET))
            .py(px(qol_theme::SPACE_TIGHT))
            .map(|card| settings_card(card, false, self.kit));
        if index == self.level().selected {
            container = self.mark_selected(container, true);
        }
        container = container.child(
            settings_block_header(
                list_header_height(row),
                settings_tagged_label_group(
                    row.label.clone(),
                    (!value.is_empty())
                        .then(|| settings_tag(value, self.value_tone(index), ground, self.kit)),
                    row.description.clone().map(Into::into),
                    ground,
                    self.kit,
                ),
                div(),
                row_opens(&row.control),
                ground,
                self.kit,
            )
            .id(("settings-block-header", index))
            .cursor(CursorStyle::PointingHand)
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                if !event.standard_click() {
                    return;
                }
                this.level_mut().selected = index;
                this.activate(window, cx);
                cx.notify();
            })),
        );
        container.child(self.row_bounds_canvas(index))
    }
}

fn theme_override_values(values: &serde_json::Value) -> (Option<&str>, Option<&str>) {
    (
        values
            .get("native_theme")
            .and_then(serde_json::Value::as_str),
        values.get("accent").and_then(serde_json::Value::as_str),
    )
}

// The surface and the host focus this handle on open, replace and reveal; it names whichever
// body the panel has decided should hold focus.
impl Focusable for SettingsPanelView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_target()
    }
}

impl Render for SettingsPanelView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(debug_assertions)]
        let build_started = std::time::Instant::now();
        self.kit = crate::kit::kit();
        let active = window.is_window_active();
        let was_active = self
            .poll_visible
            .swap(active, std::sync::atomic::Ordering::Relaxed);
        if was_active != active {
            for nudge in &self.sampler_nudges {
                let _ = nudge.unbounded_send(());
            }
        }
        if self.subscriptions.is_empty() {
            self.subscriptions
                .push(cx.observe_window_activation(window, |view, window, cx| {
                    if window.is_window_active() {
                        view.reload_stored_values(cx);
                    } else {
                        view.put_down();
                        view.leave_display_layout(cx);
                        cx.notify();
                    }
                }));
        }
        self.reconcile_monitor_frame(cx);
        if !self.frame_pump_armed {
            self.pump_frame_paced_samples(window, cx);
        }
        if self.entries_moving() {
            window.request_animation_frame();
        }
        self.fit_lists();
        self.reconcile_focus(window, cx);
        self.remember_page_scroll(cx);
        let (rail, rail_dots): (Vec<AnyElement>, Vec<AnyElement>) = if self.rail_is_open() {
            let groups = self
                .panel
                .sources
                .iter()
                .map(|source| source.group)
                .collect::<Vec<_>>();
            let active_group = groups.get(self.selected_source).copied();
            let quiet = |index: usize| match (active_group, groups.get(index)) {
                (Some(active), Some(group)) => *group != active,
                _ => false,
            };
            let mut rail = vec![rail_caption(
                "Core",
                self.panel.version.clone(),
                self.rail_source_level() && !quiet(0),
            )
            .when(quiet(0), |caption| caption.opacity(RAIL_SECTION_OPACITY))
            .id("settings-rail-core-caption")
            .into_any_element()];
            let mut rail_dots = vec![self.rail_caption_dot_spacer()];
            let separators = rail_group_breaks(&groups);
            for index in 0..self.sources.len() {
                if separators.contains(&index) {
                    rail.push(
                        self.render_rail_plugin_caption(quiet(index))
                            .into_any_element(),
                    );
                    rail_dots.push(self.rail_caption_dot_spacer());
                }
                rail.push(
                    self.render_source_menu_item(index, quiet(index), cx)
                        .into_any_element(),
                );
                let attention = self
                    .attention
                    .contains(self.sources[index].plugin_id.as_str());
                let dot = attention.then(|| self.render_rail_dot());
                rail_dots.push(self.rail_item_dot_spacer(dot));
            }
            let child = rail_child_index(self.selected_source, &separators);
            let lead = (self.selected_source == 0 || separators.contains(&self.selected_source))
                .then(|| child - 1);
            self.rail_scroll.follow(
                Some(child),
                lead,
                px(crate::scrollbar::OVERFLOW_FADE_HEIGHT),
            );
            (rail, rail_dots)
        } else {
            (Vec::new(), Vec::new())
        };
        let items = self.body_items(cx);
        let custom_view = self.shown_custom_view().map(|custom| custom.view.clone());
        let revealed = (self.closing && custom_view.is_none() && self.stack.len() > 1).then(|| {
            self.render_level.set(self.stack.len() - 2);
            let items = self.body_items(cx);
            self.render_level.set(usize::MAX);
            items
        });
        #[cfg(debug_assertions)]
        qol_runtime::probe!(
            "SETTINGS_FRAME",
            "phase=build rows={} rail={} elapsed_us={}",
            items.len(),
            rail.len(),
            build_started.elapsed().as_micros()
        );
        self.kit
            .window()
            .id("settings-panel")
            .track_focus(&self.focus_handle)
            .capture_key_down(cx.listener(Self::on_capture_key))
            .on_key_down(cx.listener(Self::on_key))
            .on_modifiers_changed(cx.listener(Self::on_carry_modifiers))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, event: &MouseDownEvent, _, _| {
                    qol_runtime::probe!(
                        "SETTINGS_INPUT",
                        "phase=root-mouse-down pos={:?}",
                        event.position
                    );
                }),
            )
            .flex()
            .flex_col()
            .child(self.render_band(cx))
            .child(self.render_content(
                cx,
                window.viewport_size().width.to_f64() as f32,
                rail,
                rail_dots,
                items,
                revealed,
                custom_view,
            ))
            .when_some(self.save_error.clone(), |root, message| {
                root.child(self.render_failure_bar(message))
            })
            .child(self.render_hint_bar(cx))
            .child(self.resize_canvas())
            .when_some(self.pending_toggle.as_ref(), |root, pending| {
                root.child(pending.prompt.render(self.kit, |answer| {
                    cx.listener(move |this, event: &ClickEvent, _, cx| {
                        if event.standard_click() {
                            this.answer_pending_toggle(answer, cx);
                        }
                    })
                }))
            })
    }
}

impl SettingsPanelView {
    fn body_items(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        if self.level().question.is_some() {
            return self.render_question_card(cx);
        }
        if self.level().choose.is_some() {
            return self.render_choose_card(cx);
        }
        let mut items: Vec<AnyElement> = Vec::new();
        if self.level().display_layout.is_some() {
            items.extend(self.render_display_layout_card(cx));
        } else {
            let finder = self.finder_body();
            let groups = self.body_groups();
            let found = groups.len().saturating_sub(1);
            for (group, (title, detail, rows)) in groups.into_iter().enumerate() {
                let finder = finder.as_ref().filter(|_| group == found && group > 0);
                let labels = self.labelled_rows(&rows);
                if self.group_header_shows(&title, detail.as_deref(), &labels) {
                    let here = self.body_has_focus() && rows.contains(&self.level().selected);
                    let header = self.render_group_header(&title, detail.as_deref(), here);
                    let header = match finder.and_then(|body| body.summary.clone()) {
                        Some((summary, live)) => header.summary(summary, live),
                        None => header,
                    };
                    items.push(header.into_any_element());
                }
                let empty = rows.is_empty();
                for index in rows {
                    if is_inline_list(&self.level_rows()[index].control) {
                        items.extend(self.render_inline_lines(index, cx));
                        continue;
                    }
                    items.push(self.render_row(index, cx).into_any_element());
                }
                if let Some(body) = finder.filter(|_| empty) {
                    items.push(
                        settings_finder_empty(
                            body.empty_title.clone(),
                            body.empty_detail.clone().map(SharedString::from),
                            self.kit,
                        )
                        .into_any_element(),
                    );
                }
            }
        }
        items
    }

    fn render_card(
        &self,
        level_index: usize,
        items: Vec<AnyElement>,
        custom_view: Option<AnyView>,
        devices: Option<AnyElement>,
    ) -> Div {
        let children = items.len();
        let front = level_index + 1 == self.stack.len();
        let has_custom_view = custom_view.is_some();
        let body = if let Some(custom_view) = custom_view {
            div()
                .id(("settings-panel-body", level_index))
                .size_full()
                .flex()
                .flex_col()
                .gap(px(qol_theme::SPACE_TIGHT))
                .child(custom_view)
        } else {
            settings_page()
                .id(("settings-panel-body", level_index))
                .track_scroll(self.stack[level_index].body_scroll.handle())
                .overflow_y_scroll()
                .when(front && self.filter_open, |body| {
                    body.pt(px(FILTER_OVERLAY_HEIGHT))
                })
                .children(items)
        };
        let body_bounds = Rc::clone(&self.body_bounds);
        let frame_bounds = canvas(
            move |bounds, _, _| body_bounds.set(Some(bounds)),
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0();
        let beside_devices = devices.is_some();
        let frame = div()
            .relative()
            .flex_1()
            .min_h(px(0.))
            .map(|frame| {
                if beside_devices {
                    frame.min_w_0()
                } else {
                    frame.w_full()
                }
            })
            .flex()
            .flex_col()
            .child(body)
            .when(front, |frame| frame.child(frame_bounds))
            .when(front && !has_custom_view, |frame| {
                frame.child(self.kit.scroll_cue(
                    "settings-body-bar",
                    crate::scrollbar::ScrollSource::Handle {
                        handle: self.stack[level_index].body_scroll.handle().clone(),
                        children,
                    },
                    self.kit.grounds.pane,
                ))
            })
            .when(self.filter_open && front && !has_custom_view, |frame| {
                frame.child(self.render_filter_overlay())
            });
        let card = div().flex_1().min_w_0().h_full().flex().flex_col();
        match devices {
            Some(devices) => card.child(
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .w_full()
                    .flex()
                    .flex_row()
                    .child(devices)
                    .child(frame),
            ),
            None => card.child(frame),
        }
    }

    fn render_device_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(pane) = self.device_pane() else {
            return div().into_any_element();
        };
        let focused = self.device_list_has_focus();
        let context = PictureContext::for_accent(
            qol_theme::runtime_theme().mode,
            qol_theme::runtime_accent_key(),
        );
        let mut entries = Vec::new();
        for (label, members) in pane.groups() {
            entries.push(settings_device_kind(label, self.kit).into_any_element());
            for index in members {
                let device = &pane.devices[index];
                let light = match device.presence {
                    Presence::Live => DeviceLight::Live,
                    Presence::Away => DeviceLight::Away,
                    Presence::Fixed => DeviceLight::Unlit,
                };
                let entry = SettingsDeviceEntry::new(
                    device.name.clone(),
                    device.picture.clone(),
                    context,
                    self.kit,
                )
                .status(device.status.clone().map(SharedString::from), light)
                .chosen(index == pane.selected, focused);
                entries.push(
                    div()
                        .id(("settings-device", index))
                        .cursor(CursorStyle::PointingHand)
                        .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                            if event.standard_click() {
                                this.choose_device(index);
                                this.leave_device();
                                cx.notify();
                            }
                        }))
                        .child(entry)
                        .into_any_element(),
                );
            }
        }
        let children = entries.len();
        settings_device_list(self.rail_is_open(), self.kit)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, _, cx| {
                    this.leave_device();
                    cx.notify();
                }),
            )
            .child(
                div()
                    .id("settings-device-list")
                    .track_scroll(&self.device_scroll)
                    .size_full()
                    .py(px(qol_theme::SPACE_INSET))
                    .flex()
                    .flex_col()
                    .overflow_y_scroll()
                    .children(entries),
            )
            .child(self.kit.scroll_cue(
                "settings-devices-bar",
                crate::scrollbar::ScrollSource::Handle {
                    handle: self.device_scroll.clone(),
                    children,
                },
                self.kit.grounds.rail,
            ))
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_content(
        &self,
        cx: &mut Context<Self>,
        width: f32,
        rail: Vec<AnyElement>,
        rail_dots: Vec<AnyElement>,
        items: Vec<AnyElement>,
        revealed: Option<Vec<AnyElement>>,
        custom_view: Option<AnyView>,
    ) -> Div {
        let mut depth = self.stack.len() - 1;
        let mut devices = (custom_view.is_none() && self.device_list_shows())
            .then(|| self.render_device_list(cx));
        let mut devices_at = |level: usize| if level == 0 { devices.take() } else { None };
        let mut card = self.render_card(depth, items, custom_view, devices_at(depth));
        let drawer = revealed.map(|items| {
            let slide = deck::exit(self.deck_transition.step, depth, width);
            let leaving = std::mem::replace(
                &mut card,
                self.render_card(depth - 1, items, None, devices_at(depth - 1)),
            );
            depth -= 1;
            (leaving, slide)
        });
        let card =
            card.capture_any_mouse_down(cx.listener(|this, event: &MouseDownEvent, _, cx| {
                if event.button == MouseButton::Left {
                    this.press_body(cx);
                }
            }));
        let base = div().flex_1().min_h(px(0.)).flex().flex_row().items_start();
        let settled = self.deck_transition.snapped
            || !transition_in_flight(self.deck_transition.started, std::time::Instant::now());
        let slide = if drawer.is_some() || settled {
            None
        } else {
            deck::slide(self.deck_transition.step, self.deck_motion, depth, width)
        };
        let deck_ease = || crate::motion::animation(qol_theme::Motion::SETTLE);
        if !self.rail_is_open() {
            if depth == 0 && drawer.is_none() {
                let card = match slide {
                    Some(slide) => card
                        .absolute()
                        .right_0()
                        .top_0()
                        .bottom_0()
                        .with_animation(
                            ("settings-card-deck-slide", slide.step),
                            deck_ease(),
                            move |card, delta| {
                                card.left(px(slide.from + (slide.to - slide.from) * delta))
                            },
                        )
                        .into_any_element(),
                    None => card.into_any_element(),
                };
                return base.child(card);
            }
            return base.child(self.render_deck(depth, card, slide, drawer, cx));
        }
        let entering = self.rail_covered();
        let progress = move |delta: f32| if entering { delta } else { 1.0 - delta };
        let step = self.rail_transition.step;
        let snapped = self.rail_transition.snapped
            || !transition_in_flight(self.rail_transition.started, std::time::Instant::now());
        let ease = || crate::motion::animation(qol_theme::Motion::SETTLE);
        let rail_children = rail.len();
        let rail_column = div()
            .id("settings-section-rail")
            .flex_none()
            .relative()
            .flex()
            .flex_col()
            .h_full()
            .w(px(super::PANEL_RAIL_WIDTH))
            .child(
                div()
                    .id("settings-rail-scroll")
                    .flex_1()
                    .min_h(px(0.))
                    .w_full()
                    .flex()
                    .flex_col()
                    .p(px(qol_theme::SPACE_INSET))
                    .track_scroll(self.rail_scroll.handle())
                    .overflow_y_scroll()
                    .children(rail),
            )
            .child(self.kit.scroll_cue(
                "settings-rail-bar",
                crate::scrollbar::ScrollSource::Handle {
                    handle: self.rail_scroll.handle().clone(),
                    children: rail_children,
                },
                self.kit.grounds.rail,
            ));
        let rail_attention = div()
            .absolute()
            .left_0()
            .top_0()
            .bottom_0()
            .w(px(super::PANEL_RAIL_WIDTH))
            .overflow_hidden()
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top(self.rail_scroll.painted_offset_y())
                    .h_full()
                    .flex()
                    .flex_col()
                    .w(px(super::PANEL_RAIL_WIDTH))
                    .p(px(qol_theme::SPACE_INSET))
                    .children(rail_dots),
            );
        let scrim = rail_scrim_layer(self.kit)
            .id("settings-rail-back")
            .when(entering, |scrim| {
                scrim
                    .occlude()
                    .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                    .on_click(|event: &ClickEvent, window, cx| {
                        if event.standard_click() {
                            window.defer(cx, |window, cx| {
                                window.dispatch_keystroke(
                                    Keystroke {
                                        modifiers: Modifiers::default(),
                                        key: "escape".into(),
                                        key_char: None,
                                    },
                                    cx,
                                );
                            });
                        }
                    })
            });
        let custom_breadcrumbs = if self.custom_page_shown() {
            self.custom_view()
                .map(|custom| custom.breadcrumb_labels(cx).len())
                .unwrap_or(0)
        } else {
            0
        };
        let rail_depth = depth + custom_breadcrumbs;
        let rest = deck::rail_opacity(rail_depth);
        let deck_slide = slide.or_else(|| drawer.as_ref().map(|(_, slide)| *slide));
        let rail_column = if !snapped {
            rail_column
                .child(scrim.with_animation(
                    ("settings-rail-scrim", step),
                    ease(),
                    move |scrim, delta| scrim.opacity(progress(delta)),
                ))
                .with_animation(("settings-rail-dim", step), ease(), move |rail, delta| {
                    rail.opacity(1.0 - (1.0 - rest) * progress(delta))
                })
                .into_any_element()
        } else if let Some(slide) = deck_slide {
            let from = deck::rail_opacity(slide.from_depth);
            let reached = progress(1.0);
            rail_column
                .child(scrim.opacity(reached))
                .with_animation(
                    ("settings-rail-depth", self.deck_transition.step),
                    crate::motion::animation(qol_theme::Motion::SETTLE),
                    move |rail, delta| {
                        let rest = from + (rest - from) * delta;
                        rail.opacity(1.0 - (1.0 - rest) * reached)
                    },
                )
                .into_any_element()
        } else {
            let reached = progress(1.0);
            rail_column
                .child(scrim.opacity(reached))
                .opacity(1.0 - (1.0 - rest) * reached)
                .into_any_element()
        };
        let card_layer = match depth {
            0 if drawer.is_none() => {
                let card = deck::card_edges(
                    card.absolute().right_0().top_0().bottom_0(),
                    self.kit,
                    self.hairline(),
                )
                .map(|card| floating_card(card, self.kit));
                if snapped {
                    let reached = progress(1.0);
                    let base = super::PANEL_RAIL_WIDTH - RAIL_CARD_OVERLAP * reached;
                    let card = card.rounded_l(px(qol_theme::RADIUS_CARD * reached));
                    match slide {
                        Some(slide) => card
                            .with_animation(
                                ("settings-card-deck-slide", slide.step),
                                deck_ease(),
                                move |card, delta| {
                                    card.left(px(base
                                        + slide.from
                                        + (slide.to - slide.from) * delta))
                                },
                            )
                            .into_any_element(),
                        None => card.left(px(base)).into_any_element(),
                    }
                } else {
                    card.with_animation(
                        ("settings-card-slide", step),
                        ease(),
                        move |card, delta| {
                            let reached = progress(delta);
                            card.left(px(super::PANEL_RAIL_WIDTH - RAIL_CARD_OVERLAP * reached))
                                .rounded_l(px(qol_theme::RADIUS_CARD * reached))
                        },
                    )
                    .into_any_element()
                }
            }
            _ => {
                let deck = self
                    .render_deck(depth, card, slide, drawer, cx)
                    .absolute()
                    .right_0()
                    .top_0()
                    .bottom_0();
                if snapped {
                    let reached = progress(1.0);
                    deck.left(px(super::PANEL_RAIL_WIDTH - RAIL_CARD_OVERLAP * reached))
                        .into_any_element()
                } else {
                    deck.with_animation(
                        ("settings-card-slide", step),
                        ease(),
                        move |deck, delta| {
                            let reached = progress(delta);
                            deck.left(px(super::PANEL_RAIL_WIDTH - RAIL_CARD_OVERLAP * reached))
                        },
                    )
                    .into_any_element()
                }
            }
        };
        base.relative()
            .child(rail_column)
            .child(rail_attention)
            .child(card_layer)
    }

    fn render_deck(
        &self,
        depth: usize,
        card: Div,
        slide: Option<DeckSlide>,
        closing: Option<(Div, DeckSlide)>,
        cx: &mut Context<Self>,
    ) -> Div {
        let view = cx.weak_entity();
        let on_sliver: deck::SliverClick = Rc::new(move |level, window, cx| {
            let _ = view.update(cx, |this, cx| this.back_to(level, window, cx));
        });
        deck::render(
            self.kit,
            card,
            deck::DeckFrame {
                depth,
                slide,
                closing,
                animation_id: "settings-card-deck-slide",
                marks: self.card_marks.iter().take(depth).copied().collect(),
                on_sliver: Some(on_sliver),
            },
        )
    }

    fn hairline(&self) -> Rgba {
        rgba(self.kit.washes.hairline.packed())
    }

    fn render_band(&self, cx: &Context<Self>) -> Div {
        let trail = self.trail(cx);
        let crumbs = CrumbTrail::new(
            "settings-crumb-trail",
            trail.iter().map(|crumb| crumb.to_lowercase()),
            self.kit,
        );
        let band = settings_band_bar(super::PANEL_BAND_HEIGHT, self.kit);
        if self.custom_page_shown() {
            return band.panel_drag_area().child(crumbs);
        }
        let first_card = trail.len().saturating_sub(self.stack.len() - 1);
        let view = cx.weak_entity();
        let gesture = self.drag_gesture.clone();
        band.panel_drag_after(&self.drag_gesture)
            .child(crumbs.on_crumb(move |index, window, cx| {
                if gesture.borrow().is_moving() {
                    return;
                }
                let level = crumb_level(index, first_card);
                let _ = view.update(cx, |this, cx| this.back_to(level, window, cx));
            }))
    }

    fn render_filter_field(&self) -> Div {
        settings_filter_field(
            &self.filter,
            super::PANEL_FILTER_HEIGHT,
            self.filter_open,
            self.kit,
        )
    }

    fn render_filter_overlay(&self) -> Div {
        settings_filter_overlay(self.kit).child(self.render_filter_field())
    }

    fn body_groups(&self) -> Vec<(String, Option<String>, Vec<usize>)> {
        if !self.filtering() || self.finder().is_some() {
            return (0..self.level().sections.len())
                .filter(|section| {
                    self.level().sections[*section].source == self.materialized_source
                })
                .map(|section| {
                    let visible = self.section_filtered_rows(section);
                    (
                        self.section_title(section),
                        self.section_detail(section),
                        visible,
                    )
                })
                .filter(|(_, _, rows)| !rows.is_empty() || self.level().list_card)
                .collect();
        }
        let mut groups = Vec::new();
        let mut pages = Vec::new();
        let mut pages_at = None;
        for source in 0..self.sources.len() {
            let mut rows = Vec::new();
            for section in 0..self.level().sections.len() {
                if self.level().sections[section].source == source {
                    rows.extend(self.section_filtered_rows(section));
                }
            }
            if self.panel.sources[source].custom {
                pages_at.get_or_insert(groups.len());
                pages.extend(rows);
                continue;
            }
            if rows.is_empty() {
                continue;
            }
            groups.push((self.plugin_title(source), None, rows));
        }
        if !pages.is_empty() {
            let at = pages_at.unwrap_or(groups.len());
            groups.insert(at, ("pages".to_string(), None, pages));
        }
        groups
    }

    fn section_detail(&self, section: usize) -> Option<String> {
        self.level()
            .sections
            .get(section)
            .and_then(|section| section.description.clone())
            .filter(|detail| !detail.is_empty())
    }

    fn section_title(&self, section: usize) -> String {
        self.level()
            .sections
            .get(section)
            .map(|section| section.label.clone())
            .filter(|label| !label.is_empty())
            .unwrap_or_else(|| self.panel.heading.clone())
    }

    fn trail(&self, cx: &App) -> Vec<String> {
        let plugin = (self.sources.len() > 1 && !self.filtering())
            .then(|| self.plugin_title(self.materialized_source));
        let cards = if self.custom_page_shown() {
            if self.rail_source_level() {
                Vec::new()
            } else {
                self.custom_view()
                    .map(|custom| custom.breadcrumb_labels(cx))
                    .unwrap_or_default()
            }
        } else {
            let device = self
                .device_pane()
                .filter(|pane| pane.inside && self.device_list_shows())
                .and_then(|pane| pane.chosen())
                .map(|device| device.name.clone());
            device
                .into_iter()
                .chain(
                    self.stack
                        .iter()
                        .skip(1)
                        .filter_map(|level| match &level.header {
                            LevelHeader::Card(destination) | LevelHeader::Page(destination) => {
                                Some(destination.label().to_string())
                            }
                            LevelHeader::Root => None,
                        }),
                )
                .collect()
        };
        crumb_labels(&self.panel.heading, plugin, cards)
    }

    fn plugin_title(&self, source: usize) -> String {
        self.panel
            .sources
            .get(source)
            .map(|source| source.heading.clone())
            .unwrap_or_else(|| {
                self.sources
                    .get(source)
                    .map(|source| source.plugin_id.clone())
                    .unwrap_or_default()
            })
    }

    fn render_group_header(
        &self,
        title: &str,
        detail: Option<&str>,
        here: bool,
    ) -> SettingsGroupHeader {
        let header = SettingsGroupHeader::new(
            title.to_string(),
            detail.map(|detail| SharedString::from(detail.to_string())),
            self.kit,
        )
        .current(here);
        match list_card::list_card_activity(self.level(), &self.root().rows) {
            Some(label) => header.activity(label.to_string()),
            None => header,
        }
    }

    fn enter_hint(&self) -> Option<&'static str> {
        if let Some(state) = self.level().display_layout.as_ref() {
            return display_layout_card::enter_hint(self.level().selected, state);
        }
        if let Some(hint) = self.card_toggle_hint() {
            return Some(hint);
        }
        if let Some(hint) = card_enter_hint(self.level()) {
            return Some(hint);
        }
        if self.level().list_item.is_some() {
            return None;
        }
        let row = self.level_rows().get(self.level().selected)?;
        match &row.control {
            RowControl::Page | RowControl::Subpage { .. } | RowControl::PageToggle(_) => {
                Some("open")
            }
            RowControl::Toggle(_) => Some("flip"),
            RowControl::Action { .. } if row.variant.as_deref() == Some("toggle") => Some("flip"),
            RowControl::Action { .. } => Some(RUN_VERB),
            RowControl::Select { .. } | RowControl::MultiSelect { .. } => Some("choose"),
            RowControl::Color(_) => Some("pick"),
            RowControl::List { actions, .. } if actions.inline => {
                self.inline_enter_hint(self.level().selected)
            }
            RowControl::List { items, finder, .. } if !items.is_empty() || finder.is_some() => {
                Some("open")
            }
            RowControl::ObjectArray(_) => Some("edit"),
            RowControl::DisplayLayout(_) | RowControl::Placement(_) => Some("open"),
            RowControl::Number { .. } | RowControl::Text(_) | RowControl::TextList(_) => {
                Some("edit")
            }
            RowControl::Gamepad { .. } => Some("next"),
            RowControl::List { .. }
            | RowControl::Status { .. }
            | RowControl::QrCode { .. }
            | RowControl::Unsupported { .. } => None,
        }
    }

    fn render_hint_bar(&self, cx: &App) -> impl IntoElement {
        let bar = SettingsHintBar::new(self.kit);
        if self.pending_toggle.is_some() {
            return bar;
        }
        if self.custom_page_shown() && self.body_has_focus() {
            if let Some(hints) = self.custom_view().and_then(|custom| custom.hints(cx)) {
                let mut right = hints.right;
                if right.is_empty() {
                    right.push(SettingsHint::new(Key::ESC, "back"));
                }
                return bar.left(hints.left).right(right);
            }
            return bar
                .left(vec![SettingsHint::new(Key::UP_DOWN, "move")])
                .right(vec![SettingsHint::new(Key::ESC, "back")]);
        }
        if self.rail_has_key_focus() && !self.filter_open {
            return bar
                .left(vec![
                    SettingsHint::new(Key::ENTER, "open"),
                    SettingsHint::new(Key::UP_DOWN, "move"),
                    SettingsHint::new(Key::TYPE, "search every plugin"),
                    SettingsHint::new(FILTER_KEY, "filter"),
                ])
                .right(vec![SettingsHint::new(Key::ESC, "close")]);
        }
        if self.number_or_text_editing() {
            let mut left = vec![super::commit::words::confirm()];
            if self.selected_number_spec().is_some() {
                left.push(SettingsHint::new(Key::LEFT_RIGHT, "step"));
            }
            left.push(SettingsHint::new(Key::TYPE, "edit"));
            return bar.left(left).right(vec![super::commit::words::cancel()]);
        }
        if let Some(question) = self.level().question.as_ref().filter(|_| !self.filter_open) {
            let hints = question.hints();
            return bar.left(hints.left).right(hints.right);
        }
        if self.level().choose.is_some() && !self.filter_open {
            return bar
                .left(self.choose_hints())
                .right(vec![SettingsHint::new(Key::ESC, "back")]);
        }
        if (self.level().entries.is_some() || self.level().form.is_some()) && !self.filter_open {
            return self.card_hint_bar(bar);
        }
        if self.finder().is_some() {
            let mut left = Vec::new();
            if let Some(label) = self.finder_enter_hint() {
                left.push(SettingsHint::new(Key::ENTER, label));
            }
            left.push(SettingsHint::new(Key::UP_DOWN, "move"));
            left.push(SettingsHint::new(Key::TYPE, "filter"));
            if !self.filter_open {
                left.push(SettingsHint::new(FILTER_KEY, "filter"));
            }
            let escape = if self.filtering() { "clear" } else { "back" };
            return bar
                .left(left)
                .right(vec![SettingsHint::new(Key::ESC, escape)]);
        }
        if self.stack.len() > 1
            && self.level().live_card
            && self.placement_spot().is_some()
            && !self.filter_open
        {
            return bar
                .left(placement_card::placement_hints())
                .right(vec![SettingsHint::new(Key::ESC, "back")]);
        }
        if self.device_list_has_focus() && !self.filter_open {
            let left = vec![
                SettingsHint::new(Key::RIGHT, "its settings"),
                SettingsHint::new(Key::UP_DOWN, "devices"),
                SettingsHint::new(Key::TYPE, "search every plugin"),
            ];
            let right = vec![SettingsHint::new(Key::ESC, "close")];
            return bar.left(left).right(right);
        }
        let mut left = Vec::new();
        if let Some(state) = self.level().display_layout.as_ref() {
            left.extend(display_layout_card::busy_hint(
                self.display_settle.phase(),
                state.writing(),
            ));
        }
        if let Some(label) = self.enter_hint() {
            left.push(SettingsHint::new(Key::ENTER, label));
        }
        if self.switch_hint() {
            left.push(SettingsHint::new(Key::LEFT, "off"));
            left.push(SettingsHint::new(Key::RIGHT, "on"));
        }
        let mut moves = true;
        if let Some(state) = self.level().display_layout.as_ref() {
            let selected = self.level().selected;
            left.extend(display_layout_card::arrow_hints(selected, state.editing()));
            moves = display_layout_card::moves_selection(selected, state.editing());
        }
        if self.level().list_card && self.card_list_has_slider() {
            left.push(SettingsHint::new(Key::LEFT_RIGHT, "adjust"));
        }
        if moves {
            left.push(SettingsHint::new(Key::UP_DOWN, "move"));
        }
        if self.filter_open {
            left.push(SettingsHint::new(Key::TYPE, "filter"));
        } else if self.level().active_control.is_none() {
            left.push(SettingsHint::new(FILTER_KEY, "filter"));
        }
        let mut right = Vec::new();
        if self.inside_a_device() {
            left.push(SettingsHint::new(Key::LEFT, "devices"));
        } else if self.filter_open {
            right.push(SettingsHint::new(Key::ESC, "clear"));
        } else if self.filtering() {
            left.push(SettingsHint::new(Key::ESC, "back to plugins"));
        } else if self.stack.len() == 1 {
            left.push(SettingsHint::new(Key::TYPE, "search every plugin"));
            right.push(SettingsHint::new(Key::ESC, "close"));
        } else if self.level().display_layout.is_some()
            && self.display_settle.has_something_to_put_back()
        {
            right.push(super::commit::words::put_back());
        } else {
            right.push(SettingsHint::new(Key::ESC, "back"));
        }
        bar.left(left).right(right)
    }

    fn number_or_text_editing(&self) -> bool {
        !self.filter_open && matches!(self.level().active_control, Some(ActiveControl::Edit(..)))
    }

    fn render_failure_bar(&self, message: String) -> impl IntoElement {
        SettingsFeedback::new(message, true)
    }

    fn resize_canvas(&mut self) -> impl IntoElement {
        let dismisser = self.dismisser.clone();
        let target = self.window_height();
        let page_min = page_min_size(self.min_size, self.device_list_shows(), self.width_room);
        #[cfg(debug_assertions)]
        let built = std::time::Instant::now();
        #[cfg(debug_assertions)]
        let body_bounds = Rc::clone(&self.body_bounds);
        #[cfg(debug_assertions)]
        let page_scroll = self
            .stack
            .last()
            .map(|level| level.body_scroll.handle().clone());
        canvas(
            |_, _, _| (),
            move |_bounds, _, window, cx| {
                #[cfg(debug_assertions)]
                qol_runtime::probe!(
                    "SETTINGS_FRAME",
                    "phase=painted elapsed_us={} viewport_h={:?} target_h={} body={:?} page={:?}",
                    built.elapsed().as_micros(),
                    window.viewport_size().height,
                    target,
                    body_bounds.get(),
                    page_scroll.as_ref().map(ScrollHandle::bounds)
                );
                let maximized = window.is_maximized() || window.is_fullscreen();
                let viewport = window.viewport_size();
                let width = dismisser.window_size().width.max(page_min.width);
                if dismisser.min_size().is_some_and(|min| min != page_min) {
                    dismisser.set_min_size(page_min);
                    if !maximized && viewport.width < page_min.width {
                        let next = size(page_min.width, viewport.height);
                        let handle = window.window_handle();
                        let dismisser = dismisser.clone();
                        cx.defer(move |cx| {
                            let _ = handle.update(cx, |_, window, _| {
                                dismisser.resize_window(next, window);
                            });
                        });
                    }
                }
                let current = viewport.height.to_f64() as f32;
                if !refits_to_page(dismisser.user_sized(), maximized, target, current) {
                    return;
                }
                let next = size(width, px(target));
                let handle = window.window_handle();
                cx.defer(move |cx| {
                    let _ = handle.update(cx, |_, window, _| {
                        dismisser.resize_window(next, window);
                    });
                });
            },
        )
        .absolute()
        .inset_0()
    }
}

fn pointer_keys(filter_open: bool, editing: bool) -> (PanelFocus, bool) {
    (PanelFocus::Body, filter_open && !editing)
}

type SliderDispatch = Box<
    dyn FnOnce(
        &mut SettingsPanelView,
        usize,
        String,
        &mut Context<SettingsPanelView>,
    ) -> Option<Task<()>>,
>;

fn schedule_slider_generation(
    generations: &mut std::collections::HashMap<(usize, String), u64>,
    key: &(usize, String),
) -> u64 {
    let generation = generations.entry(key.clone()).or_insert(0);
    *generation = generation.wrapping_add(1);
    *generation
}

fn slider_generation_current(
    generations: &std::collections::HashMap<(usize, String), u64>,
    key: &(usize, String),
    generation: u64,
) -> bool {
    generations.get(key).copied() == Some(generation)
}

fn release_slider_dispatch(
    pending: &mut std::collections::HashSet<(usize, String)>,
    holds: &mut std::collections::HashMap<(usize, String), SliderHold>,
    key: &(usize, String),
) -> bool {
    let released = pending.remove(key);
    holds.remove(key);
    released
}

fn slider_protected(
    drag: Option<&(usize, String)>,
    pending: &std::collections::HashSet<(usize, String)>,
    holds: &std::collections::HashMap<(usize, String), SliderHold>,
    index: usize,
    id: &str,
    now: std::time::Instant,
) -> bool {
    if drag.is_some_and(|(drag_index, drag_id)| *drag_index == index && drag_id == id) {
        return true;
    }
    if pending.contains(&(index, id.to_string())) {
        return true;
    }
    holds
        .get(&(index, id.to_string()))
        .is_some_and(|hold| hold.until > now)
}

#[derive(Debug, PartialEq)]
enum LiveNumberDispatch {
    Fire { action: String, value: f64 },
    Release,
}

fn live_number_dispatch_plan(rows: &[Row], row: usize) -> LiveNumberDispatch {
    let Some(RowControl::Number { value, .. }) = rows.get(row).map(|row| &row.control) else {
        return LiveNumberDispatch::Release;
    };
    match row_action(rows, row) {
        Some(action) => LiveNumberDispatch::Fire {
            action,
            value: *value,
        },
        None => LiveNumberDispatch::Release,
    }
}

#[derive(Debug, PartialEq)]
enum NumberDragEffect {
    Preview,
    Apply,
}

fn number_drag_effect(rows: &[Row], row: usize) -> NumberDragEffect {
    let compact = rows
        .get(row)
        .is_some_and(|row| row.variant.as_deref() == Some("slider"));
    if compact {
        return NumberDragEffect::Preview;
    }
    NumberDragEffect::Apply
}

#[derive(Debug, PartialEq)]
enum NumberFinishPlan {
    Live,
    DispatchLive,
    Persist { action: Option<String> },
}

fn number_finish_plan(rows: &[Row], row: usize) -> NumberFinishPlan {
    match rows.get(row).map(|row| &row.control) {
        Some(RowControl::Number { live: Some(_), .. })
            if number_drag_effect(rows, row) == NumberDragEffect::Preview =>
        {
            NumberFinishPlan::DispatchLive
        }
        Some(RowControl::Number { live: Some(_), .. }) => NumberFinishPlan::Live,
        Some(RowControl::Number { .. }) => NumberFinishPlan::Persist {
            action: row_action(rows, row),
        },
        _ => NumberFinishPlan::Live,
    }
}

fn panel_slider_drag(panel: &mut SettingsPanelView) -> &mut Option<(usize, String)> {
    &mut panel.slider_drag
}

fn panel_number_slider(panel: &mut SettingsPanelView) -> &mut NumberSlider<(usize, String)> {
    &mut panel.number_slider
}

fn number_input(value: f64) -> serde_json::Value {
    serde_json::json!({ "value": super::rows::number_json(value) })
}

fn parsed_color(text: &str) -> Option<u32> {
    let hex = text.trim();
    let hex = hex.strip_prefix('#').unwrap_or(hex);
    if hex.len() != 6 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(hex, 16).ok()
}

fn color_display(value: &str) -> String {
    if value.starts_with('#') || value.eq_ignore_ascii_case(qol_theme::THEME_COLOR_SENTINEL) {
        value.to_string()
    } else {
        format!("#{value}")
    }
}

fn text_or_placeholder(value: &str, placeholder: Option<&str>) -> String {
    if !value.is_empty() {
        return value.to_string();
    }
    placeholder.unwrap_or("Empty").to_string()
}

fn number_unit(row: &Row) -> Option<SharedString> {
    if let RowControl::Number {
        unit: Some(unit), ..
    } = &row.control
    {
        return Some(SharedString::from(unit.clone()));
    }
    field_id_unit(&row.id).map(SharedString::from)
}

fn field_id_unit(field_id: &str) -> Option<&'static str> {
    if field_id.ends_with("_percent") {
        return Some("%");
    }
    if field_id.ends_with("_px") || field_id.ends_with("_pixels") {
        return Some("px");
    }
    if field_id.ends_with("_ms") {
        return Some("ms");
    }
    if field_id.ends_with("_seconds") {
        return Some("s");
    }
    None
}

fn binary_state_label(active: bool) -> &'static str {
    if active {
        "On"
    } else {
        "Off"
    }
}

fn action_value_label(
    active: bool,
    pending: bool,
    failed: bool,
    has_runtime_state: bool,
    has_active_action: bool,
    state_labels: &std::collections::BTreeMap<String, String>,
) -> String {
    if pending {
        return "Working".into();
    }
    if failed {
        return "failed".into();
    }
    if !has_runtime_state {
        return "Run".into();
    }
    if let Some(label) = state_labels.get(if active { "true" } else { "false" }) {
        return label.clone();
    }
    if active && has_active_action {
        return "Stop".into();
    }
    if active {
        return "Active".into();
    }
    "Run".into()
}

fn binary_state_tone(active: bool) -> SettingsValueTone {
    if active {
        SettingsValueTone::Success
    } else {
        SettingsValueTone::Danger
    }
}

fn item_count_label(count: usize) -> String {
    match count {
        0 => "none".to_string(),
        1 => "1 item".to_string(),
        _ => format!("{count} items"),
    }
}

fn complete_action(stack: &mut [Level], source: usize, id: &str, failure: Option<String>) {
    let Some(root) = stack.first_mut() else {
        return;
    };
    let Some(RowControl::Action { pending, error, .. }) = root
        .rows
        .iter_mut()
        .find(|row| row.source == source && row.id == id)
        .map(|row| &mut row.control)
    else {
        return;
    };
    *pending = false;
    *error = failure;
}

fn action_dispatch_plan<'a>(
    control: &'a RowControl,
    query_state: &RowQueryState,
) -> Option<&'a str> {
    let RowControl::Action {
        action,
        active_action,
        active_query,
        active,
        pending,
        ..
    } = control
    else {
        return None;
    };
    if *pending || (active_query.is_some() && !matches!(query_state, RowQueryState::Ready)) {
        return None;
    }
    Some(if *active {
        active_action.as_deref().unwrap_or(action)
    } else {
        action
    })
}

/// The last result applied per query, scoped to one source: query names are
/// only unique within a source, so results from another source start fresh.
#[derive(Default)]
struct AppliedQueryPayloads {
    source: Option<usize>,
    payloads: std::collections::HashMap<String, QueryResult>,
}

impl AppliedQueryPayloads {
    fn seeded(source: usize, answers: Vec<(String, QueryResult)>) -> Self {
        Self {
            source: Some(source),
            payloads: answers.into_iter().collect(),
        }
    }

    fn answered_absent(&self, source: usize, query: &str, path: Option<&str>) -> bool {
        self.source == Some(source)
            && matches!(self.payloads.get(query), Some(Ok(value)) if answers_absent(value, path))
    }

    fn absent_reason(&self, source: usize, query: &str, path: Option<&str>) -> Option<&str> {
        if self.source != Some(source) {
            return None;
        }
        match self.payloads.get(query) {
            Some(Ok(value)) => absent_reason(value, path),
            _ => None,
        }
    }

    fn changes(&self, source: usize, query: &str, result: &QueryResult) -> bool {
        self.source != Some(source) || self.payloads.get(query) != Some(result)
    }

    fn record(&mut self, source: usize, query: &str, result: &QueryResult) -> RowQueryState {
        if self.source != Some(source) {
            self.payloads.clear();
            self.source = Some(source);
        }
        self.payloads.insert(query.to_string(), result.clone());
        match result {
            Ok(_) => RowQueryState::Ready,
            Err(message) => RowQueryState::Unavailable(message.clone()),
        }
    }
}

fn action_refresh_payload(
    result: &Result<Option<serde_json::Value>, String>,
    active_value_from: Option<&str>,
) -> Option<serde_json::Value> {
    result
        .as_ref()
        .ok()
        .and_then(Option::as_ref)
        .filter(|value| query_flag_value(value, active_value_from).is_some())
        .cloned()
}

fn action_shows_spinner(row: &Row) -> bool {
    match &row.control {
        RowControl::Action {
            pending: true,
            error: None,
            ..
        } => true,
        RowControl::Action {
            active: true,
            error: None,
            ..
        } => row.variant.as_deref() != Some("toggle"),
        _ => false,
    }
}

pub(super) fn row_height(row: &Row, show_section_headers: bool) -> f32 {
    let header = if show_section_headers && row.section_label.is_some() {
        super::PANEL_SECTION_HEADER_HEIGHT
    } else {
        0.0
    };
    row_body_height(row, false) + header
}

fn list_fit_updates(
    rows: &[Row],
    sections: &[RowSection],
    selected_source: usize,
    height_cap: f32,
) -> Vec<(usize, usize)> {
    let show_section_headers = false;
    let budget = height_cap - super::chrome_height(&[]);
    let mut updates = Vec::new();
    for section in sections {
        if section.source != selected_source {
            continue;
        }
        let visible = section
            .rows
            .iter()
            .copied()
            .filter(|index| super::rows::row_is_visible(rows, *index))
            .collect::<Vec<_>>();
        let mut fixed = visible.len().saturating_sub(1) as f32 * super::PANEL_COLUMN_GAP;
        let mut lists: Vec<usize> = Vec::new();
        for index in &visible {
            let row = &rows[*index];
            let header = if show_section_headers && row.section_label.is_some() {
                super::PANEL_SECTION_HEADER_HEIGHT
            } else {
                0.0
            };
            if matches!(row.control, RowControl::List { .. }) && !is_inline_list(&row.control) {
                fixed += header + super::PANEL_LIST_PADDING_Y + list_header_height(row);
                lists.push(*index);
            } else {
                fixed += row_height(row, show_section_headers);
            }
        }
        if lists.is_empty() {
            continue;
        }
        let per_list = ((budget - fixed) / lists.len() as f32).max(0.0);
        let fit = (per_list / (super::PANEL_LIST_ITEM_HEIGHT + super::PANEL_LIST_GAP)) as usize;
        let visible_items = fit.clamp(LIST_FIT_MIN_VISIBLE, super::rows::LIST_MAX_VISIBLE);
        for index in lists {
            if let RowControl::List { list, .. } = &rows[index].control {
                if list.max_visible != visible_items {
                    updates.push((index, visible_items));
                }
            }
        }
    }
    updates
}

fn page_min_size(base: Size<Pixels>, device_list_shows: bool, width_room: f32) -> Size<Pixels> {
    if !device_list_shows {
        return base;
    }
    let widened = (base.width + px(super::components::DEVICE_LIST_WIDTH)).min(px(width_room));
    size(widened.max(base.width), base.height)
}

fn refits_to_page(user_sized: bool, maximized: bool, target: f32, current: f32) -> bool {
    !user_sized && !maximized && (target - current).abs() > 1.0
}

fn source_window_height_for(
    rows: &[Row],
    sections: &[RowSection],
    source: usize,
    height_cap: f32,
) -> f32 {
    let sections = sections
        .iter()
        .filter(|section| section.source == source && section.page.is_none())
        .cloned()
        .collect::<Vec<_>>();
    super::panel_height(rows, &sections).clamp(
        super::chrome_height(&sections) + super::PANEL_ROW_HEIGHT,
        height_cap,
    )
}

pub(super) fn row_body_height(row: &Row, expanded: bool) -> f32 {
    if !expanded {
        return super::PANEL_ROW_HEIGHT;
    }
    if matches!(row.control, RowControl::Gamepad { .. }) {
        return super::PANEL_GAMEPAD_HEIGHT;
    }
    if matches!(row.control, RowControl::QrCode { .. }) {
        return super::PANEL_LIST_PADDING_Y
            + list_header_height(row)
            + super::PANEL_QR_CODE_HEIGHT
            + super::PANEL_QR_URL_HEIGHT
            + 2.0 * super::PANEL_LIST_GAP;
    }
    super::PANEL_ROW_HEIGHT
}

#[cfg(test)]
fn body_child_offset(
    sections: &[impl AsRef<[usize]>],
    headers: &[bool],
    row: usize,
) -> Option<usize> {
    body_child_offset_with(sections, headers, row, &|_| 1)
}

fn body_child_offset_with(
    sections: &[impl AsRef<[usize]>],
    headers: &[bool],
    row: usize,
    weight: &dyn Fn(usize) -> usize,
) -> Option<usize> {
    let mut child = 0;
    for (section_index, section) in sections.iter().enumerate() {
        let visible = section.as_ref();
        if visible.is_empty() {
            continue;
        }
        if headers.get(section_index).copied().unwrap_or(true) {
            child += 1;
        }
        match visible.iter().position(|index| *index == row) {
            Some(position) => {
                return Some(
                    child
                        + visible[..position]
                            .iter()
                            .map(|i| weight(*i))
                            .sum::<usize>(),
                )
            }
            None => child += visible.iter().map(|i| weight(*i)).sum::<usize>(),
        }
    }
    None
}

#[cfg(test)]
fn body_header_child_offset(
    sections: &[impl AsRef<[usize]>],
    headers: &[bool],
    row: usize,
) -> Option<usize> {
    body_header_child_offset_with(sections, headers, row, &|_| 1)
}

fn body_header_child_offset_with(
    sections: &[impl AsRef<[usize]>],
    headers: &[bool],
    row: usize,
    weight: &dyn Fn(usize) -> usize,
) -> Option<usize> {
    let mut child = 0;
    for (section_index, section) in sections.iter().enumerate() {
        let visible = section.as_ref();
        if visible.is_empty() {
            continue;
        }
        let header = headers.get(section_index).copied().unwrap_or(true);
        let head = child;
        if header {
            child += 1;
        }
        match visible.iter().position(|index| *index == row) {
            Some(0) if header => return Some(head),
            Some(_) => return None,
            None => child += visible.iter().map(|i| weight(*i)).sum::<usize>(),
        }
    }
    None
}

fn initial_card_selection(count: usize) -> usize {
    if count == 0 {
        0
    } else {
        1
    }
}

fn live_card_level(
    label: &str,
    description: Option<String>,
    config_key: &str,
    source: usize,
    control: RowControl,
    origin_row: usize,
    destination: SettingsDestination,
) -> Level {
    let row = Row {
        id: "live_card_body".into(),
        section_id: None,
        section_label: None,
        label: label.to_string(),
        description,
        placeholder: None,
        variant: None,
        config_key: config_key.to_string(),
        default: qol_config::contract::FieldDefault::String(String::new()),
        stream: None,
        action: None,
        visibility: None,
        source,
        control,
    };
    let section = RowSection {
        label: label.to_string(),
        description: None,
        rows: vec![0],
        source,
        device_kind: None,
        page: None,
    };
    Level {
        rows: vec![row],
        sections: vec![section],
        selected: 0,
        active_section: None,
        selected_section: 0,
        body_scroll: crate::scroll_list::SelectionScroll::new(),
        active_control: None,
        row_bounds: vec![Rc::new(Cell::new(None))],
        header: LevelHeader::Card(destination),
        origin_row: Some(origin_row),
        object_array: None,
        display_layout: None,
        list_card: false,
        live_card: true,
        choose: None,
        entries: None,
        form: None,
        question: None,
        list_item: None,
    }
}

fn live_card_sync(root_rows: &mut [Row], level: &mut Level) {
    let Some(origin_row) = level.origin_row else {
        return;
    };
    let Some(parent) = root_rows.get(origin_row) else {
        return;
    };
    let Some(row) = level.rows.first_mut() else {
        return;
    };
    match (&parent.control, &mut row.control) {
        (
            RowControl::Gamepad { query, monitor },
            RowControl::Gamepad {
                query: row_query,
                monitor: row_monitor,
            },
        ) => {
            *row_query = query.clone();
            *row_monitor = monitor.clone();
        }
        (
            RowControl::QrCode {
                query,
                value_from,
                url,
                modules,
                error,
            },
            RowControl::QrCode {
                query: row_query,
                value_from: row_value_from,
                url: row_url,
                modules: row_modules,
                error: row_error,
            },
        ) => {
            *row_query = query.clone();
            *row_value_from = value_from.clone();
            *row_url = url.clone();
            *row_modules = modules.clone();
            *row_error = error.clone();
        }
        _ => {}
    }
}

fn live_card_sync_back(root_rows: &mut [Row], level: &Level) {
    let Some(origin_row) = level.origin_row else {
        return;
    };
    let Some(parent) = root_rows.get_mut(origin_row) else {
        return;
    };
    let Some(row) = level.rows.first() else {
        return;
    };
    match (&mut parent.control, &row.control) {
        (
            RowControl::Gamepad {
                monitor: root_monitor,
                ..
            },
            RowControl::Gamepad {
                monitor: card_monitor,
                ..
            },
        ) => *root_monitor = card_monitor.clone(),
        (RowControl::Placement(root_spot), RowControl::Placement(card_spot)) => {
            *root_spot = *card_spot;
        }
        _ => {}
    }
}

fn card_enter_hint(level: &Level) -> Option<&'static str> {
    if level.choose.is_some() {
        return Some("choose");
    }
    if let Some(state) = level.display_layout.as_ref() {
        return display_layout_card::enter_hint(level.selected, state);
    }
    if level.list_card {
        return Some("open");
    }
    if level.list_item.is_some() {
        let selected = level.rows.get(level.selected);
        let on_input = matches!(
            selected.map(|row| &row.control),
            Some(RowControl::Gamepad { .. })
        );
        if selected.is_some_and(|row| row.variant.as_deref() == Some(ITEM_ROW_MEMBER)) {
            return Some("flip");
        }
        if let Some(row) = selected.filter(|row| item_control_index(row).is_some()) {
            return Some(match row.control {
                RowControl::Toggle(_) => "flip",
                RowControl::Color(_) => "pick",
                _ => "edit",
            });
        }
        return (!on_input).then_some("run");
    }
    None
}

fn row_matches(row: &Row, needle: &str) -> bool {
    if is_inline_list(&row.control) {
        return inline_row_matches(&row.control, needle);
    }
    row.id == list_card::FINDER_LEAD_ROW
        || row.label.to_lowercase().contains(needle)
        || row
            .description
            .as_deref()
            .is_some_and(|text| text.to_lowercase().contains(needle))
}

fn filtered_selection(
    visible: &[usize],
    selected: usize,
    filtering: bool,
    first_item: usize,
) -> usize {
    if !filtering {
        return clamp_selected(visible, selected);
    }
    visible
        .iter()
        .copied()
        .find(|row| *row >= first_item)
        .or_else(|| visible.first().copied())
        .unwrap_or(selected)
}

/// Enter closes the filter and falls through to activate the highlighted row in the same press;
/// tab only closes it.
fn filter_close_activates(key: &str) -> bool {
    matches!(key, "enter" | "return")
}

fn bare_filter_seed(key: &str, key_char: Option<&str>) -> Option<String> {
    if matches!(
        key,
        "space"
            | "enter"
            | "return"
            | "escape"
            | "tab"
            | "backspace"
            | "up"
            | "down"
            | "left"
            | "right"
    ) {
        return None;
    }
    key_char
        .filter(|text| text.chars().count() == 1 && !text.chars().any(char::is_control))
        .map(str::to_string)
}

pub(super) fn rail_open(sources: usize, filtering: bool) -> bool {
    sources > 1 && !filtering
}

/// A search lists hits from every page, so it covers a custom page and keeps
/// keys on the search field: typing on the rail while a core tool page is
/// highlighted must not land in that page with the search still open.
fn custom_page_shown(custom_source: bool, filter_open: bool, filtering: bool) -> bool {
    custom_source && !filter_open && !filtering
}

fn rail_child_index(source: usize, breaks: &[usize]) -> usize {
    1 + source + breaks.iter().filter(|at| **at <= source).count()
}

fn rail_group_breaks(groups: &[PanelSourceGroup]) -> Vec<usize> {
    groups
        .windows(2)
        .enumerate()
        .filter_map(|(index, pair)| (pair[0] != pair[1]).then_some(index + 1))
        .collect()
}

fn is_page_row(rows: &[Row], index: usize) -> bool {
    matches!(rows[index].control, RowControl::Page)
}

fn filtered_visible_rows(
    rows: &[Row],
    sections: &[RowSection],
    source_count: usize,
    needle: Option<&str>,
    selected_source: usize,
) -> Vec<usize> {
    let filtering = needle.is_some();
    let mut out = Vec::new();
    for source in 0..source_count {
        if !filtering && source != selected_source {
            continue;
        }
        for section in sections.iter().filter(|section| section.source == source) {
            let visible = section
                .rows
                .iter()
                .copied()
                .filter(|index| super::rows::row_is_visible(rows, *index));
            match needle {
                Some(needle) => {
                    out.extend(visible.filter(|index| row_matches(&rows[*index], needle)));
                }
                None => out.extend(visible.filter(|index| !is_page_row(rows, *index))),
            }
        }
    }
    out
}

/// Whether enter on this row goes one level deeper, so the row ends in the
/// open part.
fn row_opens(control: &RowControl) -> bool {
    matches!(control, RowControl::Page) || opens_a_page(control) || opens_a_card(control)
}

fn opens_a_page(control: &RowControl) -> bool {
    matches!(
        control,
        RowControl::Subpage { .. } | RowControl::PageToggle(_)
    )
}

fn flip_stored(control: &mut RowControl, turn_on: Option<bool>) -> bool {
    let (RowControl::Toggle(value) | RowControl::PageToggle(value)) = control else {
        return false;
    };
    let target = turn_on.unwrap_or(!*value);
    if target == *value {
        return false;
    }
    *value = target;
    true
}

fn opens_a_card(control: &RowControl) -> bool {
    match control {
        RowControl::List { items, finder, .. } => !items.is_empty() || finder.is_some(),
        RowControl::Select { .. }
        | RowControl::MultiSelect { .. }
        | RowControl::ObjectArray(_)
        | RowControl::DisplayLayout(_)
        | RowControl::Gamepad { .. }
        | RowControl::QrCode { .. }
        | RowControl::Placement(_)
        | RowControl::TextList(_) => true,
        RowControl::Page
        | RowControl::Subpage { .. }
        | RowControl::Toggle(_)
        | RowControl::PageToggle(_)
        | RowControl::Number { .. }
        | RowControl::Text(_)
        | RowControl::Color(_)
        | RowControl::Action { .. }
        | RowControl::Status { .. }
        | RowControl::Unsupported { .. } => false,
    }
}

fn clamp_selected(visible: &[usize], selected: usize) -> usize {
    if visible.contains(&selected) {
        selected
    } else {
        visible.first().copied().unwrap_or(selected)
    }
}

fn push_level(stack: &mut Vec<Level>, child: Level) {
    stack.push(child);
}

fn pop_level(stack: &mut Vec<Level>) -> Option<Level> {
    if stack.len() == 1 {
        return None;
    }
    stack.pop()
}

fn focus_enters_the_body(plugin_id: &str) -> bool {
    plugin_id != qol_conventions::CORE_PANEL_ID
}

fn crumb_level(index: usize, first_card: usize) -> usize {
    (index + 1).saturating_sub(first_card)
}

fn crumb_labels(heading: &str, plugin: Option<String>, parents: Vec<String>) -> Vec<String> {
    let mut labels = vec![heading.to_string()];
    labels.extend(plugin.filter(|title| title != heading));
    labels.extend(parents);
    labels
}

fn plural(count: usize, noun: &str) -> String {
    if count == 1 {
        noun.to_string()
    } else {
        format!("{noun}s")
    }
}

fn header_is_redundant(title: &str, labels: &[&str]) -> bool {
    if labels.len() != 1 {
        return false;
    }
    title.trim().to_lowercase() == labels[0].trim().to_lowercase()
}

const VALUE_CELL_MAX_FRACTION: f32 = 0.5;

const RUN_VERB: &str = "run";

fn value_cell_width(control: &RowControl) -> f32 {
    match control {
        RowControl::Page => 0.0,
        RowControl::Subpage { .. } | RowControl::PageToggle(_) => 130.0,
        RowControl::Toggle(_) => 92.0,
        RowControl::Number { .. } => 33.0,
        RowControl::Color(_) => 76.0,
        RowControl::Select { .. } | RowControl::MultiSelect { .. } => 96.0,
        RowControl::Text(_) => 120.0,
        RowControl::TextList(_) => 160.0,
        RowControl::Action { .. } => 90.0,
        RowControl::Status { .. } => 130.0,
        RowControl::ObjectArray(_) => 60.0,
        RowControl::DisplayLayout(_) | RowControl::Placement(_) => 120.0,
        RowControl::List { .. } => 120.0,
        RowControl::QrCode { .. } => 260.0,
        RowControl::Unsupported { .. } => 200.0,
        RowControl::Gamepad { .. } => 200.0,
    }
}

fn list_header_height(row: &Row) -> f32 {
    super::PANEL_LIST_HEADER_HEIGHT
        + if row.description.is_some() {
            super::PANEL_LIST_DESCRIPTION_HEIGHT
        } else {
            0.0
        }
}

#[cfg(test)]
mod tests {
    use super::{
        absent_when_null, action_dispatch_plan, action_refresh_payload, action_shows_spinner,
        action_value_label, adjacent_visible_row, apply_runtime_query, binary_state_label,
        clamp_selected, closes_window, color_display, complete_action, crumb_labels, crumb_level,
        due_query_indices, escape_step, field_id_unit, flip_stored, focus_level, format_number,
        header_is_redundant, horizontal_step_direction, intent, list_fit_updates, live_card_level,
        live_card_sync, live_card_sync_back, live_number_dispatch_plan, number_drag_effect,
        number_finish_plan, number_unit, opens_a_card, opens_a_page, page_min_size, parsed_color,
        parsed_number, pending_edit_on_scrub, pointer_keys, pop_level, push_level, query_is_due,
        rail_child_index, rail_group_breaks, refits_to_page, release_slider_dispatch,
        row_body_height, row_description, row_opens, schedule_slider_generation, slider_fraction,
        slider_generation_current, slider_protected, source_window_height_for, text_or_placeholder,
        transition_in_flight, transition_policy, AppliedQueryPayloads, EscapeStep, HeightCache,
        Intent, Level, LevelHeader, LiveNumberDispatch, NumberDragEffect, NumberFinishPlan,
        NumberRelease, NumberSpec, ObjectArrayState, PendingEdit, Row, RowControl, RowSection,
        SettingsDestination, TransitionAction, TransitionTracker,
    };
    use crate::gamepad::GamepadMonitor;
    use crate::phantom_nav::{NavAxis, PhantomNavGuard};
    use crate::scroll_list::ScrollList;
    use crate::settings_panel::components::{NumberCue, SLIDER_WIDTH};
    use crate::settings_panel::number_slider::edit::{edit_display, erase_typed, type_number};
    use crate::settings_panel::number_slider::numbers::{
        coarse_drag, next_settle, number_cue, number_limit, number_preview, number_release,
        pressed_slider, stepped_number, widest_number, NumberSettle, SliderPress, SCRUB_SLOP,
    };
    use crate::settings_panel::object_array_row::{Entry, Item};
    use crate::settings_panel::rows::{
        retire_number_holds, rows_from_resolved, visible_row_indices, LiveQuery, RowQueryState,
        SliderHold,
    };
    use crate::settings_panel::PanelSourceGroup;
    use crate::text_edit::{Span, TextField};
    use qol_config::contract::NumberConstraints;

    #[test]
    fn only_a_bare_cmd_w_closes_the_window() {
        let cases = [
            ("cmd-w", true),
            ("w", false),
            ("cmd-shift-w", false),
            ("cmd-alt-w", false),
            ("ctrl-w", false),
            ("cmd-q", false),
        ];
        for (source, closes) in cases {
            let keystroke = gpui::Keystroke::parse(source).unwrap();
            assert_eq!(closes_window(&keystroke), closes, "{source}");
        }
    }

    #[test]
    fn rail_separator_only_marks_the_core_to_plugin_boundary() {
        assert_eq!(
            rail_group_breaks(&[
                PanelSourceGroup::Core,
                PanelSourceGroup::Core,
                PanelSourceGroup::Core,
                PanelSourceGroup::Plugin,
                PanelSourceGroup::Plugin,
            ]),
            vec![3]
        );
        assert!(rail_group_breaks(&[PanelSourceGroup::Core]).is_empty());
    }

    #[test]
    fn rail_child_index_counts_the_captions_above_a_source() {
        let breaks = [3];
        assert_eq!(rail_child_index(0, &breaks), 1);
        assert_eq!(rail_child_index(2, &breaks), 3);
        assert_eq!(rail_child_index(3, &breaks), 5);
        assert_eq!(rail_child_index(4, &breaks), 6);
        assert_eq!(rail_child_index(0, &[]), 1);
    }

    pub(super) fn rows(headers: &[bool]) -> Vec<Row> {
        headers
            .iter()
            .map(|header| Row {
                id: "field".into(),
                section_id: header.then(|| "section".to_string()),
                section_label: header.then(|| "Section".to_string()),
                label: "Label".into(),
                description: None,
                placeholder: None,
                variant: None,
                config_key: "key".into(),
                default: qol_config::contract::FieldDefault::String(String::new()),
                stream: None,
                action: None,
                visibility: None,
                source: 0,
                control: RowControl::Toggle(false),
            })
            .collect()
    }

    #[test]
    fn long_descriptions_stay_inside_the_fixed_row_height() {
        let icon = Row {
            id: "icon".into(),
            section_id: None,
            section_label: None,
            label: "Icon".into(),
            description: Some("Where the app icon appears over each window preview.".into()),
            placeholder: None,
            variant: None,
            config_key: "display.icon_position".into(),
            default: qol_config::contract::FieldDefault::String(String::new()),
            stream: None,
            action: None,
            visibility: None,
            source: 0,
            control: RowControl::Select {
                options: vec![],
                index: 0,
                dynamic: None,
                live: None,
            },
        };
        let card = Row {
            id: "card".into(),
            section_id: None,
            section_label: None,
            label: "Card".into(),
            description: Some("How big window cards and previews are. Higher is larger.".into()),
            placeholder: None,
            variant: None,
            config_key: "display.card_scale".into(),
            default: qol_config::contract::FieldDefault::Number(1.5),
            stream: None,
            action: None,
            visibility: None,
            source: 0,
            control: RowControl::Number {
                value: 1.5,
                min: None,
                max: None,
                step: None,
                live: None,
                level: None,
                unit: None,
            },
        };
        let dynamic = Row {
            id: "dynamic".into(),
            section_id: None,
            section_label: None,
            label: "Dynamic".into(),
            description: Some(
                "Grow window cards to fill free space when few windows are open; shrink to fit when many are."
                    .into(),
            ),
            placeholder: None,
            variant: None,
            config_key: "display.dynamic_card_scale".into(),
            default: qol_config::contract::FieldDefault::Boolean(false),
            stream: None,
            action: None,
            visibility: None,
            source: 0,
            control: RowControl::Toggle(false),
        };
        assert_eq!(
            row_body_height(&icon, false),
            super::super::PANEL_ROW_HEIGHT
        );
        assert_eq!(
            row_body_height(&card, false),
            super::super::PANEL_ROW_HEIGHT
        );
        assert_eq!(
            row_body_height(&dynamic, false),
            super::super::PANEL_ROW_HEIGHT
        );
    }

    #[test]
    fn color_display_normalizes_the_hash_prefix_like_the_web_save() {
        let cases = [
            ("ff0000", "#ff0000"),
            ("#202322", "#202322"),
            ("#FFFFFF", "#FFFFFF"),
            ("theme", "theme"),
        ];
        for (value, expected) in cases {
            assert_eq!(color_display(value), expected, "value: {value}");
        }
    }

    #[test]
    fn the_number_box_is_sized_for_the_widest_value_the_field_allows() {
        let number = |value, min, max, step| NumberSpec {
            value,
            min,
            max,
            step,
        };
        let cases = [
            (
                "percent",
                number(44.0, Some(0.0), Some(100.0), Some(1.0)),
                "44",
                "000",
            ),
            (
                "single digit now",
                number(5.0, Some(0.0), Some(100.0), None),
                "5",
                "000",
            ),
            (
                "brightness",
                number(128.0, Some(0.0), Some(255.0), Some(1.0)),
                "128",
                "000",
            ),
            (
                "fractional step",
                number(1.5, Some(0.5), Some(4.0), Some(0.25)),
                "1.5",
                "0.00",
            ),
            (
                "negative bound",
                number(0.0, Some(-12.0), Some(6.0), Some(1.0)),
                "0",
                "-00",
            ),
            (
                "shorter negative",
                number(-45.0, Some(-50.0), Some(100.0), Some(1.0)),
                "-45",
                "000",
            ),
            (
                "negative as long",
                number(0.0, Some(-100.0), Some(50.0), Some(1.0)),
                "0",
                "-000",
            ),
            (
                "fraction without step",
                number(1.2345, Some(0.0), Some(10.0), None),
                "1.2345",
                "00.0000",
            ),
            (
                "unbounded",
                number(1234.0, None, None, None),
                "1234",
                "0000",
            ),
            (
                "typing past the box",
                number(44.0, Some(0.0), Some(100.0), Some(1.0)),
                "100_",
                "000_",
            ),
        ];
        for (label, number, shown, widest) in cases {
            assert_eq!(widest_number(&number, shown), widest, "{label}");
        }
    }

    #[test]
    fn format_number_matches_the_web_value_formatting() {
        let cases = [
            (1.7000000000000002, "1.7"),
            (1.5, "1.5"),
            (0.65, "0.65"),
            (1.85, "1.85"),
            (6.0, "6"),
            (1.234567, "1.2346"),
            (2.5, "2.5"),
        ];
        for (value, expected) in cases {
            assert_eq!(format_number(value), expected, "value: {value}");
        }
    }

    #[test]
    fn the_panel_filter_reads_both_the_label_and_the_description() {
        let mut row = list_row();
        row.label = "Excluded Apps".into();
        row.description = Some("Remapping is ignored in these apps.".into());

        assert!(super::row_matches(&row, "excluded"));
        assert!(super::row_matches(&row, "ignored"));
        assert!(!super::row_matches(&row, "brightness"));
    }

    fn labeled_row(label: &str, source: usize) -> Row {
        let mut row = rows(&[false]).remove(0);
        row.label = label.into();
        row.source = source;
        row
    }

    pub(super) fn source_section(label: &str, source: usize, rows: Vec<usize>) -> RowSection {
        RowSection {
            label: label.into(),
            description: None,
            rows,
            source,
            device_kind: None,
            page: None,
        }
    }

    #[test]
    fn enter_on_a_filtered_row_closes_the_filter_and_activates_it() {
        for key in ["enter", "return"] {
            assert!(super::filter_close_activates(key), "{key}");
            assert_eq!(intent(key, None, false), Some(Intent::Activate), "{key}");
        }
        assert!(
            !super::filter_close_activates("tab"),
            "tab only closes the filter"
        );
    }

    #[test]
    fn a_bare_letter_opens_the_filter_and_seeds_it() {
        assert_eq!(super::bare_filter_seed("a", Some("a")), Some("a".into()));
        assert_eq!(super::bare_filter_seed("7", Some("7")), Some("7".into()));
        assert_eq!(super::bare_filter_seed("ä", Some("ä")), Some("ä".into()));
        for (key, ch, label) in [
            ("space", Some(" "), "space activates the row"),
            ("enter", Some("\r"), "enter activates the row"),
            ("return", Some("\r"), "return activates the row"),
            ("escape", Some("\u{1b}"), "escape closes the panel"),
            ("tab", Some("\t"), "tab moves focus"),
            ("backspace", None, "backspace is not filter text"),
            ("up", None, "arrows navigate"),
            ("down", None, "arrows navigate"),
            ("left", None, "arrows navigate"),
            ("right", None, "arrows navigate"),
        ] {
            assert_eq!(super::bare_filter_seed(key, ch), None, "{label}");
        }
    }

    #[test]
    fn a_needle_that_matches_nothing_shows_nothing_rather_than_the_whole_panel() {
        let rows = vec![labeled_row("Reconnect", 0), labeled_row("Brightness", 1)];
        let sections = vec![
            source_section("Devices", 0, vec![0]),
            source_section("Display", 1, vec![1]),
        ];
        assert!(
            super::filtered_visible_rows(&rows, &sections, 2, Some("zzz"), 0).is_empty(),
            "a needle with no hits must leave the body empty, not fall back to the unfiltered panel"
        );
        assert!(
            !super::rail_open(2, true),
            "the rail stays away while a query is on screen, hits or no hits"
        );
    }

    #[test]
    fn a_filter_needle_gathers_matching_rows_from_every_source() {
        let rows = vec![
            labeled_row("Reconnect", 0),
            labeled_row("Reconnect interval", 1),
            labeled_row("Brightness", 1),
        ];
        let sections = vec![
            source_section("Devices", 0, vec![0]),
            source_section("Display", 1, vec![1, 2]),
        ];
        assert_eq!(
            super::filtered_visible_rows(&rows, &sections, 2, Some("reconnect"), 0),
            vec![0, 1],
            "a needle matching two sources must return rows from both"
        );
        assert_eq!(
            super::filtered_visible_rows(&rows, &sections, 2, None, 0),
            vec![0],
            "without a needle only the selected source's rows are visible"
        );
    }

    #[test]
    fn filtering_finds_core_pages_by_their_heading() {
        let rows = vec![
            labeled_row("Reconnect", 0),
            super::super::rows::page_row("__core-updates", "Updates", 1),
        ];
        let sections = vec![
            source_section("Devices", 0, vec![0]),
            source_section("Updates", 1, vec![1]),
        ];
        assert_eq!(
            super::filtered_visible_rows(&rows, &sections, 2, Some("up"), 0),
            vec![1]
        );
        assert!(super::filtered_visible_rows(&rows, &sections, 2, Some("zzz"), 0).is_empty());
        assert!(super::filtered_visible_rows(&rows, &sections, 2, None, 1).is_empty());
    }

    #[test]
    fn filtering_suppresses_the_rail() {
        assert!(!super::rail_open(2, true));
        assert!(super::rail_open(2, false));
        assert!(!super::rail_open(1, false));
        assert!(!super::rail_open(1, true));
    }

    #[test]
    fn a_search_covers_a_custom_page() {
        for (custom, filter_open, filtering, shown) in [
            (true, false, false, true),
            (true, true, false, false),
            (true, true, true, false),
            (true, false, true, false),
            (false, false, false, false),
            (false, true, true, false),
        ] {
            assert_eq!(
                super::custom_page_shown(custom, filter_open, filtering),
                shown,
                "custom={custom} filter_open={filter_open} filtering={filtering}"
            );
        }
    }

    #[test]
    fn a_finder_filter_selects_the_first_match_past_its_search_row() {
        let cases = [
            ("finder with matches", vec![0, 2, 3], true, 1, 2),
            ("finder without matches", vec![0], true, 1, 0),
            ("plain list", vec![1, 3], true, 0, 1),
            ("filter cleared", vec![0, 1, 2], false, 1, 2),
        ];
        for (label, visible, filtering, first_item, expected) in cases {
            assert_eq!(
                super::filtered_selection(&visible, 2, filtering, first_item),
                expected,
                "case: {label}"
            );
        }
    }

    #[test]
    fn escape_clears_the_filter_and_lands_back_on_the_selected_source() {
        let rows = vec![
            labeled_row("Reconnect", 0),
            labeled_row("Reconnect interval", 1),
        ];
        let sections = vec![
            source_section("Devices", 0, vec![0]),
            source_section("Display", 1, vec![1]),
        ];
        let mut selected = 1;
        let filtering = super::filtered_visible_rows(&rows, &sections, 2, Some("reconnect"), 0);
        assert_eq!(filtering, vec![0, 1]);
        selected = super::clamp_selected(&filtering, selected);
        assert_eq!(selected, 1);
        let cleared = super::filtered_visible_rows(&rows, &sections, 2, None, 0);
        assert_eq!(cleared, vec![0]);
        selected = super::clamp_selected(&cleared, selected);
        assert_eq!(
            selected, 0,
            "the cursor must land on the selected source's row"
        );
        assert_eq!(rows[selected].source, 0);
    }

    #[test]
    fn a_group_header_offsets_every_row_it_precedes_in_the_scroller() {
        let sections = [vec![0usize, 1], Vec::new(), vec![2, 3, 4]];

        assert_eq!(
            super::body_child_offset(&sections, &[true, true, true], 0),
            Some(1)
        );
        assert_eq!(
            super::body_child_offset(&sections, &[true, true, true], 1),
            Some(2)
        );
        assert_eq!(
            super::body_child_offset(&sections, &[true, true, true], 2),
            Some(4)
        );
        assert_eq!(
            super::body_child_offset(&sections, &[true, true, true], 4),
            Some(6)
        );
        assert_eq!(
            super::body_child_offset(&sections, &[true, true, true], 5),
            None
        );
    }

    #[test]
    fn the_first_row_of_a_group_scrolls_its_head_into_view() {
        let sections = [vec![0usize, 1], Vec::new(), vec![2, 3, 4]];
        let headers = [true, true, true];

        assert_eq!(
            super::body_header_child_offset(&sections, &headers, 0),
            Some(0),
            "the first row of the first group leads with that group's head"
        );
        assert_eq!(
            super::body_header_child_offset(&sections, &headers, 2),
            Some(3),
            "a later group leads with its own head"
        );
        assert_eq!(
            super::body_header_child_offset(&sections, &headers, 1),
            None,
            "a row inside a group has no head to reveal"
        );
        assert_eq!(
            super::body_header_child_offset(&sections, &headers, 4),
            None
        );
        assert_eq!(
            super::body_header_child_offset(&sections, &headers, 9),
            None,
            "a row that is not on the page leads with nothing"
        );
        assert_eq!(
            super::body_header_child_offset(&sections, &[false, true, false], 0),
            None,
            "a group drawn without a head has nothing to reveal"
        );
        assert_eq!(
            super::body_header_child_offset(&sections, &[false, true, true], 2),
            Some(2),
            "a dropped head above shifts the head that is revealed"
        );
    }

    #[test]
    fn counts_name_their_noun_in_the_right_number() {
        assert_eq!(super::plural(1, "setting"), "setting");
        assert_eq!(super::plural(0, "setting"), "settings");
        assert_eq!(super::plural(13, "item"), "items");
    }

    pub(super) fn list_row() -> Row {
        Row {
            id: "items".into(),
            section_id: None,
            section_label: None,
            label: "Items".into(),
            description: None,
            placeholder: None,
            variant: None,
            config_key: "items".into(),
            default: qol_config::contract::FieldDefault::String(String::new()),
            stream: None,
            action: None,
            visibility: None,
            source: 0,
            control: RowControl::List {
                query: "items".into(),
                filter: String::new(),
                active_query: None,
                active_value_from: None,
                active_label: None,
                active: false,
                row_label: "{name}".into(),
                row_subtitle: Some("{detail}".into()),
                actions: Box::new(super::super::rows::ListActions::default()),
                item_card: None,
                empty_message: None,
                slider: None,
                items: Vec::new(),
                list: ScrollList::new(super::super::rows::LIST_MAX_VISIBLE),
                error: None,
                finder: None,
            },
        }
    }

    #[test]
    fn descriptions_never_change_row_height() {
        let mut plain = rows(&[false]).remove(0);
        let plain_height = row_body_height(&plain, false);
        plain.description = Some("Helpful context".into());

        assert_eq!(plain_height, super::super::PANEL_ROW_HEIGHT);
        assert_eq!(
            row_body_height(&plain, false),
            super::super::PANEL_ROW_HEIGHT
        );

        let mut list = list_row();
        let plain_list_height = row_body_height(&list, false);
        list.description = Some("Live devices".into());
        assert_eq!(plain_list_height, super::super::PANEL_ROW_HEIGHT);
        assert_eq!(
            row_body_height(&list, false),
            super::super::PANEL_ROW_HEIGHT
        );
    }

    #[test]
    fn every_control_rests_at_the_fixed_row_height() {
        let spec = qol_config::contract::parse_spec_str(
            r#"
schema_version = 1

[field.toggle]
type = "boolean"
default = true

[field.number]
type = "number"
default = 1

[field.text]
type = "string"
default = "d"

[field.text_list]
type = "string_array"
default = []

[field.multi_select]
type = "string_array"
options = ["a", "b"]
default = ["a"]

[field.select]
type = "select"
options = ["a", "b"]
default = "a"

[field.color]
type = "color"
default = "202322"

[field.action]
type = "action"
action = "go"

[field.status]
type = "status"
query = "status_query"
value_from = "state"

[field.list]
type = "list"
query = "list_query"
row_label = "{name}"

[field.object_array]
type = "object_array"
default = []

[field.object_array.item.fields]
app = "string"

[field.gamepad]
type = "gamepad"
query = "controller_input"

[field.qr]
type = "qr_code"
query = "connection_info"

[field.arrangement]
type = "display_layout"
query = "layout"
active_query = "modes"
action = "arrange"
active_action = "set_mode"
"#,
        )
        .unwrap();
        let resolved =
            qol_config::normalized::resolve_config(&spec, &serde_json::json!({})).unwrap();
        let rows = rows_from_resolved(&resolved, 0);
        assert_eq!(rows.len(), 14);
        for row in &rows {
            assert_eq!(
                row_body_height(row, false),
                super::super::PANEL_ROW_HEIGHT,
                "{} must rest at the fixed row height",
                row.id
            );
        }
        assert!(
            matches!(
                rows.last().map(|row| &row.control),
                Some(RowControl::DisplayLayout(_))
            ),
            "the display layout row carries the card state"
        );
        let broken = qol_config::contract::parse_spec_str(
            "schema_version = 1\n\n[field.broken]\ntype = \"boolean\"\ndefault = true\n",
        )
        .unwrap();
        let resolved = qol_config::normalized::resolve_config(
            &broken,
            &serde_json::json!({ "broken": "yes" }),
        )
        .unwrap();
        let rows = rows_from_resolved(&resolved, 0);
        assert_eq!(
            row_body_height(&rows[0], false),
            super::super::PANEL_ROW_HEIGHT
        );
    }

    #[test]
    fn keyboard_navigation_skips_conditional_rows() {
        const SPEC: &str = r#"
schema_version = 1

[field.enabled]
type = "boolean"
default = false

[field.detail]
type = "number"
default = 4

[field.detail.show_when]
field = "enabled"
equals = true

[field.always]
type = "string"
default = "visible"
"#;
        let spec = qol_config::contract::parse_spec_str(SPEC).unwrap();
        let resolved =
            qol_config::normalized::resolve_config(&spec, &serde_json::json!({})).unwrap();
        let rows = rows_from_resolved(&resolved, 0);
        let visible = visible_row_indices(&rows);

        assert_eq!(adjacent_visible_row(&visible, 0, 1), 2);
        assert_eq!(adjacent_visible_row(&visible, 2, -1), 0);
    }

    #[test]
    fn escape_is_the_only_key_that_goes_back() {
        for key in ["left", "right", "up", "down"] {
            assert_ne!(intent(key, None, false), Some(Intent::Close), "key: {key}");
        }
        assert_eq!(intent("escape", None, false), Some(Intent::Close));
    }

    #[test]
    fn a_stored_page_switch_opens_like_a_page_and_flips_like_a_switch() {
        let mut control = RowControl::PageToggle(false);
        assert!(row_opens(&control));
        assert!(opens_a_page(&control));
        assert!(!opens_a_card(&control));
        assert!(!row_opens(&RowControl::Toggle(false)));
        let cases = [
            (Some(false), false, false),
            (Some(true), true, true),
            (Some(true), false, true),
            (None, true, false),
        ];
        for (turn_on, changed, after) in cases {
            assert_eq!(flip_stored(&mut control, turn_on), changed, "{turn_on:?}");
            assert!(
                matches!(control, RowControl::PageToggle(value) if value == after),
                "{turn_on:?}"
            );
        }
    }

    #[test]
    fn binary_runtime_and_config_states_share_on_off_labels() {
        assert_eq!(binary_state_label(true), "On");
        assert_eq!(binary_state_label(false), "Off");
    }

    #[test]
    fn bluetooth_find_devices_leads_with_the_search_verb() {
        let contract = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../plugins/bluetooth/qol-config.toml");
        let spec = qol_config::contract::parse_spec(&contract).expect("bluetooth contract");
        let resolved = qol_config::normalized::resolve_config(&spec, &serde_json::json!({}))
            .expect("bluetooth config");
        let mut rows = rows_from_resolved(&resolved, 0);
        assert!(
            rows.iter().all(|row| row.id != "search"),
            "the search lives on find devices"
        );
        let lead = |rows: &[Row]| {
            let row = rows
                .iter()
                .find(|row| row.id == "find_devices")
                .expect("find devices row");
            let RowControl::List {
                finder: Some(finder),
                ..
            } = &row.control
            else {
                panic!("find devices is a finder list");
            };
            let verbs = finder
                .actions()
                .into_iter()
                .map(|action| action.label)
                .collect::<Vec<_>>();
            (finder.label(), verbs)
        };
        let cases = [
            ("rest", "Search nearby", "can_start", "Search"),
            ("active", "Searching nearby", "can_stop", "Stop"),
            (
                "rest",
                "Search finished",
                "can_search_again",
                "Search again",
            ),
            ("off", "Bluetooth is off", "can_enable", "Turn on"),
        ];
        for (state, label, flag, verb) in cases {
            let payload = serde_json::json!({
                "items": [],
                "lead": { "state": state, "label": label, flag: true },
            });
            apply_runtime_query(&mut rows, 0, "nearby_devices", Ok(payload), &|_, _| false);
            assert_eq!(lead(&rows), (label.to_string(), vec![verb.to_string()]));
        }
    }

    #[test]
    fn bluetooth_health_takes_its_summary_and_tone_from_the_findings() {
        let contract = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../plugins/bluetooth/qol-config.toml");
        let spec = qol_config::contract::parse_spec(&contract).expect("bluetooth contract");
        let mut resolved = qol_config::normalized::resolve_config(&spec, &serde_json::json!({}))
            .expect("bluetooth config");
        for section in &mut resolved.sections {
            section.platforms = None;
            for field in &mut section.fields {
                field.platforms = None;
            }
        }
        let mut rows = rows_from_resolved(&resolved, 0);
        let payload = serde_json::json!({
            "summary": "1 problem",
            "tone": "warning",
            "lead": { "label": "Needs attention", "detail": "Fix each problem below." },
            "items": [],
        });
        apply_runtime_query(&mut rows, 0, "host_problems", Ok(payload), &|_, _| false);
        let row = rows
            .iter()
            .find(|row| row.id == "host_findings")
            .expect("bluetooth health row");
        let RowControl::List {
            finder: Some(finder),
            ..
        } = &row.control
        else {
            panic!("bluetooth health is a finder list");
        };
        assert_eq!(finder.summary.as_deref(), Some("1 problem"));
        assert_eq!(finder.label(), "Needs attention");
        assert_eq!(
            finder.subtitle().as_deref(),
            Some("Fix each problem below.")
        );
        assert_eq!(
            finder.tone.map(super::list_card::value_tone),
            Some(crate::settings_panel::SettingsValueTone::Attention)
        );
    }

    #[test]
    fn action_values_distinguish_commands_from_semantic_runtime_state() {
        let no_labels = std::collections::BTreeMap::new();
        let cases = [
            (false, false, false, false, false, "Run"),
            (false, true, false, false, false, "Working"),
            (false, false, true, false, false, "failed"),
            (false, false, false, true, true, "Run"),
            (true, false, false, true, true, "Stop"),
            (true, false, false, true, false, "Active"),
        ];
        for (active, pending, failed, runtime, reversible, expected) in cases {
            assert_eq!(
                action_value_label(active, pending, failed, runtime, reversible, &no_labels),
                expected
            );
        }

        let labels = std::collections::BTreeMap::from([
            ("false".into(), "Light".into()),
            ("true".into(), "Dark".into()),
        ]);
        assert_eq!(
            action_value_label(false, false, false, true, false, &labels),
            "Light"
        );
        assert_eq!(
            action_value_label(true, false, false, true, false, &labels),
            "Dark"
        );
    }

    #[test]
    fn action_completion_keeps_its_origin_after_navigation() {
        let spec = qol_config::contract::parse_spec_str(
            r#"
schema_version = 1

[field.switch]
type = "action"
action = "start"
"#,
        )
        .unwrap();
        let resolved =
            qol_config::normalized::resolve_config(&spec, &serde_json::json!({})).unwrap();
        for source in [0, 1] {
            for nested in [false, true] {
                for failure in [None, Some("action failed".to_string())] {
                    let mut root = level(0);
                    root.rows = rows_from_resolved(&resolved, 0);
                    root.rows.extend(rows_from_resolved(&resolved, 1));
                    for row in &mut root.rows {
                        let RowControl::Action { pending, .. } = &mut row.control else {
                            panic!("expected action control");
                        };
                        *pending = true;
                    }
                    let mut stack = vec![root];
                    if nested {
                        let mut child = level(0);
                        child.rows = rows_from_resolved(&resolved, source);
                        stack.push(child);
                    }
                    complete_action(&mut stack, source, "switch", failure.clone());
                    for row in &stack[0].rows {
                        let RowControl::Action { pending, error, .. } = &row.control else {
                            panic!("expected action control");
                        };
                        assert_eq!(
                            *pending,
                            row.source != source,
                            "source={source} nested={nested}"
                        );
                        assert_eq!(
                            error.as_ref(),
                            (row.source == source).then_some(failure.as_ref()).flatten()
                        );
                    }
                    if nested {
                        let RowControl::Action { pending, error, .. } = &stack[1].rows[0].control
                        else {
                            panic!("expected action control");
                        };
                        assert!(!pending);
                        assert!(error.is_none());
                    }
                }
            }
        }
    }

    #[test]
    fn action_dispatch_requires_a_successful_initial_query() {
        let states = [
            RowQueryState::Idle,
            RowQueryState::Loading,
            RowQueryState::Unavailable("query failed".into()),
            RowQueryState::Absent,
            RowQueryState::Ready,
        ];
        for query_state in states {
            for (has_query, pending, expected) in [
                (
                    true,
                    false,
                    matches!(query_state, RowQueryState::Ready).then_some("start"),
                ),
                (false, false, Some("start")),
                (true, true, None),
                (false, true, None),
            ] {
                let control = RowControl::Action {
                    action: "start".into(),
                    active_action: Some("stop".into()),
                    active_label: None,
                    active_query: has_query.then(|| "status".into()),
                    active_value_from: Some("active".into()),
                    state_labels: Default::default(),
                    active: false,
                    pending,
                    error: Some("previous action failed".into()),
                };
                assert_eq!(
                    action_dispatch_plan(&control, &query_state),
                    expected,
                    "query_state={query_state:?} has_query={has_query} pending={pending}"
                );
            }
        }
    }

    #[test]
    fn action_dispatch_recovers_from_failed_queries_without_using_stale_state() {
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
        for (result, expected) in [
            (Ok(serde_json::json!({"active": true})), Some("stop")),
            (Err(String::from("query failed")), None),
            (Err("query still failed".into()), None),
            (Ok(serde_json::json!({"active": false})), Some("start")),
            (Err("query failed again".into()), None),
            (Ok(serde_json::json!({"active": true})), Some("stop")),
        ] {
            let query_state = AppliedQueryPayloads::default().record(0, "status", &result);
            apply_runtime_query(&mut rows, 0, "status", result, &|_, _| false);
            assert_eq!(
                action_dispatch_plan(&rows[0].control, &query_state),
                expected,
                "query_state={query_state:?} control={:?}",
                rows[0].control
            );
        }
    }

    /// One query can drive several rows, so only the rows whose own value came
    #[test]
    fn a_row_whose_value_answers_null_takes_the_reason_its_query_gives() {
        let spec = qol_config::contract::parse_spec_str(
            r#"
schema_version = 1

[field.touchpad]
type = "action"
description = "Off ignores every touch."
action = "touchpad_on"
active_action = "touchpad_off"
active_query = "touchpad"
active_value_from = "enabled"

[field.tap_to_click]
type = "action"
description = "A light tap clicks."
action = "tap_to_click_on"
active_action = "tap_to_click_off"
active_query = "touchpad"
active_value_from = "tap_to_click"
"#,
        )
        .unwrap();
        let resolved =
            qol_config::normalized::resolve_config(&spec, &serde_json::json!({})).unwrap();
        let rows = rows_from_resolved(&resolved, 0);
        let row = |id: &str| rows.iter().find(|row| row.id == id).unwrap();
        let applied = AppliedQueryPayloads::seeded(
            0,
            vec![(
                "touchpad".into(),
                Ok(serde_json::json!({
                    "enabled": null,
                    "tap_to_click": null,
                    "unavailable": { "enabled": "macOS has no switch for the touchpad." },
                })),
            )],
        );
        let description = |id: &str| {
            let state = absent_when_null(RowQueryState::Ready, row(id), &applied);
            row_description(row(id), &state, &applied).map(|text| text.to_string())
        };
        assert_eq!(
            description("touchpad").as_deref(),
            Some("macOS has no switch for the touchpad.")
        );
        assert_eq!(
            description("tap_to_click").as_deref(),
            Some("A light tap clicks.")
        );
        assert_eq!(
            row_description(row("touchpad"), &RowQueryState::Ready, &applied)
                .map(|text| text.to_string())
                .as_deref(),
            Some("Off ignores every touch.")
        );
    }

    /// back null go unavailable, and they come back once the value does.
    #[test]
    fn a_row_whose_value_answers_null_is_absent_and_refuses_its_action() {
        let spec = qol_config::contract::parse_spec_str(
            r#"
schema_version = 1

[field.volume]
type = "number"
default = 0
min = 0
max = 100
active_query = "volume"
active_value_from = "volume"

[field.output_mute]
type = "action"
action = "mute_output"
active_action = "unmute_output"
active_query = "mute_status"
active_value_from = "output"

[field.input_mute]
type = "action"
action = "mute_input"
active_action = "unmute_input"
active_query = "mute_status"
active_value_from = "input"
"#,
        )
        .unwrap();
        let resolved =
            qol_config::normalized::resolve_config(&spec, &serde_json::json!({})).unwrap();
        let rows = rows_from_resolved(&resolved, 0);
        let row = |id: &str| rows.iter().find(|row| row.id == id).unwrap();
        let state_of = |applied: &AppliedQueryPayloads, id: &str| {
            absent_when_null(RowQueryState::Ready, row(id), applied)
        };
        let missing = AppliedQueryPayloads::seeded(
            0,
            vec![
                ("volume".into(), Ok(serde_json::json!({"volume": null}))),
                (
                    "mute_status".into(),
                    Ok(serde_json::json!({"output": null, "input": false})),
                ),
            ],
        );
        assert_eq!(state_of(&missing, "volume"), RowQueryState::Absent);
        assert_eq!(state_of(&missing, "output_mute"), RowQueryState::Absent);
        assert_eq!(state_of(&missing, "input_mute"), RowQueryState::Ready);
        assert_eq!(
            action_dispatch_plan(
                &row("output_mute").control,
                &state_of(&missing, "output_mute")
            ),
            None
        );
        assert_eq!(
            action_dispatch_plan(
                &row("input_mute").control,
                &state_of(&missing, "input_mute")
            ),
            Some("mute_input")
        );
        let other_source = AppliedQueryPayloads::seeded(
            1,
            vec![("volume".into(), Ok(serde_json::json!({"volume": null})))],
        );
        assert_eq!(state_of(&other_source, "volume"), RowQueryState::Ready);
        let mut back = missing;
        back.record(0, "volume", &Ok(serde_json::json!({"volume": 40})));
        back.record(
            0,
            "mute_status",
            &Ok(serde_json::json!({"output": true, "input": false})),
        );
        for id in ["volume", "output_mute", "input_mute"] {
            assert_eq!(state_of(&back, id), RowQueryState::Ready, "{id}");
        }
        assert_eq!(
            absent_when_null(
                RowQueryState::Unavailable("dead".into()),
                row("volume"),
                &AppliedQueryPayloads::seeded(
                    0,
                    vec![("volume".into(), Ok(serde_json::json!({"volume": null})))]
                )
            ),
            RowQueryState::Unavailable("dead".into())
        );
    }

    #[test]
    fn frame_paced_samples_recover_actions_after_a_failed_refresh_or_source_switch() {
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
        let healthy = || Ok(serde_json::json!({"active": true}));
        let failed = || Err("refresh failed".to_string());
        let sample = |source| (source, healthy(), true);
        let refresh = |source| (source, failed(), false);
        for (case, steps, final_source) in [
            ("failed refresh", vec![sample(0), refresh(0), sample(0)], 0),
            ("source switch", vec![sample(0), sample(1)], 1),
        ] {
            let mut rows = rows_from_resolved(&resolved, 0);
            rows.extend(rows_from_resolved(&resolved, 1));
            let mut applied = AppliedQueryPayloads::default();
            let mut query_states = std::collections::HashMap::new();
            for (source, result, sampled) in steps {
                if sampled && !applied.changes(source, "status", &result) {
                    continue;
                }
                query_states.insert(source, applied.record(source, "status", &result));
                apply_runtime_query(&mut rows, source, "status", result, &|_, _| false);
            }
            let last = query_states
                .remove(&final_source)
                .unwrap_or(RowQueryState::Idle);
            assert_eq!(last, RowQueryState::Ready, "{case}");
            let target = rows.iter().find(|row| row.source == final_source).unwrap();
            assert_eq!(
                action_dispatch_plan(&target.control, &last),
                Some("stop"),
                "{case}"
            );
        }
    }

    #[test]
    fn action_refresh_uses_only_payloads_that_answer_the_active_query() {
        let cases = [
            (
                Ok(Some(serde_json::json!({"dark": true}))),
                Some("dark"),
                Some(serde_json::json!({"dark": true})),
            ),
            (
                Ok(Some(serde_json::json!({"dark": false}))),
                Some("dark"),
                Some(serde_json::json!({"dark": false})),
            ),
            (
                Ok(Some(serde_json::json!({"scheme": "dark"}))),
                Some("dark"),
                None,
            ),
            (
                Ok(Some(serde_json::json!({"dark": "yes"}))),
                Some("dark"),
                None,
            ),
            (
                Ok(Some(serde_json::json!(true))),
                None,
                Some(serde_json::json!(true)),
            ),
            (Ok(None), Some("dark"), None),
            (Err("failed".into()), Some("dark"), None),
        ];
        for (result, path, expected) in cases {
            assert_eq!(action_refresh_payload(&result, path), expected);
        }
    }

    #[test]
    fn only_a_keyboard_descent_slides_the_card_over_the_rail() {
        use super::PanelFocus::{Body, Sources};
        let cases = [
            (Sources, false, false),
            (Sources, true, false),
            (Body, false, true),
            (Body, true, false),
        ];
        for (focus, rail_kept, expected) in cases {
            assert_eq!(
                super::rail_covered(focus, rail_kept),
                expected,
                "focus={focus:?} rail_kept={rail_kept}"
            );
        }
    }

    #[test]
    fn every_navigation_level_reads_from_one_focus_rule() {
        use super::PanelFocus::{Body, Sources};
        let cases = [
            (true, 4, Sources),
            (true, 2, Sources),
            (true, 1, Body),
            (true, 0, Body),
            (false, 4, Body),
            (false, 1, Body),
        ];
        for (source_menu, sources, expected) in cases {
            assert_eq!(
                focus_level(source_menu, sources),
                expected,
                "source_menu={source_menu} sources={sources}"
            );
        }
    }

    #[test]
    fn toggle_actions_show_state_without_a_permanent_spinner() {
        let mut row = rows(&[false]).remove(0);
        row.variant = Some("toggle".into());
        row.control = RowControl::Action {
            action: "enable_adapter".into(),
            active_action: Some("disable_adapter".into()),
            active_label: Some("Bluetooth".into()),
            active_query: Some("adapter_status".into()),
            active_value_from: Some("powered".into()),
            state_labels: std::collections::BTreeMap::new(),
            active: true,
            pending: false,
            error: None,
        };
        assert!(!action_shows_spinner(&row));

        let RowControl::Action { pending, .. } = &mut row.control else {
            unreachable!();
        };
        *pending = true;
        assert!(action_shows_spinner(&row));
    }

    #[test]
    fn a_press_scrubs_only_once_it_moves_past_the_slop() {
        let width = SLIDER_WIDTH;
        let press = SliderPress::Held(0.5);
        assert_eq!(pressed_slider(press, 0.5, width), press);
        assert_eq!(
            pressed_slider(press, 0.5 + (SCRUB_SLOP - 1.0) / width, width),
            press
        );
        assert_eq!(
            pressed_slider(press, 0.5 - (SCRUB_SLOP + 1.0) / width, width),
            SliderPress::Scrubbing
        );
        assert_eq!(
            pressed_slider(SliderPress::Scrubbing, 0.5, width),
            SliderPress::Scrubbing
        );
    }

    #[test]
    fn a_typed_value_capped_at_the_max_names_the_max_until_the_text_changes() {
        let bounds = NumberConstraints {
            min: Some(0.0),
            max: Some(90.0),
            step: None,
        };
        let mut edit = TextField::with_text("45");
        edit.select_all();
        let mut capped = false;
        for typed in ["9", "0", "0"] {
            type_number(&mut edit, &mut capped, typed, &bounds);
        }
        assert_eq!(edit.text(), "90");
        assert_eq!(
            number_limit(edit.text(), capped, bounds.min, bounds.max).as_deref(),
            Some("max 90")
        );
        type_number(&mut edit, &mut capped, "x", &bounds);
        assert_eq!(
            number_limit(edit.text(), capped, bounds.min, bounds.max).as_deref(),
            Some("max 90")
        );
        erase_typed(&mut edit, &mut capped);
        assert_eq!(edit.text(), "9");
        assert_eq!(
            number_limit(edit.text(), capped, bounds.min, bounds.max),
            None
        );
    }

    #[test]
    fn a_typed_value_under_the_min_names_the_min() {
        let cases = [
            ("-5", Some(0.0), Some(128.0), Some("min 0")),
            (" 0.5 ", Some(1.0), None, Some("min 1")),
            ("128", Some(0.0), Some(128.0), None),
            ("60", Some(0.0), Some(128.0), None),
            ("900", Some(0.0), Some(128.0), None),
            ("900", None, None, None),
            ("abc", Some(0.0), Some(128.0), None),
        ];
        for (edit, min, max, expected) in cases {
            assert_eq!(
                number_limit(edit, false, min, max).as_deref(),
                expected,
                "{edit}"
            );
        }
    }

    #[test]
    fn holding_shift_steps_ten_times_and_drags_four_times_further() {
        assert_eq!(
            stepped_number("95", 95.0, Some(0.0), Some(100.0), 1.0, 10.0),
            "100"
        );
        assert_eq!(
            stepped_number("5", 5.0, Some(0.0), Some(100.0), 1.0, -10.0),
            "0"
        );
        assert_eq!(coarse_drag(20.0, 22.0, false, 0.0, 100.0, 1.0), 22.0);
        assert_eq!(coarse_drag(20.0, 22.0, true, 0.0, 100.0, 1.0), 28.0);
        assert_eq!(coarse_drag(20.0, 18.0, true, 0.0, 100.0, 1.0), 12.0);
        assert_eq!(coarse_drag(95.0, 99.0, true, 0.0, 100.0, 1.0), 100.0);
        assert_eq!(coarse_drag(4.0, 8.0, true, 0.0, 10.0, 4.0), 8.0);
        assert_eq!(coarse_drag(0.1, 0.15, true, 0.0, 1.0, 0.1), 0.3);
    }

    #[test]
    fn glow_transition_stays_latched_and_reverses_from_its_current_strength() {
        let now = std::time::Instant::now();
        let resting = NumberSettle {
            from: 0.0,
            to: 0.0,
            step: 0,
            started: now,
        };
        let fade_in = next_settle(Some(resting), 1.0, false, 1, now).unwrap();
        assert!(next_settle(Some(fade_in), 1.0, false, 2, now).is_none());
        let later = now + NumberCue::SETTLE.duration / 2;
        let fade_out = next_settle(Some(fade_in), 0.0, false, 2, later).unwrap();
        assert_eq!(fade_out.from, fade_in.at(later));
        assert_eq!(fade_out.to, 0.0);
        assert!(next_settle(Some(fade_out), 0.0, false, 3, later).is_none());
    }

    #[test]
    fn a_value_change_settles_from_the_shown_fraction_and_a_scrub_follows_the_pointer() {
        let now = std::time::Instant::now();
        let first = next_settle(None, 0.4, false, 1, now).unwrap();
        assert_eq!(first.in_flight(now), None);
        assert_eq!(next_settle(Some(first), 0.4, false, 2, now), None);
        let moved = next_settle(Some(first), 0.6, false, 2, now).unwrap();
        assert_eq!(moved.in_flight(now), Some((0.4, 2)));
        assert_eq!(moved.in_flight(now + NumberCue::SETTLE.duration), None);
        let scrubbed = next_settle(Some(moved), 0.9, true, 3, now).unwrap();
        assert_eq!(scrubbed.in_flight(now), None);
        let released = next_settle(Some(scrubbed), 0.85, false, 4, now).unwrap();
        assert_eq!(released.in_flight(now), Some((0.9, 4)));
    }

    #[test]
    fn the_number_cue_follows_the_edit_the_cap_and_the_drag() {
        let held = Some(SliderPress::Held(0.5));
        let scrub = Some(SliderPress::Scrubbing);
        let cue = |editing, dragging, limit: Option<&str>| NumberCue {
            editing,
            dragging,
            limit: limit.map(str::to_string),
            marked: false,
            settle: None,
            bloom: None,
            glowing: false,
        };
        let cases = [
            (
                true,
                Some(("90", true)),
                false,
                None,
                cue(true, false, Some("max 90")),
            ),
            (
                true,
                Some(("90", false)),
                false,
                None,
                cue(true, false, None),
            ),
            (
                true,
                Some(("5", false)),
                false,
                None,
                cue(true, false, Some("min 10")),
            ),
            (
                false,
                Some(("90", true)),
                false,
                None,
                cue(false, false, None),
            ),
            (true, None, true, held, cue(false, false, None)),
            (true, None, true, scrub, cue(false, true, None)),
            (true, None, true, None, cue(false, true, None)),
            (true, None, false, None, cue(false, false, None)),
        ];
        for (slider, edit, on_drag, press, expected) in cases {
            assert_eq!(
                number_cue(slider, edit, on_drag, press, Some(10.0), Some(90.0)),
                expected,
                "slider={slider} {edit:?} on_drag={on_drag} {press:?}"
            );
        }
    }

    #[test]
    fn a_release_finishes_a_scrub_and_starts_an_edit_after_a_press() {
        let held = Some(SliderPress::Held(0.5));
        let scrub = Some(SliderPress::Scrubbing);
        let edit = |commit, begin| NumberRelease::Edit { commit, begin };
        let cases = [
            (scrub, 2, 2, false, NumberRelease::Finish),
            (scrub, 2, 1, true, NumberRelease::Finish),
            (held, 2, 2, false, edit(false, true)),
            (held, 2, 2, true, edit(false, false)),
            (held, 2, 1, true, edit(true, true)),
            (None, 2, 2, false, edit(false, true)),
        ];
        for (press, row, selected, editing, expected) in cases {
            assert_eq!(
                number_release(press, row, selected, editing),
                expected,
                "{press:?} row={row} selected={selected} editing={editing}"
            );
        }
    }

    #[test]
    fn a_scrub_commits_another_rows_edit_and_drops_its_own() {
        assert_eq!(pending_edit_on_scrub(2, 1), PendingEdit::Commit);
        assert_eq!(pending_edit_on_scrub(2, 2), PendingEdit::Drop);
    }

    #[test]
    fn a_pointer_takes_the_keys_and_an_edit_it_starts_closes_the_search() {
        use super::PanelFocus::Body;
        let cases = [
            (false, false, (Body, false)),
            (true, false, (Body, true)),
            (false, true, (Body, false)),
            (true, true, (Body, false)),
        ];
        for (filter_open, editing, expected) in cases {
            assert_eq!(
                pointer_keys(filter_open, editing),
                expected,
                "filter_open={filter_open} editing={editing}"
            );
        }
    }

    #[test]
    fn parsed_number_parses_clamps_and_rejects() {
        let cases = [
            ("18", None, None, None, Some(18.0)),
            (" 23.5 ", None, None, None, Some(23.5)),
            ("-4", Some(0.0), Some(51.0), None, Some(0.0)),
            ("99", Some(0.0), Some(51.0), None, Some(51.0)),
            ("abc", None, None, None, None),
            ("", None, None, None, None),
            ("inf", None, None, None, None),
        ];
        for (edit, min, max, step, expected) in cases {
            assert_eq!(
                parsed_number(edit, min, max, step),
                expected,
                "edit: {edit:?}"
            );
        }
    }

    #[test]
    fn typing_a_number_never_passes_the_max_and_takes_only_number_characters() {
        let volume = NumberConstraints {
            min: Some(0.0),
            max: Some(100.0),
            step: Some(5.0),
        };
        let offset = NumberConstraints {
            min: Some(-50.0),
            max: Some(50.0),
            step: None,
        };
        let below = NumberConstraints {
            min: Some(-100.0),
            max: Some(-10.0),
            step: None,
        };
        let cases = [
            ("", &volume, "45", "45"),
            ("45", &volume, "0", "100"),
            ("10", &volume, "0", "100"),
            ("1", &volume, "a", "1"),
            ("1", &volume, "-", "1"),
            ("", &offset, "-", "-"),
            ("-", &offset, "7", "-7"),
            ("4", &offset, "9", "49"),
            ("5", &offset, "1", "50"),
            ("2", &volume, ".", "2."),
            ("-", &below, "5", "-5"),
            ("-5", &below, "0", "-50"),
            ("", &below, "5", "-10"),
        ];
        for (start, bounds, typed, expected) in cases {
            let mut edit = TextField::with_text(start);
            type_number(&mut edit, &mut false, typed, bounds);
            assert_eq!(edit.text(), expected, "{start:?} + {typed:?}");
        }
    }

    #[test]
    fn a_fresh_edit_is_selected_so_the_first_key_replaces_it() {
        let volume = NumberConstraints {
            min: Some(0.0),
            max: Some(100.0),
            step: Some(5.0),
        };
        let mut edit = TextField::with_text("65");
        edit.select_all();
        assert_eq!(edit_display(&edit), "65");
        type_number(&mut edit, &mut false, "3", &volume);
        assert_eq!(edit.text(), "3");
        assert_eq!(edit_display(&edit), "3_");

        let mut edit = TextField::with_text("65");
        edit.select_all();
        type_number(&mut edit, &mut false, "x", &volume);
        assert_eq!(edit.text(), "65");
        assert!(edit.selected_range().is_some());

        let mut edit = TextField::with_text("65");
        edit.select_all();
        edit.backspace(Span::Char);
        assert_eq!(edit.text(), "");
    }

    #[test]
    fn a_number_without_bounds_stays_between_zero_and_the_largest_i32() {
        assert_eq!(parsed_number("-4", None, None, None), Some(0.0));
        assert_eq!(
            parsed_number("99999999999", None, None, None),
            Some(f64::from(i32::MAX))
        );
        assert_eq!(parsed_number("-4", Some(-10.0), None, None), Some(-4.0));
    }

    #[test]
    fn typed_numbers_align_to_the_contract_step() {
        let cases = [
            ("0.649", Some(0.1), Some(1.0), Some(0.01), Some(0.65)),
            ("0.8", Some(0.1), Some(1.0), Some(0.05), Some(0.8)),
            ("0.7", Some(0.1), Some(1.0), Some(0.05), Some(0.7)),
            ("1250", Some(100.0), Some(4000.0), Some(100.0), Some(1300.0)),
            ("1200", Some(100.0), Some(4000.0), Some(100.0), Some(1200.0)),
            ("99", Some(0.0), Some(51.0), Some(2.0), Some(50.0)),
            ("2.34", None, None, Some(1.0), Some(2.0)),
            ("2.5", None, None, Some(1.0), Some(3.0)),
            ("0.33", Some(0.0), Some(1.0), Some(0.1), Some(0.3)),
            ("0.1", Some(0.1), Some(1.0), Some(0.01), Some(0.1)),
        ];
        for (edit, min, max, step, expected) in cases {
            assert_eq!(
                parsed_number(edit, min, max, step),
                expected,
                "edit: {edit:?} step: {step:?}"
            );
        }
    }

    #[test]
    fn activated_numbers_step_and_clamp_without_persisting_partial_text() {
        let cases = [
            ("4", 4.0, Some(0.0), Some(10.0), 2.0, 1.0, "6"),
            ("4", 4.0, Some(0.0), Some(10.0), 2.0, -1.0, "2"),
            ("10", 10.0, Some(0.0), Some(10.0), 2.0, 1.0, "10"),
            ("invalid", 4.0, None, None, 0.5, 1.0, "4.5"),
        ];
        for (edit, fallback, min, max, step, direction, expected) in cases {
            assert_eq!(
                stepped_number(edit, fallback, min, max, step, direction),
                expected,
                "edit: {edit:?} direction: {direction}"
            );
        }
    }

    #[test]
    fn activated_numbers_use_horizontal_arrows_for_nudging() {
        let cases = [
            ("left", Some(-1.0)),
            ("right", Some(1.0)),
            ("up", None),
            ("down", None),
            ("enter", None),
        ];
        for (key, expected) in cases {
            assert_eq!(horizontal_step_direction(key), expected, "key: {key}");
        }
    }

    #[test]
    fn active_number_edits_drive_the_slider_preview() {
        let cases = [
            (Some("6"), 4.0, Some(0.0), Some(10.0), None, 6.0),
            (Some("20"), 4.0, Some(0.0), Some(10.0), None, 10.0),
            (Some("invalid"), 4.0, Some(0.0), Some(10.0), None, 4.0),
            (None, 4.0, Some(0.0), Some(10.0), None, 4.0),
        ];
        for (edit, fallback, min, max, step, expected) in cases {
            assert_eq!(
                number_preview(edit, fallback, min, max, step),
                expected,
                "edit: {edit:?}"
            );
        }
    }

    #[test]
    fn slider_fraction_clamps_and_requires_a_valid_range() {
        let cases = [
            (50.0, Some(0.0), Some(100.0), 0.5),
            (-1.0, Some(0.0), Some(100.0), 0.0),
            (120.0, Some(0.0), Some(100.0), 1.0),
            (4.0, None, Some(8.0), 0.0),
            (4.0, Some(8.0), Some(8.0), 0.0),
        ];
        for (value, min, max, expected) in cases {
            assert_eq!(
                slider_fraction(value, min, max),
                expected,
                "value={value} min={min:?} max={max:?}"
            );
        }
    }

    fn number_row(action: Option<&str>, live: bool) -> Row {
        let mut row = rows(&[false]).remove(0);
        row.id = "brightness".into();
        row.action = action.map(str::to_string);
        row.control = RowControl::Number {
            value: 42.0,
            min: Some(1.0),
            max: Some(100.0),
            step: Some(1.0),
            live: live.then(|| LiveQuery {
                query: "brightness".into(),
                value_from: None,
            }),
            level: None,
            unit: None,
        };
        row
    }

    #[test]
    fn a_stopped_live_number_dispatch_releases_the_slider_hold() {
        assert_eq!(
            live_number_dispatch_plan(&[number_row(Some("set_brightness"), false)], 0),
            LiveNumberDispatch::Fire {
                action: "set_brightness".into(),
                value: 42.0,
            }
        );
        assert_eq!(
            live_number_dispatch_plan(&[number_row(None, false)], 0),
            LiveNumberDispatch::Release
        );
        assert_eq!(
            live_number_dispatch_plan(&[number_row(Some("set_brightness"), false)], 9),
            LiveNumberDispatch::Release
        );
        assert_eq!(
            live_number_dispatch_plan(&rows(&[false]), 0),
            LiveNumberDispatch::Release
        );
    }

    #[test]
    fn releasing_a_stopped_dispatch_clears_only_that_sliders_hold() {
        let mut pending = std::collections::HashSet::new();
        pending.insert((0usize, "brightness".to_string()));
        pending.insert((1usize, "volume".to_string()));
        let mut holds = std::collections::HashMap::new();
        holds.insert(
            (0usize, "brightness".to_string()),
            SliderHold {
                value: 42.0,
                dispatched: Some(42.0),
                until: std::time::Instant::now() + std::time::Duration::from_secs(10),
            },
        );
        let key = (0usize, "brightness".to_string());
        assert!(release_slider_dispatch(&mut pending, &mut holds, &key));
        assert_eq!(
            pending,
            std::collections::HashSet::from([(1usize, "volume".to_string())])
        );
        assert!(holds.is_empty());
        assert!(!release_slider_dispatch(&mut pending, &mut holds, &key));
    }

    #[test]
    fn two_live_numbers_scheduled_together_both_stay_current() {
        let mut generations = std::collections::HashMap::new();
        let volume = (0usize, "volume".to_string());
        let brightness = (1usize, "brightness".to_string());
        let volume_generation = schedule_slider_generation(&mut generations, &volume);
        let brightness_generation = schedule_slider_generation(&mut generations, &brightness);
        assert!(slider_generation_current(
            &generations,
            &volume,
            volume_generation
        ));
        assert!(slider_generation_current(
            &generations,
            &brightness,
            brightness_generation
        ));
        let volume_again = schedule_slider_generation(&mut generations, &volume);
        assert!(slider_generation_current(
            &generations,
            &volume,
            volume_again
        ));
        assert!(!slider_generation_current(
            &generations,
            &volume,
            volume_generation
        ));
        assert!(slider_generation_current(
            &generations,
            &brightness,
            brightness_generation
        ));
    }

    #[test]
    fn a_list_slider_schedule_never_cancels_a_number_slider_schedule() {
        let mut generations = std::collections::HashMap::new();
        let list = (0usize, "kbd".to_string());
        let number = (1usize, "volume".to_string());
        let list_generation = schedule_slider_generation(&mut generations, &list);
        let number_generation = schedule_slider_generation(&mut generations, &number);
        let list_again = schedule_slider_generation(&mut generations, &list);
        assert!(slider_generation_current(&generations, &list, list_again));
        assert!(!slider_generation_current(
            &generations,
            &list,
            list_generation
        ));
        assert!(slider_generation_current(
            &generations,
            &number,
            number_generation
        ));
        let number_again = schedule_slider_generation(&mut generations, &number);
        assert!(slider_generation_current(
            &generations,
            &number,
            number_again
        ));
        assert!(!slider_generation_current(
            &generations,
            &number,
            number_generation
        ));
        assert!(slider_generation_current(&generations, &list, list_again));
    }

    fn live_number_row(value: f64) -> Row {
        let mut row = number_row(Some("set_brightness"), true);
        if let RowControl::Number {
            value: current,
            live,
            ..
        } = &mut row.control
        {
            *current = value;
            *live = Some(LiveQuery {
                query: "brightness".into(),
                value_from: Some("brightness".into()),
            });
        }
        row
    }

    fn live_number_value(rows: &[Row]) -> f64 {
        match &rows[0].control {
            RowControl::Number { value, .. } => *value,
            other => panic!("expected number, got {other:?}"),
        }
    }

    fn number_hold(
        value: f64,
        dispatched: Option<f64>,
        until: std::time::Instant,
    ) -> std::collections::HashMap<(usize, String), SliderHold> {
        let mut holds = std::collections::HashMap::new();
        holds.insert(
            (0usize, "brightness".to_string()),
            SliderHold {
                value,
                dispatched,
                until,
            },
        );
        holds
    }

    #[test]
    fn number_confirmation_only_retires_its_source_hold() {
        let mut rows = vec![live_number_row(60.0), live_number_row(60.0)];
        rows[1].source = 1;
        let now = std::time::Instant::now();
        for source in [0, 1] {
            let mut holds = number_hold(60.0, Some(60.0), now + std::time::Duration::from_secs(10));
            holds.insert(
                (1, "brightness".to_string()),
                holds[&(0, "brightness".to_string())],
            );
            let answer = Ok(serde_json::json!({"brightness": 60}));
            retire_number_holds(&rows, &mut holds, source, "brightness", &answer);
            assert!(!holds.contains_key(&(source, "brightness".to_string())));
            assert!(holds.contains_key(&(1 - source, "brightness".to_string())));
        }
    }

    #[test]
    fn a_stale_answer_after_the_dispatch_resolves_does_not_snap_the_number_back() {
        let mut rows = vec![live_number_row(60.0)];
        let now = std::time::Instant::now();
        let mut holds = number_hold(60.0, Some(60.0), now + std::time::Duration::from_secs(10));
        let stale = Ok(serde_json::json!({ "brightness": 45 }));
        retire_number_holds(&rows, &mut holds, 0, "brightness", &stale);
        assert!(holds.contains_key(&(0usize, "brightness".to_string())));
        let pending = std::collections::HashSet::new();
        apply_runtime_query(&mut rows, 0, "brightness", stale, &|index, id| {
            slider_protected(None, &pending, &holds, index, id, now)
        });
        assert_eq!(live_number_value(&rows), 60.0);
    }

    #[test]
    fn a_confirming_answer_drops_the_number_hold() {
        let mut rows = vec![live_number_row(60.0)];
        let now = std::time::Instant::now();
        let mut holds = number_hold(60.0, Some(60.0), now + std::time::Duration::from_secs(10));
        let answer = Ok(serde_json::json!({ "brightness": 60 }));
        retire_number_holds(&rows, &mut holds, 0, "brightness", &answer);
        assert!(holds.is_empty());
        let pending = std::collections::HashSet::new();
        apply_runtime_query(&mut rows, 0, "brightness", answer, &|index, id| {
            slider_protected(None, &pending, &holds, index, id, now)
        });
        assert_eq!(live_number_value(&rows), 60.0);
    }

    #[test]
    fn the_number_hold_expires_after_its_ttl() {
        let mut rows = vec![live_number_row(60.0)];
        let now = std::time::Instant::now();
        let mut holds = number_hold(60.0, Some(60.0), now - std::time::Duration::from_secs(1));
        let answer = Ok(serde_json::json!({ "brightness": 45 }));
        retire_number_holds(&rows, &mut holds, 0, "brightness", &answer);
        assert!(holds.is_empty());
        let pending = std::collections::HashSet::new();
        apply_runtime_query(&mut rows, 0, "brightness", answer, &|index, id| {
            slider_protected(None, &pending, &holds, index, id, now)
        });
        assert_eq!(live_number_value(&rows), 45.0);
    }

    #[test]
    fn a_released_non_live_slider_dispatches_its_declared_action() {
        assert_eq!(
            number_finish_plan(&[number_row(Some("set_brightness"), false)], 0),
            NumberFinishPlan::Persist {
                action: Some("set_brightness".into()),
            }
        );
        assert_eq!(
            number_finish_plan(&[number_row(None, false)], 0),
            NumberFinishPlan::Persist { action: None }
        );
        assert_eq!(
            number_finish_plan(&[number_row(Some("set_brightness"), true)], 0),
            NumberFinishPlan::Live
        );
    }

    #[test]
    fn compact_number_drags_preview_until_release() {
        let cases = [
            (
                false,
                Some("set_brightness"),
                NumberFinishPlan::Persist {
                    action: Some("set_brightness".into()),
                },
            ),
            (true, Some("set_brightness"), NumberFinishPlan::DispatchLive),
            (false, None, NumberFinishPlan::Persist { action: None }),
            (true, None, NumberFinishPlan::DispatchLive),
        ];
        for (live, action, finish) in cases {
            let mut row = number_row(action, live);
            row.variant = Some("slider".into());
            let rows = [row];
            assert_eq!(
                number_drag_effect(&rows, 0),
                NumberDragEffect::Preview,
                "live={live} action={action:?}"
            );
            assert_eq!(
                number_finish_plan(&rows, 0),
                finish,
                "live={live} action={action:?}"
            );
        }
    }

    #[test]
    fn compact_release_dispatches_the_last_previewed_value() {
        for value in [1.0, 17.0, 42.0, 99.0, 100.0] {
            let mut row = number_row(Some("set_brightness"), true);
            row.variant = Some("slider".into());
            if let RowControl::Number { value: preview, .. } = &mut row.control {
                *preview = value;
            }
            assert_eq!(
                live_number_dispatch_plan(&[row], 0),
                LiveNumberDispatch::Fire {
                    action: "set_brightness".into(),
                    value,
                },
                "preview={value}"
            );
        }
    }

    #[test]
    fn a_number_without_the_slider_keeps_its_drag_behavior() {
        for variant in [None, Some("toggle")] {
            let mut row = number_row(Some("set_brightness"), true);
            row.variant = variant.map(str::to_string);
            let rows = [row];
            assert_eq!(
                number_drag_effect(&rows, 0),
                NumberDragEffect::Apply,
                "variant={variant:?}"
            );
            assert_eq!(
                number_finish_plan(&rows, 0),
                NumberFinishPlan::Live,
                "variant={variant:?}"
            );
        }
    }

    #[test]
    fn compact_values_reuse_contract_placeholders_and_field_units() {
        let placeholder_cases = [
            ("value", Some("hint"), "value"),
            ("", Some("hint"), "hint"),
            ("", None, "Empty"),
        ];
        for (value, placeholder, expected) in placeholder_cases {
            assert_eq!(text_or_placeholder(value, placeholder), expected);
        }

        let unit_cases = [
            ("width_percent", Some("%")),
            ("padding_px", Some("px")),
            ("preview_pixels", Some("px")),
            ("onset_ms", Some("ms")),
            ("retry_seconds", Some("s")),
            ("count", None),
        ];
        for (field, expected) in unit_cases {
            assert_eq!(field_id_unit(field), expected, "field: {field}");
        }
    }

    #[test]
    fn a_declared_unit_wins_over_the_field_id_suffix() {
        let mut row = number_row(None, false);
        assert_eq!(number_unit(&row), None);
        row.id = "delay_ms".into();
        assert_eq!(number_unit(&row), Some("ms".into()));
        if let RowControl::Number { unit, .. } = &mut row.control {
            *unit = Some("/s".into());
        }
        assert_eq!(number_unit(&row), Some("/s".into()));
    }

    #[test]
    fn parsed_color_accepts_six_digit_hex_with_optional_hash() {
        let cases = [
            ("#202322", Some(0x202322)),
            ("202322", Some(0x202322)),
            (" #ffffff ", Some(0xffffff)),
            ("AABBCC", Some(0xaabbcc)),
            ("#fff", None),
            ("#2023221", None),
            ("20232g", None),
            ("", None),
        ];
        for (text, expected) in cases {
            assert_eq!(parsed_color(text), expected, "text: {text:?}");
        }
    }

    #[test]
    fn down_then_up_within_phantom_window_moves_list_selection_once() {
        let mut guard = PhantomNavGuard::new();
        let mut list = ScrollList::new(5);

        assert!(!guard.swallow(NavAxis::Vertical, 1.0));
        list.move_down(7);
        list.sync(7);
        assert_eq!(list.selected, 1);

        let swallowed = guard.swallow(NavAxis::Vertical, -1.0);
        assert!(
            swallowed,
            "an up arriving within the phantom window must be swallowed"
        );
        if !swallowed {
            list.move_up();
        }
        list.sync(7);
        assert_eq!(
            list.selected, 1,
            "list selection holds against the phantom up"
        );
    }

    #[test]
    fn theme_override_values_reads_native_and_accent() {
        let values = serde_json::json!({
            "native_theme": "dark",
            "accent": "teal",
            "other": "field",
        });
        let (native, accent) = super::theme_override_values(&values);
        assert_eq!(native, Some("dark"));
        assert_eq!(accent, Some("teal"));
    }

    #[test]
    fn theme_override_values_treats_missing_fields_as_none() {
        let values = serde_json::json!({ "other": "field" });
        let (native, accent) = super::theme_override_values(&values);
        assert_eq!(native, None);
        assert_eq!(accent, None);
    }

    #[test]
    fn inactive_inputs_require_enter_before_control_keys_take_effect() {
        let cases = [
            ("up", None, false, Some(Intent::Up)),
            ("down", None, false, Some(Intent::Down)),
            ("tab", Some("\t"), false, Some(Intent::Tab)),
            ("left", None, false, None),
            ("right", None, false, None),
            ("space", None, false, Some(Intent::Activate)),
            ("5", Some("5"), false, None),
            ("-", Some("-"), false, None),
            (".", Some("."), false, None),
            ("a", Some("a"), false, None),
            ("enter", None, false, Some(Intent::Activate)),
            ("return", None, false, Some(Intent::Activate)),
            ("escape", None, false, Some(Intent::Close)),
            ("enter", None, true, Some(Intent::CommitEdit)),
            ("return", None, true, Some(Intent::CommitEdit)),
            ("escape", None, true, Some(Intent::CancelEdit)),
            ("backspace", None, true, Some(Intent::Backspace)),
            ("a", Some("a"), true, Some(Intent::Insert("a".into()))),
        ];
        for (key, ch, editing, expected) in cases {
            assert_eq!(
                intent(key, ch, editing),
                expected,
                "key {key} editing {editing}"
            );
        }
    }

    #[test]
    fn only_enter_and_space_activate_a_row() {
        assert_eq!(intent("space", None, false), Some(Intent::Activate));
        assert_eq!(intent("enter", None, false), Some(Intent::Activate));
        assert_eq!(intent("right", None, false), None);
        assert_eq!(intent("left", None, false), None);
        assert_eq!(intent("tab", Some("\t"), false), Some(Intent::Tab));
        assert_eq!(
            intent("tab", Some("\t"), true),
            Some(Intent::Insert("\t".into()))
        );
        assert_eq!(
            intent("space", Some(" "), true),
            Some(Intent::Insert(" ".into()))
        );
    }

    #[test]
    fn header_is_redundant_matches_a_single_identical_row_label() {
        assert!(header_is_redundant("Character Rules", &["Character Rules"]));
    }

    #[test]
    fn header_is_redundant_ignores_case_and_padding() {
        assert!(header_is_redundant(
            " character RULES ",
            &["Character Rules"]
        ));
        assert!(header_is_redundant(
            "Character Rules",
            &["  character rules  "]
        ));
    }

    #[test]
    fn header_is_redundant_is_false_for_a_differing_label() {
        assert!(!header_is_redundant("Character Rules", &["Key Remapping"]));
    }

    #[test]
    fn header_is_redundant_is_false_with_more_than_one_row() {
        assert!(!header_is_redundant(
            "Character Rules",
            &["Character Rules", "Key Remapping"]
        ));
    }

    #[test]
    fn header_is_redundant_is_false_without_rows() {
        assert!(!header_is_redundant("Character Rules", &[]));
    }

    pub(super) fn level(selected: usize) -> Level {
        Level {
            rows: Vec::new(),
            sections: Vec::new(),
            selected,
            active_section: None,
            selected_section: 0,
            body_scroll: crate::scroll_list::SelectionScroll::new(),
            active_control: None,
            row_bounds: Vec::new(),
            header: LevelHeader::Root,
            origin_row: None,
            object_array: None,
            display_layout: None,
            list_card: false,
            live_card: false,
            choose: None,
            entries: None,
            form: None,
            question: None,
            list_item: None,
        }
    }

    #[test]
    fn pop_restores_the_parent_level_untouched() {
        let mut parent = level(3);
        parent.rows = rows(&[false, false]);
        parent.sections = vec![source_section("Devices", 0, vec![0, 1])];
        let parent_sections = parent.sections.clone();
        let child = level(7);
        let mut stack = vec![parent, child];
        let popped = pop_level(&mut stack).unwrap();
        assert_eq!(popped.selected, 7);
        assert!(popped.sections.is_empty());
        let root = stack.last().unwrap();
        assert_eq!(root.selected, 3);
        assert_eq!(root.rows.len(), 2);
        assert_eq!(root.sections, parent_sections);
        assert_eq!(stack.len(), 1);
    }

    #[test]
    fn the_root_level_never_pops() {
        let mut stack = vec![level(3)];
        assert!(pop_level(&mut stack).is_none());
        assert_eq!(stack.len(), 1);
        assert_eq!(stack[0].selected, 3);
    }

    #[test]
    fn push_then_pop_is_identity() {
        let mut stack = vec![level(3)];
        push_level(&mut stack, level(9));
        let popped = pop_level(&mut stack).unwrap();
        assert_eq!(popped.selected, 9);
        assert_eq!(stack.len(), 1);
        assert_eq!(stack[0].selected, 3);
    }

    fn gamepad_row() -> Row {
        Row {
            id: "input".into(),
            section_id: None,
            section_label: None,
            label: "Controller Input".into(),
            description: None,
            placeholder: None,
            variant: None,
            config_key: "input".into(),
            default: qol_config::contract::FieldDefault::String(String::new()),
            stream: None,
            action: None,
            visibility: None,
            source: 0,
            control: RowControl::Gamepad {
                query: "controller_input".into(),
                monitor: GamepadMonitor::default(),
            },
        }
    }

    fn qr_row() -> Row {
        Row {
            id: "pair".into(),
            section_id: None,
            section_label: None,
            label: "Pair".into(),
            description: None,
            placeholder: None,
            variant: None,
            config_key: "connection_info".into(),
            default: qol_config::contract::FieldDefault::String(String::new()),
            stream: None,
            action: None,
            visibility: None,
            source: 0,
            control: RowControl::QrCode {
                query: "connection_info".into(),
                value_from: Some("url".into()),
                url: Some("https://example.com/pair".into()),
                modules: vec![true, false, true, false],
                error: None,
            },
        }
    }

    #[test]
    fn a_live_card_level_names_the_row_and_carries_its_control() {
        let level = live_card_level(
            "Controller Input",
            Some("The active controller".into()),
            "input",
            1,
            RowControl::Gamepad {
                query: "controller_input".into(),
                monitor: GamepadMonitor::default(),
            },
            3,
            SettingsDestination::from_static("Controller Input"),
        );
        assert_eq!(
            level.header,
            LevelHeader::Card(SettingsDestination::from_static("Controller Input"))
        );
        assert_eq!(level.origin_row, Some(3));
        assert!(level.live_card);
        assert!(!level.list_card);
        assert_eq!(level.selected, 0);
        assert_eq!(level.sections.len(), 1);
        assert_eq!(level.sections[0].rows, vec![0]);
        assert_eq!(level.rows.len(), 1);
        assert_eq!(level.rows[0].label, "Controller Input");
        assert_eq!(
            level.rows[0].description.as_deref(),
            Some("The active controller")
        );
        let RowControl::Gamepad { query, .. } = &level.rows[0].control else {
            panic!("expected gamepad control on the card");
        };
        assert_eq!(query, "controller_input");
    }

    #[test]
    fn live_card_sync_mirrors_root_gamepad_state_into_the_card() {
        let mut root = vec![gamepad_row()];
        let RowControl::Gamepad { monitor, .. } = &mut root[0].control else {
            panic!("expected gamepad monitor");
        };
        monitor.apply_query(Ok(serde_json::json!({
            "available": true,
            "items": [
                {
                    "name": "alpha",
                    "state": {"mapping": "standard", "buttons": [], "axes": []}
                },
                {
                    "name": "beta",
                    "state": {"mapping": "standard", "buttons": [], "axes": []}
                },
            ],
        })));
        let mut card = live_card_level(
            "Controller Input",
            None,
            "input",
            0,
            RowControl::Gamepad {
                query: "controller_input".into(),
                monitor: GamepadMonitor::default(),
            },
            0,
            SettingsDestination::from_static("Controller Input"),
        );
        live_card_sync(&mut root, &mut card);
        let RowControl::Gamepad {
            monitor: card_monitor,
            ..
        } = &card.rows[0].control
        else {
            panic!("expected card gamepad monitor");
        };
        assert_eq!(
            card_monitor
                .selected()
                .map(|controller| controller.name.as_str()),
            Some("alpha")
        );
        let RowControl::Gamepad {
            monitor: root_monitor,
            ..
        } = &mut root[0].control
        else {
            panic!("expected root gamepad monitor");
        };
        root_monitor.select_next();
        live_card_sync(&mut root, &mut card);
        let RowControl::Gamepad {
            monitor: card_monitor,
            ..
        } = &card.rows[0].control
        else {
            panic!("expected card gamepad monitor");
        };
        assert_eq!(
            card_monitor
                .selected()
                .map(|controller| controller.name.as_str()),
            Some("beta")
        );
    }

    #[test]
    fn live_card_sync_mirrors_root_qr_state_into_the_card() {
        let mut root = vec![qr_row()];
        let mut card = live_card_level(
            "Pair",
            None,
            "connection_info",
            0,
            RowControl::QrCode {
                query: "connection_info".into(),
                value_from: None,
                url: None,
                modules: Vec::new(),
                error: Some("stale".into()),
            },
            0,
            SettingsDestination::from_static("Pair"),
        );
        live_card_sync(&mut root, &mut card);
        let RowControl::QrCode {
            value_from,
            url,
            modules,
            error,
            ..
        } = &card.rows[0].control
        else {
            panic!("expected card qr code row");
        };
        assert_eq!(value_from.as_deref(), Some("url"));
        assert_eq!(url.as_deref(), Some("https://example.com/pair"));
        assert_eq!(modules, &vec![true, false, true, false]);
        assert!(error.is_none());
    }

    #[test]
    fn live_card_sync_back_returns_the_cycled_monitor_to_the_root() {
        let mut root = vec![gamepad_row()];
        let RowControl::Gamepad { monitor, .. } = &mut root[0].control else {
            panic!("expected gamepad monitor");
        };
        monitor.apply_query(Ok(serde_json::json!({
            "available": true,
            "items": [
                {
                    "name": "alpha",
                    "state": {"mapping": "standard", "buttons": [], "axes": []}
                },
                {
                    "name": "beta",
                    "state": {"mapping": "standard", "buttons": [], "axes": []}
                },
            ],
        })));
        let mut card = live_card_level(
            "Controller Input",
            None,
            "input",
            0,
            RowControl::Gamepad {
                query: "controller_input".into(),
                monitor: GamepadMonitor::default(),
            },
            0,
            SettingsDestination::from_static("Controller Input"),
        );
        live_card_sync(&mut root, &mut card);
        let RowControl::Gamepad {
            monitor: card_monitor,
            ..
        } = &mut card.rows[0].control
        else {
            panic!("expected card gamepad monitor");
        };
        card_monitor.select_next();
        live_card_sync_back(&mut root, &card);
        let RowControl::Gamepad {
            monitor: root_monitor,
            ..
        } = &root[0].control
        else {
            panic!("expected root gamepad monitor");
        };
        assert_eq!(
            root_monitor
                .selected()
                .map(|controller| controller.name.as_str()),
            Some("beta")
        );
    }

    #[test]
    fn live_card_sync_back_returns_the_placed_spot_to_the_root() {
        let placed = qol_config::placement::Spot::new(0.25, 0.6);
        let mut root = vec![Row {
            id: "placement".into(),
            label: "Position".into(),
            config_key: "placement".into(),
            control: RowControl::Placement(qol_config::placement::Spot::TOP_RIGHT),
            ..gamepad_row()
        }];
        let mut card = live_card_level(
            "Position",
            None,
            "placement",
            0,
            RowControl::Placement(qol_config::placement::Spot::TOP_RIGHT),
            0,
            SettingsDestination::from_static("Position"),
        );
        card.rows[0].control = RowControl::Placement(placed);
        live_card_sync_back(&mut root, &card);
        let RowControl::Placement(spot) = root[0].control else {
            panic!("expected root placement");
        };
        assert_eq!(spot, placed);
    }

    #[test]
    fn a_fresh_card_selects_the_first_item_or_the_add_row() {
        assert_eq!(super::initial_card_selection(0), 0);
        assert_eq!(super::initial_card_selection(3), 1);
    }

    #[test]
    fn an_entry_summary_spells_out_the_well_display() {
        let state = ObjectArrayState::from_entries(
            None,
            vec![
                (
                    "from_mods".to_string(),
                    qol_config::object_array::ItemFieldKind::Mods,
                ),
                (
                    "to_mods".to_string(),
                    qol_config::object_array::ItemFieldKind::Mods,
                ),
                (
                    "keys".to_string(),
                    qol_config::object_array::ItemFieldKind::StringArray,
                ),
            ],
            vec![Entry {
                key: None,
                fields: Item::from_iter([
                    (
                        "from_mods".to_string(),
                        qol_config::contract::FieldDefault::StringArray(vec!["ctrl".into()]),
                    ),
                    (
                        "to_mods".to_string(),
                        qol_config::contract::FieldDefault::StringArray(vec!["cmd".into()]),
                    ),
                    (
                        "keys".to_string(),
                        qol_config::contract::FieldDefault::StringArray(vec!["c".into()]),
                    ),
                ]),
            }],
        );
        assert_eq!(state.summary(0), "ctrl + c \u{2192} cmd + c");
    }

    #[test]
    fn an_entry_summary_compresses_shared_keys_like_the_well() {
        let state = ObjectArrayState::from_entries(
            None,
            vec![
                (
                    "from_mods".to_string(),
                    qol_config::object_array::ItemFieldKind::Mods,
                ),
                (
                    "to_mods".to_string(),
                    qol_config::object_array::ItemFieldKind::Mods,
                ),
                (
                    "keys".to_string(),
                    qol_config::object_array::ItemFieldKind::StringArray,
                ),
            ],
            vec![Entry {
                key: None,
                fields: Item::from_iter([
                    (
                        "from_mods".to_string(),
                        qol_config::contract::FieldDefault::StringArray(vec!["ctrl".into()]),
                    ),
                    (
                        "to_mods".to_string(),
                        qol_config::contract::FieldDefault::StringArray(vec!["cmd".into()]),
                    ),
                    (
                        "keys".to_string(),
                        qol_config::contract::FieldDefault::StringArray(vec![
                            "c".into(),
                            "v".into(),
                        ]),
                    ),
                ]),
            }],
        );
        assert_eq!(state.summary(0), "ctrl + 2 keys \u{2192} cmd + 2 keys");
    }

    #[test]
    fn escape_prefers_the_filter_over_everything() {
        assert_eq!(escape_step(2, true, true), EscapeStep::CloseFilter);
    }

    #[test]
    fn escape_pops_one_card_before_touching_the_rail() {
        assert_eq!(escape_step(1, false, true), EscapeStep::PopCard);
        assert_eq!(escape_step(2, false, false), EscapeStep::PopCard);
    }

    #[test]
    fn escape_at_the_root_ascends_then_dismisses() {
        assert_eq!(escape_step(0, false, true), EscapeStep::AscendRail);
        assert_eq!(escape_step(0, false, false), EscapeStep::Dismiss);
    }

    #[test]
    fn popping_reclamps_the_parent_cursor() {
        let mut parent = level(9);
        parent.rows = rows(&[false, false]);
        parent.sections = vec![source_section("Devices", 0, vec![0, 1])];
        let mut stack = vec![parent, level(7)];
        pop_level(&mut stack).unwrap();
        let root = stack.last().unwrap();
        let visible = super::filtered_visible_rows(&root.rows, &root.sections, 1, None, 0);
        let selected = clamp_selected(&visible, root.selected);
        assert_eq!(selected, 0);
        assert!(visible.contains(&selected));
    }

    #[test]
    fn a_dropped_group_header_does_not_shift_the_scroll_target() {
        let sections = vec![vec![0usize, 1], vec![2, 3]];
        assert_eq!(
            super::body_child_offset(&sections, &[false, true], 3),
            Some(4)
        );
        assert_eq!(
            super::body_child_offset(&sections, &[true, true], 3),
            Some(5)
        );
    }

    #[test]
    fn the_trail_follows_from_the_window_down_to_the_open_card() {
        assert_eq!(
            crumb_labels(
                "qol settings",
                Some("Key remap".to_string()),
                vec!["Excluded apps".to_string()]
            ),
            vec!["qol settings", "Key remap", "Excluded apps"]
        );
    }

    #[test]
    fn a_crumb_goes_back_to_its_card_and_the_crumbs_above_the_cards_go_to_the_root() {
        let first_card = 2;
        for (index, level) in [(0, 0), (1, 0), (2, 1), (3, 2)] {
            assert_eq!(crumb_level(index, first_card), level, "crumb {index}");
        }
    }

    #[test]
    fn a_single_plugin_panel_does_not_repeat_its_own_name_in_the_trail() {
        assert_eq!(
            crumb_labels("Key remap", Some("Key remap".to_string()), Vec::new()),
            vec!["Key remap"]
        );
    }

    #[test]
    fn transition_policy_decides_animate_snap_or_nothing() {
        let cases = [
            (false, false, None),
            (true, false, None),
            (false, true, Some(TransitionAction::Animate)),
            (true, true, Some(TransitionAction::Snap)),
        ];
        for (in_flight, state_changed, expected) in cases {
            assert_eq!(
                transition_policy(in_flight, state_changed),
                expected,
                "in_flight: {in_flight} state_changed: {state_changed}"
            );
        }
    }

    #[test]
    fn frame_paced_100ms_query_with_16ms_requests_keeps_its_interval() {
        let epoch = std::time::Instant::now();
        let at = |ms: u64| epoch + std::time::Duration::from_millis(ms);
        let interval = std::time::Duration::from_millis(100);
        let mut due = vec![None];
        let mut runs = 0;
        let mut tick = 0u64;
        while tick <= 1000 {
            if !due_query_indices(&due, at(tick)).is_empty() {
                runs += 1;
                due[0] = Some(at(tick) + interval);
            }
            tick += 16;
        }
        assert!(
            (9..=11).contains(&runs),
            "a 100ms query asked every 16ms must run ~10x/sec, ran {runs}"
        );
    }

    #[test]
    fn frame_paced_queries_never_bypass_the_due_gate() {
        let epoch = std::time::Instant::now();
        let at = |ms: u64| epoch + std::time::Duration::from_millis(ms);
        let intervals = [
            std::time::Duration::from_millis(8),
            std::time::Duration::from_millis(100),
            std::time::Duration::from_millis(1000),
        ];
        let mut due = vec![None; 3];
        let mut runs = [0usize; 3];
        let mut tick = 0u64;
        while tick <= 1000 {
            for index in due_query_indices(&due, at(tick)) {
                runs[index] += 1;
                due[index] = Some(at(tick) + intervals[index]);
            }
            tick += 16;
        }
        assert!((57..=66).contains(&runs[0]), "8ms query ran {}x", runs[0]);
        assert!((9..=11).contains(&runs[1]), "100ms query ran {}x", runs[1]);
        assert_eq!(runs[2], 1, "1000ms query ran {}x", runs[2]);
    }

    #[test]
    fn first_request_with_no_due_time_always_runs() {
        let now = std::time::Instant::now();
        assert!(query_is_due(None, now));
        assert_eq!(due_query_indices(&[None], now), vec![0]);
    }

    #[test]
    fn exactly_due_runs_and_one_millisecond_early_does_not() {
        let epoch = std::time::Instant::now();
        let at = |ms: u64| epoch + std::time::Duration::from_millis(ms);
        assert!(query_is_due(Some(at(100)), at(100)));
        assert!(query_is_due(Some(at(100)), at(101)));
        assert!(!query_is_due(Some(at(100)), at(99)));
        assert_eq!(
            due_query_indices(&[Some(at(100))], at(99)),
            Vec::<usize>::new()
        );
        assert_eq!(due_query_indices(&[Some(at(100))], at(100)), vec![0]);
    }

    #[test]
    fn transition_in_flight_window_uses_the_rail_duration() {
        let epoch = std::time::Instant::now();
        let at = |ms: u64| epoch + std::time::Duration::from_millis(ms);
        assert!(!transition_in_flight(None, at(0)));
        assert!(transition_in_flight(Some(epoch), at(0)));
        assert!(transition_in_flight(Some(epoch), at(179)));
        assert!(!transition_in_flight(Some(epoch), at(180)));
        assert!(!transition_in_flight(Some(epoch), at(181)));
    }

    #[test]
    fn transition_tracker_bumps_once_per_burst_and_snaps_while_in_flight() {
        let epoch = std::time::Instant::now();
        let at = |ms: u64| epoch + std::time::Duration::from_millis(ms);
        let mut tracker = TransitionTracker::default();

        tracker.state_changed(true, at(0));
        assert_eq!(tracker.step, 1, "first state change animates");
        assert!(!tracker.snapped);
        assert_eq!(tracker.started, Some(at(0)));

        tracker.state_changed(true, at(60));
        assert_eq!(
            tracker.step, 1,
            "in-flight change must not bump the counter"
        );
        assert!(tracker.snapped);
        assert_eq!(tracker.started, Some(at(0)));

        tracker.state_changed(true, at(120));
        assert_eq!(tracker.step, 1, "in-flight change must not restart");
        assert!(tracker.snapped);

        tracker.state_changed(true, at(300));
        assert_eq!(tracker.step, 2, "change after the window animates again");
        assert!(!tracker.snapped);
        assert_eq!(tracker.started, Some(at(300)));
    }

    #[test]
    fn transition_tracker_ignores_unchanged_state() {
        let mut tracker = TransitionTracker::default();
        tracker.state_changed(false, std::time::Instant::now());
        assert_eq!(tracker.step, 0);
        assert!(!tracker.snapped);
        assert_eq!(tracker.started, None);
    }

    #[test]
    fn height_cache_recomputes_only_when_the_revision_changes() {
        let mut cache = HeightCache::default();
        let computes = std::cell::Cell::new(0);
        let compute = || {
            computes.set(computes.get() + 1);
            128.0
        };
        assert_eq!(cache.value(0, compute), 128.0);
        assert_eq!(cache.value(0, compute), 128.0);
        assert_eq!(computes.get(), 1, "same revision serves the cached height");
        assert_eq!(cache.value(1, compute), 128.0);
        assert_eq!(computes.get(), 2, "new revision recomputes");
        assert_eq!(cache.value(1, compute), 128.0);
        assert_eq!(
            computes.get(),
            2,
            "same revision stays cached after recompute"
        );
    }

    #[test]
    fn list_fit_updates_report_only_unfitted_lists() {
        let mut rows = vec![list_row()];
        let sections = vec![RowSection {
            label: "Section".into(),
            description: None,
            rows: vec![0],
            source: 0,
            device_kind: None,
            page: None,
        }];
        assert_eq!(
            list_fit_updates(&rows, &sections, 0, 720.0),
            Vec::new(),
            "a list already at the fit target is left untouched"
        );
        let RowControl::List { list, .. } = &mut rows[0].control else {
            unreachable!();
        };
        list.max_visible = 3;
        let updates = list_fit_updates(&rows, &sections, 0, 720.0);
        assert_eq!(updates, vec![(0, super::super::rows::LIST_MAX_VISIBLE)]);
        for (index, visible_items) in updates {
            if let RowControl::List { list, .. } = &mut rows[index].control {
                list.max_visible = visible_items;
            }
        }
        assert_eq!(
            list_fit_updates(&rows, &sections, 0, 720.0),
            Vec::new(),
            "applying the updates settles the list"
        );
    }

    #[test]
    fn the_device_column_widens_the_minimum_only_while_it_shows() {
        let base = gpui::size(gpui::px(616.0), gpui::px(300.0));
        assert_eq!(page_min_size(base, false, 1400.0), base);
        assert_eq!(
            page_min_size(base, true, 1400.0),
            gpui::size(
                gpui::px(616.0 + crate::settings_panel::components::DEVICE_LIST_WIDTH),
                gpui::px(300.0)
            )
        );
        assert!(page_min_size(base, false, 1400.0).width < gpui::px(1512.0 / 2.0));
        assert_eq!(page_min_size(base, true, 700.0).width, gpui::px(700.0));
        assert_eq!(page_min_size(base, true, 500.0).width, base.width);
    }

    #[test]
    fn only_a_panel_nobody_sized_or_maximized_refits_to_its_page() {
        let cases = [
            (
                false,
                false,
                600.0,
                724.0,
                true,
                "a panel that follows its page",
            ),
            (
                true,
                false,
                600.0,
                541.0,
                false,
                "a panel window-actions or a drag sized",
            ),
            (false, true, 600.0, 949.0, false, "a maximized panel"),
            (false, false, 600.0, 600.5, false, "native rounding"),
        ];
        for (user_sized, maximized, target, current, expected, note) in cases {
            assert_eq!(
                refits_to_page(user_sized, maximized, target, current),
                expected,
                "{note}"
            );
        }
    }

    #[test]
    fn source_window_height_for_clamps_to_the_height_cap() {
        let rows = vec![list_row(), list_row()];
        let sections = vec![RowSection {
            label: "Section".into(),
            description: None,
            rows: vec![0, 1],
            source: 0,
            device_kind: None,
            page: None,
        }];
        let uncapped = source_window_height_for(&rows, &sections, 0, 720.0);
        assert_eq!(
            source_window_height_for(&rows, &sections, 0, uncapped - 40.0),
            uncapped - 40.0,
            "a cap below the natural height is applied"
        );
        assert!(uncapped <= 720.0);
        let without_sections = source_window_height_for(&rows, &sections, 1, 720.0);
        assert!(
            without_sections > 0.0 && without_sections < uncapped,
            "a source without sections still contributes its floor height"
        );
    }
}

#[cfg(test)]
mod query_state_tests {
    use super::{rollup_query_state, RowQueryState};

    fn rollup(states: &[Option<RowQueryState>], polled: bool) -> RowQueryState {
        rollup_query_state(states.iter().map(Option::as_ref), polled)
    }

    /// A row backed by several queries is only as good as its worst one.
    #[test]
    fn the_worst_query_decides_what_the_row_shows() {
        let ready = || Some(RowQueryState::Ready);
        let cases = [
            (vec![ready(), Some(RowQueryState::Loading)], true, "loading"),
            (
                vec![
                    ready(),
                    Some(RowQueryState::Loading),
                    Some(RowQueryState::Unavailable("dead".into())),
                ],
                true,
                "unavailable",
            ),
            (vec![ready(), ready()], true, "ready"),
            (vec![ready(), None], true, "loading"),
            (vec![None, None], true, "loading"),
            (vec![ready(), None], false, "ready"),
            (vec![None, None], false, "idle"),
            (vec![], true, "idle"),
        ];
        for (states, polled, expected) in cases {
            let actual = match rollup(&states, polled) {
                RowQueryState::Idle => "idle",
                RowQueryState::Loading => "loading",
                RowQueryState::Ready => "ready",
                RowQueryState::Unavailable(_) => "unavailable",
                RowQueryState::Absent => "absent",
            };
            assert_eq!(actual, expected, "states: {states:?} polled: {polled}");
        }
    }
}
