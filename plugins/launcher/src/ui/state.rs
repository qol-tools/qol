use super::feedback::Feedback;
use super::layout::{visible_rows, PREVIEW_ROWS};
use crate::discovery::search::{Fuzziness, SearchMode};
use crate::flow::{FlowEntry, FlowRow, FlowVerdict};
use qol_gpui::list_keys::ListStep;
use qol_gpui::text_edit::{TextField, TextPress};
use qol_plugin_api::launcher_flows::{Badge, FlowDetail, FlowPanel};
use qol_runtime::CouldNot;
use std::time::{Duration, Instant};

const NAV_FAST_WINDOW: Duration = Duration::from_millis(95);
const NAV_DECAY_STEP_FAST: Duration = Duration::from_millis(35);
const NAV_DECAY_STEP_SLOW: Duration = Duration::from_millis(90);
const NAV_MOTION_BASE: u8 = 3;
const NAV_MOTION_MAX: u8 = 5;
const NAV_TRAIL_FADE_OFFSET: u8 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EdgeHit {
    Top,
    Bottom,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NavDirection {
    Up,
    Down,
}

impl NavDirection {
    pub fn of(step: ListStep) -> Self {
        if step.back() {
            Self::Up
        } else {
            Self::Down
        }
    }

    pub fn value(self) -> f64 {
        match self {
            NavDirection::Up => -1.0,
            NavDirection::Down => 1.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NavCues {
    pub decayed_momentum: u8,
    pub previous_selected: Option<usize>,
    pub momentum_signed: i8,
    pub trail_len: usize,
    pub trail_direction: Option<NavDirection>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TrailFocus {
    pub from: f32,
    pub from_index: usize,
    pub to: usize,
    pub seq: u64,
    pub settled: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelItem {
    Open,
    OpenFolder,
    CopyPath,
    CopyName,
}

impl PanelItem {
    pub const ALL: [Self; 4] = [Self::Open, Self::OpenFolder, Self::CopyPath, Self::CopyName];

    pub fn step(self, back: bool) -> Self {
        let at = Self::ALL.iter().position(|item| *item == self).unwrap_or(0);
        let len = Self::ALL.len();
        Self::ALL[(at + if back { len - 1 } else { 1 }) % len]
    }
}

pub struct FlowSession {
    pub epoch: u64,
    pub entry: FlowEntry,
    pub rows: Vec<FlowRow>,
    pub verdict: FlowVerdict,
    pub searched: String,
    pub generation: u64,
    pub pending: bool,
    pub in_flight: bool,
    pub verification_deadline: Option<Instant>,
    pub trail_from: f32,
    pub trail_from_index: usize,
    pub trail_to: usize,
    pub trail_seq: u64,
    pub trail_started: Option<std::time::Instant>,
    pub detail: bool,
    pub status: Option<Badge>,
    pub sheet: bool,
    pub details: std::collections::HashMap<String, FlowDetail>,
    pub asked: std::collections::HashSet<String>,
}

pub struct LauncherState {
    pub mode: SearchMode,
    pub fuzziness: Fuzziness,
    pub query: TextField,
    pub scroll_list: qol_gpui::scroll_list::ScrollList,
    pub flow_scroll: qol_gpui::scroll_list::SelectionScroll,
    pub trail_wheel: f32,
    pub detail_overflows: bool,
    pub previous_selected: Option<usize>,
    pub edge_hit: Option<EdgeHit>,
    pub nav_direction: Option<NavDirection>,
    pub nav_momentum: u8,
    pub nav_decay_step: Duration,
    pub last_nav_at: Option<Instant>,
    pub boost_adjusting: bool,
    pub list_focused: bool,
    pub panel: PanelItem,
    pub launch_error: Option<String>,
    pub flow: Option<FlowSession>,
    pub feedback: Option<Feedback>,
    pub escape_clears_text: bool,
}

impl FlowSession {
    pub fn matches_request(&self, epoch: u64, generation: u64) -> bool {
        self.epoch == epoch && self.generation == generation
    }
}

impl LauncherState {
    pub fn new() -> Self {
        Self {
            mode: SearchMode::Apps,
            fuzziness: Fuzziness::Balanced,
            query: TextField::new(),
            scroll_list: qol_gpui::scroll_list::ScrollList::new(visible_rows(SearchMode::Apps)),
            flow_scroll: qol_gpui::scroll_list::SelectionScroll::new(),
            trail_wheel: 0.0,
            detail_overflows: false,
            previous_selected: None,
            edge_hit: None,
            nav_direction: None,
            nav_momentum: 0,
            nav_decay_step: NAV_DECAY_STEP_SLOW,
            last_nav_at: None,
            boost_adjusting: false,
            list_focused: false,
            panel: PanelItem::Open,
            launch_error: None,
            flow: None,
            feedback: None,
            escape_clears_text: true,
        }
    }

    pub fn enter_flow(&mut self, entry: FlowEntry) {
        static EPOCH: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let preview = entry.panel == FlowPanel::Preview;
        self.flow = Some(FlowSession {
            epoch: EPOCH.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            entry,
            rows: Vec::new(),
            verdict: FlowVerdict::Answered,
            searched: String::new(),
            generation: 0,
            pending: false,
            in_flight: false,
            verification_deadline: None,
            trail_from: 0.0,
            trail_from_index: 0,
            trail_to: 0,
            trail_seq: 0,
            trail_started: None,
            detail: false,
            status: None,
            sheet: false,
            details: Default::default(),
            asked: Default::default(),
        });
        if preview {
            self.scroll_list.max_visible = PREVIEW_ROWS;
        }
        self.trail_wheel = 0.0;
        self.query.clear();
        self.clear_launch_error();
        self.reset_results_position();
    }

    pub fn exit_flow(&mut self) {
        self.flow = None;
        self.scroll_list.max_visible = visible_rows(self.mode);
        self.query.clear();
        self.clear_launch_error();
        self.reset_results_position();
    }

    pub fn flow_trail_focus(&mut self) -> Option<TrailFocus> {
        let selected = self.scroll_list.selected;
        let session = self.flow.as_mut()?;
        if session.trail_to != selected {
            let elapsed = session
                .trail_started
                .map_or(u64::MAX, |start| start.elapsed().as_millis() as u64);
            session.trail_from =
                qol_gpui::trail::motion::position_at(session.trail_from, session.trail_to, elapsed);
            session.trail_from_index = session.trail_to;
            session.trail_to = selected;
            session.trail_seq += 1;
            session.trail_started = Some(std::time::Instant::now());
        }
        let settled = session.trail_started.is_none_or(|start| {
            start.elapsed().as_millis() as u64 >= qol_gpui::trail::motion::SETTLE_MS
        });
        Some(TrailFocus {
            from: session.trail_from,
            from_index: session.trail_from_index,
            to: session.trail_to,
            seq: session.trail_seq,
            settled,
        })
    }

    pub fn open_flow_detail(&mut self) -> bool {
        match self.flow.as_mut() {
            Some(session) if !session.detail => {
                session.detail = true;
                true
            }
            _ => false,
        }
    }

    pub fn close_flow_detail(&mut self) -> bool {
        match self.flow.as_mut() {
            Some(session) if session.detail => {
                session.detail = false;
                true
            }
            _ => false,
        }
    }

    pub fn flow_preview(&self) -> bool {
        self.flow
            .as_ref()
            .is_some_and(|session| session.entry.panel == FlowPanel::Preview)
    }

    pub fn flow_sheet_open(&self) -> bool {
        self.flow.as_ref().is_some_and(|session| session.sheet)
    }

    pub fn toggle_flow_sheet(&mut self) -> bool {
        match self.flow.as_mut() {
            Some(session) if session.sheet || !session.rows.is_empty() => {
                session.sheet = !session.sheet;
                true
            }
            _ => false,
        }
    }

    pub fn flow_detail_open(&self) -> bool {
        self.flow.as_ref().is_some_and(|session| session.detail)
    }

    pub fn flow_result_count(&self) -> usize {
        self.flow
            .as_ref()
            .map(|session| session.rows.len())
            .unwrap_or(0)
    }

    pub fn shown_flow_row_id(&self) -> Option<&str> {
        self.flow
            .as_ref()?
            .rows
            .get(self.scroll_list.selected)?
            .spec
            .id
            .as_deref()
    }

    pub fn want_flow_detail(&mut self) -> Option<String> {
        let id = self.shown_flow_row_id()?.to_string();
        let session = self.flow.as_mut()?;
        session.entry.detail.as_ref()?;
        if session.details.contains_key(&id) || !session.asked.insert(id.clone()) {
            return None;
        }
        Some(id)
    }

    pub fn accept_flow_detail(&mut self, epoch: u64, id: &str, detail: Option<FlowDetail>) -> bool {
        let shown = self.shown_flow_row_id() == Some(id);
        let Some(session) = self.flow.as_mut().filter(|session| session.epoch == epoch) else {
            return false;
        };
        session.asked.remove(id);
        if !shown {
            return false;
        }
        session
            .details
            .insert(id.to_string(), detail.unwrap_or_default());
        true
    }

    pub fn flow_verdict(&self) -> FlowVerdict {
        self.flow
            .as_ref()
            .map(|session| session.verdict)
            .unwrap_or(FlowVerdict::Answered)
    }

    pub fn unmatched(&self, result_count: usize, searchable: bool) -> Option<&str> {
        let typed = self.query.text();
        if result_count > 0 || typed.trim().is_empty() {
            return None;
        }
        let Some(session) = &self.flow else {
            return searchable.then_some(typed);
        };
        let told =
            session.entry.panel == FlowPanel::Preview || session.verdict == FlowVerdict::NoMemory;
        (told && !session.searched.trim().is_empty()).then_some(session.searched.as_str())
    }

    pub fn cycle_mode(&mut self, _reverse: bool) {
        self.set_mode(self.mode.next());
    }

    pub fn set_mode(&mut self, mode: SearchMode) {
        self.mode = mode;
        self.scroll_list.max_visible = visible_rows(mode);
        self.clear_launch_error();
    }

    pub fn increase_fuzziness(&mut self) -> bool {
        let before = self.fuzziness;
        self.fuzziness = self.fuzziness.more();
        self.fuzziness != before
    }

    pub fn decrease_fuzziness(&mut self) -> bool {
        let before = self.fuzziness;
        self.fuzziness = self.fuzziness.less();
        self.fuzziness != before
    }

    pub fn set_launch_error(&mut self, failure: CouldNot) {
        self.launch_error = Some(failure.into());
    }

    pub fn clear_launch_error(&mut self) {
        self.launch_error = None;
    }

    pub fn press_text(&mut self, press: &TextPress) {
        if press.starts() {
            self.list_focused = false;
        }
        self.query.press_text(press);
    }

    pub fn reset_results_position(&mut self) {
        #[cfg(debug_assertions)]
        if self.scroll_list.selected != 0 {
            qol_runtime::probe!(
                "LAUNCHER_SEL_RESET",
                "reason=reset_position was={} q=\"{}\"",
                self.scroll_list.selected,
                self.query.text(),
            );
        }
        self.scroll_list.reset();
        self.flow_scroll.rewind();
        self.list_focused = false;
        self.previous_selected = None;
        self.edge_hit = None;
        self.nav_direction = None;
        self.nav_momentum = 0;
        self.nav_decay_step = NAV_DECAY_STEP_SLOW;
        self.last_nav_at = None;
    }

    pub fn sync_result_window(&mut self, result_count: usize) {
        #[cfg(debug_assertions)]
        let before = self.scroll_list.selected;
        self.scroll_list.sync(result_count);
        #[cfg(debug_assertions)]
        if before != self.scroll_list.selected {
            qol_runtime::probe!(
                "LAUNCHER_SEL_CLAMP",
                "before={} after={} count={} q=\"{}\"",
                before,
                self.scroll_list.selected,
                result_count,
                self.query.text(),
            );
        }
    }

    pub fn take_edge_hit(&mut self) -> Option<EdgeHit> {
        self.edge_hit.take()
    }

    pub fn is_phantom_reversal(&self, direction: NavDirection) -> bool {
        let phantom = qol_gpui::phantom_nav::is_phantom_reversal(
            self.last_nav_at,
            self.nav_direction.map(NavDirection::value),
            direction.value(),
        );
        #[cfg(debug_assertions)]
        if phantom {
            qol_runtime::probe!(
                "LAUNCHER_NAV_PHANTOM",
                "dir={:?} prev={:?} elapsed_ms={} selected={}",
                direction,
                self.nav_direction,
                self.last_nav_at
                    .map(|last| Instant::now().duration_since(last).as_millis())
                    .unwrap_or(0),
                self.scroll_list.selected,
            );
        }
        phantom
    }

    pub fn register_nav(&mut self, direction: NavDirection) {
        let now = Instant::now();
        let fast_repeat = self
            .last_nav_at
            .map(|last| now.duration_since(last) <= NAV_FAST_WINDOW)
            .unwrap_or(false);

        let accelerating = fast_repeat && self.nav_direction == Some(direction);
        self.nav_momentum = if accelerating {
            self.nav_momentum.saturating_add(1).min(NAV_MOTION_MAX)
        } else {
            NAV_MOTION_BASE
        };
        self.nav_decay_step = if accelerating {
            NAV_DECAY_STEP_FAST
        } else {
            NAV_DECAY_STEP_SLOW
        };
        self.nav_direction = Some(direction);
        self.last_nav_at = Some(now);
    }

    pub fn decayed_momentum(&self) -> u8 {
        let Some(last) = self.last_nav_at else {
            return 0;
        };
        let elapsed = Instant::now().duration_since(last);
        let steps = (elapsed.as_millis() / self.nav_decay_step.as_millis()) as u8;
        self.nav_momentum.saturating_sub(steps)
    }

    pub fn next_decay_in(&self) -> Option<Duration> {
        let last = self.last_nav_at?;
        let step = self.nav_decay_step;
        if step.is_zero() {
            return None;
        }
        let elapsed = Instant::now().duration_since(last);
        let steps_done = u32::try_from(elapsed.as_nanos() / step.as_nanos()).ok()?;
        (step * steps_done.checked_add(1)?).checked_sub(elapsed)
    }

    pub fn nav_cues(&self) -> NavCues {
        let decayed_momentum = self.decayed_momentum();
        let momentum_signed = match self.nav_direction {
            Some(NavDirection::Down) => decayed_momentum as i8,
            Some(NavDirection::Up) => -(decayed_momentum as i8),
            None => 0,
        };
        let trail_len = decayed_momentum
            .saturating_sub(NAV_TRAIL_FADE_OFFSET)
            .min(3) as usize;
        let trail_direction = if trail_len > 0 {
            self.nav_direction
        } else {
            None
        };
        let previous_selected = if trail_len > 0 {
            self.previous_selected
        } else {
            None
        };

        NavCues {
            decayed_momentum,
            previous_selected,
            momentum_signed,
            trail_len,
            trail_direction,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cycling_the_mode_with_tab_moves_through_every_mode_and_wraps_around() {
        let mut state = LauncherState::new();
        assert_eq!(state.mode, SearchMode::Apps);

        state.cycle_mode(false);
        assert_eq!(state.mode, SearchMode::Files);
        assert_eq!(state.scroll_list.max_visible, 5);

        state.cycle_mode(false);
        assert_eq!(state.mode, SearchMode::Apps);
    }

    #[test]
    fn panel_steps_wrap_both_ways() {
        assert_eq!(PanelItem::Open.step(false), PanelItem::OpenFolder);
        assert_eq!(PanelItem::CopyName.step(false), PanelItem::Open);
        assert_eq!(PanelItem::Open.step(true), PanelItem::CopyName);
        assert_eq!(PanelItem::CopyPath.step(true), PanelItem::OpenFolder);
    }

    #[test]
    fn slow_single_step_keeps_a_fading_motion_badge_after_trail_drops() {
        let mut state = LauncherState::new();

        state.register_nav(NavDirection::Down);

        let initial = state.nav_cues();
        assert_eq!(initial.momentum_signed, NAV_MOTION_BASE as i8);
        assert_eq!(initial.trail_len, 1);

        state.last_nav_at = Some(Instant::now() - (NAV_DECAY_STEP_SLOW * 2));
        let faded = state.nav_cues();
        assert_eq!(faded.momentum_signed, 1);
        assert_eq!(faded.trail_len, 0);

        state.last_nav_at = Some(Instant::now() - (NAV_DECAY_STEP_SLOW * 3));
        assert_eq!(state.nav_cues().momentum_signed, 0);
    }

    #[test]
    fn repeated_navigation_reaches_extra_motion_color_levels() {
        let mut state = LauncherState::new();

        state.register_nav(NavDirection::Down);
        state.register_nav(NavDirection::Down);
        state.register_nav(NavDirection::Down);

        let cues = state.nav_cues();
        assert_eq!(cues.momentum_signed, NAV_MOTION_MAX as i8);
        assert_eq!(cues.trail_len, 3);
    }

    fn flow_entry(title: &str) -> FlowEntry {
        FlowEntry {
            plugin_id: "qol-memory".to_string(),
            title: title.to_string(),
            prompt: "Ask memory".to_string(),
            query: "rows".to_string(),
            row_actions: Vec::new(),
            icon: None,
            enter: Default::default(),
            panel: Default::default(),
            detail: None,
        }
    }

    #[test]
    fn a_search_without_a_result_is_told_with_its_word() {
        let mut state = LauncherState::new();
        assert_eq!(state.unmatched(0, true), None);
        state.query = TextField::with_text("  ");
        assert_eq!(state.unmatched(0, true), None);
        state.query = TextField::with_text("zzq");
        assert_eq!(state.unmatched(0, true), Some("zzq"));
        assert_eq!(state.unmatched(0, false), None, "nothing is loaded yet");
        assert_eq!(state.unmatched(1, true), None);
    }

    #[test]
    fn a_flow_tells_the_word_it_searched_and_not_the_one_being_typed() {
        let answered = FlowVerdict::Answered;
        let no_memory = FlowVerdict::NoMemory;
        for (panel, verdict, searched, expected) in [
            (FlowPanel::None, answered, "zzq", None),
            (FlowPanel::None, no_memory, "zzq", Some("zzq")),
            (FlowPanel::Preview, answered, "", None),
            (FlowPanel::Preview, answered, "zzq", Some("zzq")),
        ] {
            let mut state = LauncherState::new();
            state.enter_flow(FlowEntry {
                panel,
                ..flow_entry("flow")
            });
            state.query = TextField::with_text("zzqx");
            let session = state.flow.as_mut().unwrap();
            session.verdict = verdict;
            session.searched = searched.to_string();
            assert_eq!(state.unmatched(0, true), expected, "{panel:?} {verdict:?}");
            assert_eq!(state.unmatched(1, true), None);
            state.query.clear();
            assert_eq!(state.unmatched(0, true), None);
        }
    }

    #[test]
    fn a_preview_flow_shows_its_card_window_and_exit_restores_the_mode_window() {
        let mut state = LauncherState::new();
        state.enter_flow(flow_entry("qol memory"));
        assert!(!state.flow_preview());
        assert_eq!(state.scroll_list.max_visible, visible_rows(state.mode));
        state.exit_flow();

        state.enter_flow(FlowEntry {
            panel: FlowPanel::Preview,
            ..flow_entry("Clipboard")
        });
        assert!(state.flow_preview());
        assert_eq!(state.scroll_list.max_visible, PREVIEW_ROWS);
        state.exit_flow();
        assert_eq!(state.scroll_list.max_visible, visible_rows(state.mode));
    }

    #[test]
    fn the_sheet_opens_only_over_a_row_and_always_closes() {
        let mut state = LauncherState::new();
        state.enter_flow(FlowEntry {
            panel: FlowPanel::Preview,
            ..flow_entry("Clipboard")
        });
        assert!(!state.toggle_flow_sheet());
        assert!(!state.flow_sheet_open());

        if let Some(session) = state.flow.as_mut() {
            session.rows.push(FlowRow {
                title: "clip".to_string(),
                subtitle: None,
                copy: None,
                raw: serde_json::json!({}),
                spec: Default::default(),
            });
        }
        assert!(state.toggle_flow_sheet());
        assert!(state.flow_sheet_open());
        if let Some(session) = state.flow.as_mut() {
            session.rows.clear();
        }
        assert!(state.toggle_flow_sheet());
        assert!(!state.flow_sheet_open());
    }

    #[test]
    fn enter_flow_clears_query_and_exit_flow_clears_session() {
        let mut state = LauncherState::new();
        state.query = TextField::with_text("leftover");
        state.set_launch_error(qol_runtime::could_not("open the file"));

        state.enter_flow(flow_entry("qol memory"));
        assert!(state.flow.is_some());
        assert_eq!(state.flow_result_count(), 0);
        assert!(state.query.is_empty());
        assert_eq!(state.query.cursor(), 0);
        assert!(state.launch_error.is_none());
        assert_eq!(state.scroll_list.selected, 0);

        state.query = TextField::with_text("look");
        if let Some(session) = state.flow.as_mut() {
            session.rows.push(FlowRow {
                title: "LookPose".to_string(),
                subtitle: None,
                copy: None,
                raw: serde_json::json!({}),
                spec: Default::default(),
            });
        }
        assert_eq!(state.flow_result_count(), 1);

        state.exit_flow();
        assert!(state.flow.is_none());
        assert_eq!(state.flow_result_count(), 0);
        assert!(state.query.is_empty());
        assert_eq!(state.query.cursor(), 0);
        assert!(state.launch_error.is_none());
        assert_eq!(state.scroll_list.selected, 0);
    }

    #[test]
    fn stale_requests_cannot_match_changed_queries_or_reopened_flows() {
        let mut state = LauncherState::new();
        state.enter_flow(flow_entry("qol memory"));
        let flow = state.flow.as_mut().unwrap();
        let epoch = flow.epoch;
        assert!(flow.matches_request(epoch, 0));
        flow.generation = 1;
        assert!(!flow.matches_request(epoch, 0));
        assert!(flow.matches_request(epoch, 1));
        state.exit_flow();
        state.enter_flow(flow_entry("qol memory"));
        assert!(!state.flow.as_ref().unwrap().matches_request(epoch, 0));
        state = LauncherState::new();
        state.enter_flow(flow_entry("qol memory"));
        assert!(!state.flow.as_ref().unwrap().matches_request(epoch, 0));
    }

    fn trail_fields(focus: Option<TrailFocus>) -> (usize, usize, u64) {
        let focus = focus.expect("flow focus");
        (focus.from_index, focus.to, focus.seq)
    }

    #[test]
    fn flow_trail_focus_starts_at_zero_zero_seq_zero() {
        let mut state = LauncherState::new();
        state.enter_flow(flow_entry("qol memory"));

        assert_eq!(trail_fields(state.flow_trail_focus()), (0, 0, 0));
    }

    #[test]
    fn fresh_flow_trail_focus_is_settled() {
        let mut state = LauncherState::new();
        state.enter_flow(flow_entry("qol memory"));

        let focus = state.flow_trail_focus().expect("flow focus");
        assert!(focus.settled);
    }

    #[test]
    fn focus_right_after_a_move_is_not_settled() {
        let mut state = LauncherState::new();
        state.enter_flow(flow_entry("qol memory"));

        state.scroll_list.selected = 2;
        let focus = state.flow_trail_focus().expect("flow focus");
        assert!(!focus.settled);
    }

    #[test]
    fn flow_trail_focus_follows_selection_and_repeats_stably() {
        let mut state = LauncherState::new();
        state.enter_flow(flow_entry("qol memory"));
        assert_eq!(trail_fields(state.flow_trail_focus()), (0, 0, 0));

        state.scroll_list.selected = 2;
        assert_eq!(trail_fields(state.flow_trail_focus()), (0, 2, 1));
        assert_eq!(trail_fields(state.flow_trail_focus()), (0, 2, 1));
    }

    #[test]
    fn immediate_second_move_departs_from_the_interrupted_head() {
        let mut state = LauncherState::new();
        state.enter_flow(flow_entry("qol memory"));
        state.scroll_list.selected = 2;
        let first = state.flow_trail_focus().expect("flow focus");
        assert_eq!(first.seq, 1);

        state.scroll_list.selected = 5;
        let second = state.flow_trail_focus().expect("flow focus");
        assert_eq!(second.from_index, 2);
        assert_eq!(second.to, 5);
        assert_eq!(second.seq, 2);
        assert!(second.from <= second.from_index as f32);
    }

    #[test]
    fn flow_trail_focus_is_none_without_a_flow() {
        let mut state = LauncherState::new();

        assert_eq!(state.flow_trail_focus(), None);
    }

    #[test]
    fn open_flow_detail_requires_a_flow_and_reports_the_change() {
        let mut state = LauncherState::new();
        assert!(!state.open_flow_detail());
        assert!(!state.flow_detail_open());

        state.enter_flow(flow_entry("qol memory"));
        assert!(state.open_flow_detail());
        assert!(state.flow_detail_open());
    }

    #[test]
    fn close_flow_detail_reports_the_change_and_closes() {
        let mut state = LauncherState::new();
        state.enter_flow(flow_entry("qol memory"));
        assert!(state.open_flow_detail());

        assert!(state.close_flow_detail());
        assert!(!state.flow_detail_open());

        state.exit_flow();
        assert!(!state.close_flow_detail());
        assert!(!state.flow_detail_open());
    }

    #[test]
    fn detail_open_and_close_are_idempotent() {
        let mut state = LauncherState::new();
        state.enter_flow(flow_entry("qol memory"));

        assert!(state.open_flow_detail());
        assert!(!state.open_flow_detail());
        assert!(state.flow_detail_open());

        assert!(state.close_flow_detail());
        assert!(!state.close_flow_detail());
        assert!(!state.flow_detail_open());
    }

    fn detail_flow(ids: &[&str]) -> LauncherState {
        let mut state = LauncherState::new();
        state.enter_flow(FlowEntry {
            panel: FlowPanel::Preview,
            detail: Some("detail".to_string()),
            ..flow_entry("Clipboard")
        });
        if let Some(session) = state.flow.as_mut() {
            session.rows = ids
                .iter()
                .map(|id| FlowRow {
                    title: id.to_string(),
                    subtitle: None,
                    copy: None,
                    raw: serde_json::json!({ "id": id }),
                    spec: qol_plugin_api::launcher_flows::FlowRow {
                        title: id.to_string(),
                        id: Some(id.to_string()),
                        ..Default::default()
                    },
                })
                .collect();
        }
        state
    }

    #[test]
    fn the_shown_row_asks_for_its_detail_once_and_caches_the_answer() {
        let mut state = detail_flow(&["c1", "c2"]);
        let epoch = state.flow.as_ref().unwrap().epoch;
        assert_eq!(state.want_flow_detail().as_deref(), Some("c1"));
        assert_eq!(state.want_flow_detail(), None);

        assert!(state.accept_flow_detail(epoch, "c1", Some(FlowDetail::default())));

        assert!(state.flow.as_ref().unwrap().details.contains_key("c1"));
        assert_eq!(state.want_flow_detail(), None);
        assert!(!state.accept_flow_detail(epoch + 1, "c1", Some(FlowDetail::default())));
    }

    #[test]
    fn a_stale_answer_is_dropped_and_asked_again_when_the_row_returns() {
        let mut state = detail_flow(&["c1", "c2"]);
        let epoch = state.flow.as_ref().unwrap().epoch;
        assert_eq!(state.want_flow_detail().as_deref(), Some("c1"));
        state.scroll_list.selected = 1;
        assert_eq!(state.want_flow_detail().as_deref(), Some("c2"));

        assert!(!state.accept_flow_detail(epoch, "c1", Some(FlowDetail::default())));

        assert!(!state.flow.as_ref().unwrap().details.contains_key("c1"));
        state.scroll_list.selected = 0;
        assert_eq!(state.want_flow_detail().as_deref(), Some("c1"));
    }

    #[test]
    fn a_failed_detail_falls_back_and_flows_without_details_never_ask() {
        let mut state = detail_flow(&["c1"]);
        let epoch = state.flow.as_ref().unwrap().epoch;
        assert_eq!(state.want_flow_detail().as_deref(), Some("c1"));
        assert!(state.accept_flow_detail(epoch, "c1", None));
        let details = &state.flow.as_ref().unwrap().details;
        assert_eq!(details.get("c1"), Some(&FlowDetail::default()));
        assert_eq!(state.want_flow_detail(), None);

        let mut state = detail_flow(&["c1"]);
        if let Some(session) = state.flow.as_mut() {
            session.entry.detail = None;
        }
        assert_eq!(state.want_flow_detail(), None);
    }
}
