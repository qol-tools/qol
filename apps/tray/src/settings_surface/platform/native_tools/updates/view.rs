use qol_gpui::key::Key;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::prelude::*;
use gpui::*;
use qol_connection_health::Level;
use qol_gpui::deck;
use qol_gpui::kit::kit;
use qol_gpui::kit::Kit;
use qol_gpui::scroll_list::{wheel_steps, ListHeight, ScrollList};
use qol_gpui::settings_panel::components::{
    settings_action_spinner, settings_label, settings_label_group, settings_page,
    settings_value_group, QuestionKey, RowGround, SettingsFeedback, SettingsHint, SettingsQuestion,
    DIMMED_OPACITY,
};
use qol_gpui::settings_panel::{
    adjacent_visible_row, escape_step, intent, settings_action_word, settings_busy_message,
    settings_connection_spinner, settings_description, settings_list, settings_tag, CustomHints,
    CustomPanelCallback, CustomPanelNoticeTone, CustomPanelNotifier, CustomSettingsBreadcrumbs,
    EscapeStep, Intent, SettingsDestination, SettingsGroupHeader, SettingsRow, SettingsValueTone,
    SETTINGS_LIST_GAP,
};
use qol_gpui::surface::SurfaceDismisser;

use super::data;
use super::model::{
    can_check, page, plugin_card_rows, PluginsRow, RowAction, Summary, SummaryDot, TargetRow,
    TargetState, UpdatesSnapshot, ValueTone,
};
use super::pull_request_build::{self, BuildRow, CardRow, Job, TrayAnswer};

const PLUGINS_TITLE: &str = "Installed plugins";
const MAX_VISIBLE: usize = 10;
const CARD_DEPTH: usize = 1;
const CARD_ANIMATION: &str = "updates-card-slide";
const QUESTION_DEPTH: usize = CARD_DEPTH + 1;
const QUESTION_ANIMATION: &str = "updates-question-slide";
const SPINNER_SIZE: f32 = 12.0;
const POLL_INTERVAL: Duration = Duration::from_secs(2);
const POLL_STALE_AFTER: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, PartialEq, Eq)]
enum Selection {
    None,
    Summary,
    Check,
    Host,
    Plugins,
    PullRequestBuild,
}

enum PageRow {
    Header { title: String, detail: &'static str },
    Summary(Summary),
    Check(TargetRow),
    Host(TargetRow),
    Plugins(PluginsRow),
    PullRequestBuild(BuildRow),
}

#[derive(Debug, PartialEq, Eq)]
enum PageTryOutcome {
    Idle,
    Wait,
    AskTray,
    Failed(String),
    Done,
}

fn page_try_outcome(trying: Option<u64>, job: Option<&Job>) -> PageTryOutcome {
    let Some(number) = trying else {
        return PageTryOutcome::Idle;
    };
    match job {
        Some(Job::Getting { number: getting }) if *getting == number => PageTryOutcome::Wait,
        Some(Job::NeedsTray { number: needs }) if *needs == number => PageTryOutcome::AskTray,
        Some(Job::Failed { message }) => PageTryOutcome::Failed(message.clone()),
        _ => PageTryOutcome::Done,
    }
}

struct BuildsCard {
    builds: Option<Result<Vec<qol_conventions::pr_try::ListedBuild>, String>>,
    trying: Option<u64>,
    question: Option<SettingsQuestion<TrayAnswer>>,
}

enum CardKind {
    Builds(BuildsCard),
    Plugins,
}

struct Card {
    kind: CardKind,
    selected: usize,
    list: ScrollList,
    list_height: ListHeight,
}

impl Card {
    fn with(kind: CardKind) -> Self {
        Self {
            kind,
            selected: 0,
            list: ScrollList::new(MAX_VISIBLE),
            list_height: ListHeight::default(),
        }
    }

    fn builds_card() -> Self {
        Self::with(CardKind::Builds(BuildsCard {
            builds: None,
            trying: None,
            question: None,
        }))
    }

    fn plugins_card() -> Self {
        Self::with(CardKind::Plugins)
    }

    fn builds(&self) -> Option<&BuildsCard> {
        match &self.kind {
            CardKind::Builds(builds) => Some(builds),
            CardKind::Plugins => None,
        }
    }

    fn builds_mut(&mut self) -> Option<&mut BuildsCard> {
        match &mut self.kind {
            CardKind::Builds(builds) => Some(builds),
            CardKind::Plugins => None,
        }
    }

    fn question(&self) -> Option<&SettingsQuestion<TrayAnswer>> {
        self.builds().and_then(|builds| builds.question.as_ref())
    }

    fn question_mut(&mut self) -> Option<&mut SettingsQuestion<TrayAnswer>> {
        self.builds_mut()
            .and_then(|builds| builds.question.as_mut())
    }

    fn trying(&self) -> Option<u64> {
        self.builds().and_then(|builds| builds.trying)
    }

    fn ready(&self) -> bool {
        match &self.kind {
            CardKind::Builds(builds) => builds.builds.is_some() && builds.trying.is_none(),
            CardKind::Plugins => true,
        }
    }
}

struct TargetIds {
    row: &'static str,
    spinner: &'static str,
    action: &'static str,
}

const PAGE_TARGET: TargetIds = TargetIds {
    row: "updates-target",
    spinner: "updates-target-spinner",
    action: "updates-target-action",
};

const PLUGIN_TARGET: TargetIds = TargetIds {
    row: "updates-plugin-row",
    spinner: "updates-plugin-spinner",
    action: "updates-plugin-action",
};

fn rows_for(snapshot: &UpdatesSnapshot) -> Vec<PageRow> {
    let model = page(snapshot);
    let mut rows = vec![
        PageRow::Header {
            title: "Status".to_string(),
            detail: "What the last check found.",
        },
        PageRow::Summary(model.summary),
        PageRow::Check(model.check),
        PageRow::Header {
            title: qol_conventions::artifact::TRAY_PACKAGE_NAME.to_string(),
            detail: "The tray itself.",
        },
        PageRow::Host(model.host),
        PageRow::Header {
            title: "Plugins".to_string(),
            detail: "Open to see each one's version.",
        },
        PageRow::Plugins(model.plugins),
    ];
    if snapshot.can_try_pull_requests {
        rows.push(PageRow::Header {
            title: pull_request_build::GROUP.to_string(),
            detail: pull_request_build::GROUP_DETAIL,
        });
        rows.push(PageRow::PullRequestBuild(pull_request_build::row(snapshot)));
    }
    rows
}

impl PageRow {
    fn action(&self) -> Option<&RowAction> {
        match self {
            PageRow::Header { .. } | PageRow::PullRequestBuild(_) | PageRow::Plugins(_) => None,
            PageRow::Summary(summary) => summary.action.as_ref(),
            PageRow::Check(target) | PageRow::Host(target) => target.action.as_ref(),
        }
    }

    fn selection(&self) -> Option<Selection> {
        Some(match self {
            PageRow::Header { .. } => return None,
            PageRow::Summary(_) => Selection::Summary,
            PageRow::Check(_) => Selection::Check,
            PageRow::Host(_) => Selection::Host,
            PageRow::Plugins(_) => Selection::Plugins,
            PageRow::PullRequestBuild(_) => Selection::PullRequestBuild,
        })
    }

    fn action_label(&self) -> Option<&'static str> {
        match self {
            PageRow::Header { .. } => None,
            PageRow::Plugins(_) => Some("open"),
            PageRow::PullRequestBuild(build) => build.opens.then_some("open"),
            PageRow::Summary(summary) => summary.action.as_ref().and(summary.action_label),
            PageRow::Check(target) | PageRow::Host(target) => {
                target.action.as_ref().and(target.action_label)
            }
        }
    }
}

pub(super) struct UpdatesView {
    focus_handle: FocusHandle,
    body_focused: bool,
    dismisser: SurfaceDismisser,
    on_back: Option<CustomPanelCallback>,
    notify: CustomPanelNotifier,
    list: ScrollList,
    list_height: ListHeight,
    selection: Selection,
    selected: usize,
    snapshot: Option<UpdatesSnapshot>,
    visited: BTreeSet<String>,
    pending: bool,
    last_render: Option<Instant>,
    poll_skipped: bool,
    reloading: bool,
    trying: Option<u64>,
    card: Option<Card>,
    closing: Option<Card>,
    question_closing: Option<SettingsQuestion<TrayAnswer>>,
    step: usize,
    motion: Option<deck::Motion>,
    mark: Option<f32>,
    body_bounds: deck::BodyBounds,
    row_bounds: deck::RowBounds,
}

impl UpdatesView {
    pub(super) fn new(
        dismisser: SurfaceDismisser,
        on_back: Option<CustomPanelCallback>,
        notify: CustomPanelNotifier,
        cx: &mut Context<Self>,
    ) -> Self {
        let view = Self {
            focus_handle: cx.focus_handle(),
            body_focused: false,
            dismisser,
            on_back,
            notify,
            list: ScrollList::new(MAX_VISIBLE),
            list_height: ListHeight::default(),
            selection: Selection::None,
            selected: 0,
            snapshot: None,
            visited: BTreeSet::new(),
            pending: false,
            last_render: None,
            poll_skipped: false,
            reloading: false,
            trying: None,
            card: None,
            closing: None,
            question_closing: None,
            step: 0,
            motion: None,
            mark: None,
            body_bounds: Rc::new(Cell::new(None)),
            row_bounds: Rc::new(RefCell::new(HashMap::new())),
        };
        Self::spawn_poll(cx);
        view
    }

    fn spawn_poll(cx: &mut Context<Self>) {
        cx.spawn(|this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut async_cx = cx.clone();
            async move {
                loop {
                    let Ok(due) = this.update(&mut async_cx, |view, _| view.take_poll_tick())
                    else {
                        break;
                    };
                    if due {
                        let result = async_cx.background_spawn(async { data::load() }).await;
                        let alive = this
                            .update(&mut async_cx, |view, cx| {
                                if let Ok(snapshot) = result {
                                    view.apply_snapshot(snapshot, cx);
                                }
                                cx.notify();
                            })
                            .is_ok();
                        if !alive {
                            break;
                        }
                    }
                    async_cx.background_executor().timer(POLL_INTERVAL).await;
                }
            }
        })
        .detach();
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        if self.reloading || self.snapshot.is_none() {
            return;
        }
        self.reloading = true;
        cx.spawn(|this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut async_cx = cx.clone();
            async move {
                let result = async_cx.background_spawn(async { data::load() }).await;
                let _ = this.update(&mut async_cx, |view, cx| {
                    view.reloading = false;
                    if let Ok(snapshot) = result {
                        view.apply_snapshot(snapshot, cx);
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn take_poll_tick(&mut self) -> bool {
        let due = self
            .last_render
            .is_none_or(|last| last.elapsed() < POLL_STALE_AFTER);
        if !due {
            self.poll_skipped = true;
        }
        due
    }

    fn comes_into_view(&self) -> bool {
        self.last_render
            .is_none_or(|last| last.elapsed() >= POLL_STALE_AFTER)
    }

    fn connection(&self) -> Level {
        self.snapshot
            .as_ref()
            .map(|snapshot| snapshot.connection.level)
            .unwrap_or_default()
    }

    fn apply_snapshot(&mut self, snapshot: UpdatesSnapshot, cx: &mut Context<Self>) {
        if self.poll_skipped {
            self.poll_skipped = false;
            self.visited.retain(|id| {
                snapshot
                    .plugins
                    .iter()
                    .any(|plugin| &plugin.id == id && has_update_work(plugin.state))
            });
        }
        self.note_visited(&snapshot);
        self.snapshot = Some(snapshot);
        self.follow_try(cx);
    }

    fn follow_try(&mut self, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        let job = self
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.pull_request_build.clone());
        if self.card.is_none() {
            self.follow_page_try(job.as_ref(), cx);
            return;
        }
        let Some(builds) = self.card.as_mut().and_then(Card::builds_mut) else {
            return;
        };
        if builds.question.as_ref().is_some_and(SettingsQuestion::busy) {
            if !matches!(job, Some(Job::Getting { .. })) {
                self.leave(cx);
            }
            return;
        }
        let Some(number) = builds.trying else {
            return;
        };
        match job {
            Some(Job::Getting { number: getting }) if getting == number => {}
            Some(Job::NeedsTray { number: needs }) if needs == number => {
                builds.trying = None;
                self.open_question(number);
            }
            _ => {
                builds.trying = None;
                self.leave(cx);
            }
        }
    }

    fn follow_page_try(&mut self, job: Option<&Job>, cx: &mut Context<Self>) {
        match page_try_outcome(self.trying, job) {
            PageTryOutcome::Idle | PageTryOutcome::Wait => {}
            PageTryOutcome::AskTray => self.open_card(cx),
            PageTryOutcome::Failed(message) => {
                self.trying = None;
                self.fail(&message, cx);
            }
            PageTryOutcome::Done => self.trying = None,
        }
    }

    fn open_question(&mut self, number: u64) {
        let Some(builds) = self.card.as_mut().and_then(Card::builds_mut) else {
            return;
        };
        builds.question = Some(pull_request_build::restart_question(number));
        self.question_closing = None;
        self.step = self.step.wrapping_add(1);
        self.motion = Some(deck::Motion::Push);
    }

    fn close_question(&mut self, cx: &mut Context<Self>) {
        let Some(question) = self
            .card
            .as_mut()
            .and_then(Card::builds_mut)
            .and_then(|builds| builds.question.take())
        else {
            return;
        };
        self.question_closing = Some(question);
        self.step = self.step.wrapping_add(1);
        self.motion = None;
        deck::after_transition(cx, |view, cx| {
            view.question_closing = None;
            cx.notify();
        });
    }

    fn on_question_key(&mut self, key: &str, key_char: Option<&str>, cx: &mut Context<Self>) {
        let Some(question) = self.card.as_mut().and_then(Card::question_mut) else {
            return;
        };
        match question.on_key(key, key_char) {
            QuestionKey::Answer(answer) => self.answer_question(answer, cx),
            QuestionKey::Back => self.keep_tray(false, cx),
            QuestionKey::Moved | QuestionKey::Held => {}
        }
    }

    fn answer_question(&mut self, answer: TrayAnswer, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        match answer {
            TrayAnswer::Keep => self.keep_tray(true, cx),
            TrayAnswer::Restart => {
                let Some(number) = self.needs_tray() else {
                    self.leave(cx);
                    return;
                };
                if let Some(question) = self.card.as_mut().and_then(Card::question_mut) {
                    question.set_busy(Some(TrayAnswer::Restart));
                }
                self.run_action(RowAction::TryWithTray(number), cx);
            }
        }
    }

    fn keep_tray(&mut self, close: bool, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        let number = self.needs_tray();
        self.run_action(RowAction::KeepTray, cx);
        if close {
            self.leave(cx);
            return;
        }
        self.close_question(cx);
        let Some(number) = number else {
            return;
        };
        let Some(card) = &self.card else {
            return;
        };
        let rows = self.card_rows(card);
        let tried = RowAction::TryPullRequest(number);
        if let Some(index) = rows
            .iter()
            .position(|row| row.action.as_ref() == Some(&tried))
        {
            if let Some(card) = self.card.as_mut() {
                card.selected = index;
                card.list.selected = index;
                card.list.sync(rows.len());
            }
        }
    }

    fn note_visited(&mut self, snapshot: &UpdatesSnapshot) {
        for plugin in &snapshot.plugins {
            if has_update_work(plugin.state) {
                self.visited.insert(plugin.id.clone());
            }
        }
    }

    fn page_rows(&self) -> Vec<PageRow> {
        self.snapshot.as_ref().map(rows_for).unwrap_or_default()
    }

    fn plugin_rows(&self) -> Vec<TargetRow> {
        self.snapshot
            .as_ref()
            .map(|snapshot| plugin_card_rows(snapshot, &self.visited))
            .unwrap_or_default()
    }

    fn card_len(&self, card: &Card) -> usize {
        match &card.kind {
            CardKind::Builds(_) => self.card_rows(card).len(),
            CardKind::Plugins => self.plugin_rows().len(),
        }
    }

    fn needs_tray(&self) -> Option<u64> {
        self.snapshot
            .as_ref()
            .and_then(pull_request_build::needs_tray)
    }

    fn card_rows(&self, card: &Card) -> Vec<CardRow> {
        let trial = self
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.trial.as_ref());
        let Some(loaded) = card.builds() else {
            return Vec::new();
        };
        let builds = match &loaded.builds {
            Some(Ok(builds)) => builds.as_slice(),
            _ => &[],
        };
        pull_request_build::card_rows(builds, trial)
    }

    fn push_card(&mut self, card: Card) {
        self.mark = deck::row_mark(&self.row_bounds, self.selected, self.body_bounds.get());
        self.closing = None;
        self.card = Some(card);
        self.step = self.step.wrapping_add(1);
        self.motion = Some(deck::Motion::Push);
    }

    fn open_plugins_card(&mut self) {
        self.push_card(Card::plugins_card());
    }

    fn open_card(&mut self, cx: &mut Context<Self>) {
        self.trying = None;
        self.push_card(Card::builds_card());
        if let Some(number) = self.needs_tray() {
            self.open_question(number);
        }
        let failed = self.snapshot.as_ref().is_some_and(|snapshot| {
            matches!(snapshot.pull_request_build, Some(Job::Failed { .. }))
        });
        if failed {
            self.run_action(RowAction::KeepTray, cx);
        }
        let step = self.step;
        cx.spawn(move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut async_cx = cx.clone();
            async move {
                let builds = async_cx
                    .background_spawn(async { data::load_builds() })
                    .await
                    .map_err(|error| format!("{error:#}"));
                let _ = this.update(&mut async_cx, |view, cx| {
                    if view.step != step {
                        return;
                    }
                    let Some(mut card) = view.card.take() else {
                        return;
                    };
                    if let Some(loaded) = card.builds_mut() {
                        loaded.builds = Some(builds);
                    }
                    let rows = view.card_rows(&card);
                    let asked =
                        view.needs_tray()
                            .map(RowAction::TryPullRequest)
                            .and_then(|tried| {
                                rows.iter()
                                    .position(|row| row.action.as_ref() == Some(&tried))
                            });
                    card.selected = asked
                        .or_else(|| rows.iter().position(|row| row.running))
                        .unwrap_or(0);
                    card.list.selected = card.selected;
                    card.list.sync(rows.len());
                    view.card = Some(card);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn leave(&mut self, cx: &mut Context<Self>) {
        let Some(mut card) = self.card.take() else {
            return;
        };
        if let Some(builds) = card.builds_mut() {
            builds.question = None;
            builds.trying = None;
        }
        self.question_closing = None;
        self.closing = Some(card);
        self.step = self.step.wrapping_add(1);
        self.motion = None;
        deck::after_transition(cx, |view, cx| {
            view.closing = None;
            cx.notify();
        });
    }

    fn sliver_click(cx: &mut Context<Self>) -> deck::SliverClick {
        let view = cx.weak_entity();
        Rc::new(move |level, _, cx| {
            let _ = view.update(cx, |view, cx| {
                let asking = view
                    .card
                    .as_ref()
                    .is_some_and(|card| card.question().is_some());
                if asking && level >= CARD_DEPTH {
                    view.keep_tray(false, cx);
                } else if asking {
                    view.keep_tray(true, cx);
                } else {
                    view.leave(cx);
                }
                cx.notify();
            });
        })
    }

    fn move_card(&mut self, direction: isize) {
        let Some(card) = &self.card else {
            return;
        };
        let total = self.card_len(card);
        let Some(card) = self.card.as_mut().filter(|card| card.ready() && total > 0) else {
            return;
        };
        let indices = (0..total).collect::<Vec<_>>();
        card.selected = adjacent_visible_row(&indices, card.selected, direction);
        card.list.selected = card.selected;
        card.list.sync(total);
    }

    fn choose(&mut self, cx: &mut Context<Self>) {
        let Some(card) = self.card.as_ref().filter(|card| card.ready()) else {
            return;
        };
        if self.pending {
            return;
        }
        if matches!(card.kind, CardKind::Plugins) {
            self.choose_plugin(cx);
            return;
        }
        let action = self
            .card_rows(card)
            .get(card.selected)
            .and_then(|row| row.action.clone());
        match action {
            Some(RowAction::TryPullRequest(number)) => {
                if let Some(builds) = self.card.as_mut().and_then(Card::builds_mut) {
                    builds.trying = Some(number);
                }
                self.run_action(RowAction::TryPullRequest(number), cx);
            }
            Some(action) => {
                self.run_action(action, cx);
                self.leave(cx);
            }
            None => self.leave(cx),
        }
    }

    fn choose_plugin(&mut self, cx: &mut Context<Self>) {
        let Some(selected) = self.card.as_ref().map(|card| card.selected) else {
            return;
        };
        let action = self
            .plugin_rows()
            .get(selected)
            .and_then(|row| row.action.clone());
        if let Some(action) = action {
            self.run_action(action, cx);
        }
    }

    fn sync_selection(&mut self, rows: &[PageRow]) {
        let navigable = navigable(rows);
        if navigable.is_empty() {
            self.selection = Selection::None;
            self.selected = 0;
            self.list.selected = 0;
            self.list.sync(rows.len());
            return;
        }
        let position = navigable
            .iter()
            .position(|(_, selection)| *selection == self.selection)
            .unwrap_or_else(|| nearest_navigable(&navigable, self.selected));
        self.select_position(&navigable, position, rows.len());
    }

    fn move_selection(&mut self, direction: isize) {
        let rows = self.page_rows();
        let navigable = navigable(&rows);
        if navigable.is_empty() {
            return;
        }
        let indices = navigable
            .iter()
            .map(|(index, _)| *index)
            .collect::<Vec<_>>();
        let next = adjacent_visible_row(&indices, self.selected, direction);
        let position = indices.iter().position(|index| *index == next).unwrap_or(0);
        self.select_position(&navigable, position, rows.len());
    }

    fn select_position(&mut self, navigable: &[(usize, Selection)], position: usize, rows: usize) {
        self.selected = navigable[position].0;
        self.selection = navigable[position].1.clone();
        self.list.selected = self.selected;
        self.list.sync(rows);
    }

    fn select_row(&mut self, index: usize, selection: Selection, cx: &mut Context<Self>) {
        self.selected = index;
        self.selection = selection;
        self.activate(cx);
        cx.notify();
    }

    fn activate(&mut self, cx: &mut Context<Self>) {
        let rows = self.page_rows();
        match rows.get(self.selected) {
            Some(PageRow::PullRequestBuild(build)) => {
                if build.opens {
                    self.open_card(cx);
                }
                return;
            }
            Some(PageRow::Plugins(_)) => {
                self.open_plugins_card();
                return;
            }
            _ => {}
        }
        let Some(action) = rows.get(self.selected).and_then(PageRow::action).cloned() else {
            return;
        };
        if let RowAction::TryPullRequest(number) = action {
            if self.needs_tray() == Some(number) {
                self.open_card(cx);
                return;
            }
            if !self.pending {
                self.trying = Some(number);
            }
        }
        self.run_action(action, cx);
    }

    fn run_action(&mut self, action: RowAction, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        let (name, body) = match &action {
            RowAction::Check => ("check_updates", None),
            RowAction::UpdateAll => ("update_all", None),
            RowAction::StopUpdates => ("stop_updates", None),
            RowAction::Update(id) => ("update", Some(serde_json::json!({ "id": id }).to_string())),
            pull_request => match pull_request_build::action_request(pull_request) {
                Some(request) => request,
                None => return,
            },
        };
        self.pending = true;
        cx.spawn(move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut async_cx = cx.clone();
            async move {
                let result = async_cx
                    .background_spawn(async move { data::action(name, body.as_deref()) })
                    .await;
                match result {
                    Ok(()) => {
                        let snapshot = async_cx.background_spawn(async { data::load() }).await;
                        let _ = this.update(&mut async_cx, |view, cx| {
                            view.pending = false;
                            if let Ok(snapshot) = snapshot {
                                view.apply_snapshot(snapshot, cx);
                            }
                            cx.notify();
                        });
                    }
                    Err(error) => {
                        let message = format!("{error:#}");
                        let _ = this.update(&mut async_cx, |view, cx| {
                            view.pending = false;
                            view.stop_trying();
                            view.fail(&message, cx);
                            cx.notify();
                        });
                    }
                }
            }
        })
        .detach();
    }

    fn stop_trying(&mut self) {
        self.trying = None;
        if let Some(builds) = self.card.as_mut().and_then(Card::builds_mut) {
            builds.trying = None;
            if let Some(question) = builds.question.as_mut() {
                question.set_busy(None);
            }
        }
    }

    fn fail(&self, message: &str, cx: &mut Context<Self>) {
        (self.notify)(CustomPanelNoticeTone::Failure, message.to_string(), cx);
    }

    fn go_back(&self, window: &mut Window, cx: &mut App) {
        if let Some(on_back) = &self.on_back {
            on_back(window, cx);
        } else {
            self.dismisser.dismiss(cx);
        }
    }

    fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match escape_step(
            usize::from(self.card.is_some()),
            false,
            self.on_back.is_some(),
        ) {
            EscapeStep::CloseFilter => {}
            EscapeStep::PopCard => self.leave(cx),
            EscapeStep::AscendRail | EscapeStep::Dismiss => self.go_back(window, cx),
        }
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let key = event.keystroke.key.as_str();
        if self
            .card
            .as_ref()
            .is_some_and(|card| card.question().is_some())
        {
            self.on_question_key(key, event.keystroke.key_char.as_deref(), cx);
            cx.notify();
            return;
        }
        if matches!(key, "escape" | "esc") {
            self.escape(window, cx);
            cx.notify();
            return;
        }
        if self.card.is_some() {
            match intent(key, None, false) {
                Some(Intent::Up) => self.move_card(-1),
                Some(Intent::Down) => self.move_card(1),
                Some(Intent::Activate) => self.choose(cx),
                _ => return,
            }
            cx.notify();
            return;
        }
        if key == "c" && !event.keystroke.modifiers.modified() {
            if self.snapshot.as_ref().is_some_and(can_check) {
                self.run_action(RowAction::Check, cx);
            }
            return;
        }
        match intent(key, None, false) {
            Some(Intent::Up) => self.move_selection(-1),
            Some(Intent::Down) => self.move_selection(1),
            Some(Intent::Activate) => self.activate(cx),
            _ => return,
        }
        cx.notify();
    }

    fn render_body(&self, rows: &[PageRow], cx: &mut Context<Self>) -> AnyElement {
        if self.snapshot.is_none() {
            return settings_busy_message("updates-loading", "Loading updates", kit())
                .into_any_element();
        }
        let kit = kit();
        let width = deck::body_width(self.body_bounds.get());
        if let Some(question) = self.card.as_ref().and_then(Card::question) {
            return deck::shell(deck::render(
                kit,
                self.render_question(question, cx),
                deck::DeckFrame {
                    depth: QUESTION_DEPTH,
                    slide: deck::slide(self.step, self.motion, QUESTION_DEPTH, width),
                    closing: None,
                    animation_id: QUESTION_ANIMATION,
                    marks: vec![self.mark, None],
                    on_sliver: Some(Self::sliver_click(cx)),
                },
            ));
        }
        if let Some(card) = &self.card {
            let closing = self.question_closing.as_ref().map(|question| {
                (
                    self.render_question(question, cx),
                    deck::exit(self.step, QUESTION_DEPTH, width),
                )
            });
            return deck::shell(deck::render(
                kit,
                self.render_card(card, true, cx),
                deck::DeckFrame {
                    depth: CARD_DEPTH,
                    slide: deck::slide(self.step, self.motion, CARD_DEPTH, width),
                    closing,
                    animation_id: CARD_ANIMATION,
                    marks: vec![self.mark],
                    on_sliver: Some(Self::sliver_click(cx)),
                },
            ));
        }
        let page = settings_page().child(self.render_list(rows, cx));
        let Some(leaving) = &self.closing else {
            return page.into_any_element();
        };
        deck::shell(deck::reveal(
            kit,
            page,
            self.render_card(leaving, false, cx),
            deck::exit(self.step, CARD_DEPTH, width),
        ))
    }

    fn render_question(
        &self,
        question: &SettingsQuestion<TrayAnswer>,
        cx: &mut Context<Self>,
    ) -> Div {
        settings_page().child(question.render(
            "updates-question-answer",
            self.body_focused,
            kit(),
            |answer| {
                cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.answer_question(answer, cx);
                    cx.notify();
                })
            },
        ))
    }

    fn render_card(&self, card: &Card, live: bool, cx: &mut Context<Self>) -> Div {
        let kit = kit();
        let page = settings_page();
        let CardKind::Builds(loaded) = &card.kind else {
            return page.child(self.render_card_list(card, live, cx));
        };
        match &loaded.builds {
            None => page.child(settings_busy_message(
                ("updates-card-loading", usize::from(live)),
                "Getting pull requests",
                kit,
            )),
            Some(builds) => page
                .children(
                    builds
                        .as_ref()
                        .err()
                        .map(|message| SettingsFeedback::new(message.clone(), true)),
                )
                .child(self.render_card_list(card, live, cx)),
        }
    }

    fn render_card_list(&self, card: &Card, live: bool, cx: &mut Context<Self>) -> AnyElement {
        let rows = self.card_rows(card);
        let plugins = match card.kind {
            CardKind::Plugins => self.plugin_rows(),
            CardKind::Builds(_) => Vec::new(),
        };
        let focused = live && self.body_focused;
        let total = rows.len() + plugins.len();
        let range = card.list.visible_range(total);
        let mut list = settings_list()
            .id(("updates-card-list", usize::from(live)))
            .on_scroll_wheel(
                cx.listener(|this: &mut Self, event: &ScrollWheelEvent, _, cx| {
                    for step in wheel_steps(&event.delta, qol_theme::HEIGHT_SETTING_ROW) {
                        this.move_card(step);
                    }
                    cx.notify();
                }),
            );
        let getting = card.trying().map(RowAction::TryPullRequest);
        for index in range.clone() {
            let selected = live && card.selected == index;
            if let Some(plugin) = plugins.get(index) {
                list = list.child(self.render_plugin_row(index, plugin, selected, focused, cx));
                continue;
            }
            let spins = live && getting.is_some() && rows[index].action == getting;
            list = list.child(self.render_card_row(
                index,
                &rows[index],
                selected,
                focused,
                card.trying().filter(|_| spins),
                cx,
            ));
        }
        list.child(card.list_height.recorder(cx.weak_entity()))
            .child(kit().scroll_cue(
                ("updates-card-list-bar", usize::from(live)),
                qol_gpui::scrollbar::ScrollSource::window(
                    range.start,
                    range.len(),
                    total,
                    cx.listener(move |view: &mut Self, at: &f32, _, cx| {
                        if let Some(card) = view.card.as_mut() {
                            card.list.seek(*at, total);
                            card.selected = card.list.selected;
                        }
                        cx.notify();
                    }),
                ),
                kit().grounds.pane,
            ))
            .into_any_element()
    }

    fn render_card_row(
        &self,
        index: usize,
        row: &CardRow,
        selected: bool,
        focused: bool,
        getting: Option<u64>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let kit = kit();
        let ground = RowGround::of(selected, focused);
        let detail = match getting {
            Some(number) => Some(pull_request_build::getting(number).into()),
            None => (!row.detail.is_empty()).then(|| row.detail.clone().into()),
        };
        SettingsRow::setting(("updates-card-row", index), kit)
            .selected(selected, focused)
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                if !event.standard_click() {
                    return;
                }
                let Some(card) = this.card.as_mut().filter(|card| card.ready()) else {
                    return;
                };
                card.selected = index;
                this.choose(cx);
                cx.notify();
            }))
            .child(settings_label_group(row.label.clone(), detail, ground, kit))
            .child(
                settings_value_group()
                    .children(getting.map(|_| {
                        settings_action_spinner(("updates-card-spinner", index), kit)
                            .size(px(SPINNER_SIZE))
                    }))
                    .children(
                        row.running.then(|| {
                            settings_tag("running", SettingsValueTone::Muted, ground, kit)
                        }),
                    )
                    .children(row.verb.filter(|_| getting.is_none()).map(|verb| {
                        settings_action_word(
                            ("updates-card-action", index),
                            verb,
                            false,
                            ground,
                            kit,
                        )
                    })),
            )
            .into_any_element()
    }

    fn render_plugin_row(
        &self,
        index: usize,
        target: &TargetRow,
        selected: bool,
        focused: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.target_row(
            &PLUGIN_TARGET,
            index,
            target,
            selected,
            focused,
            cx.listener(move |this, event: &ClickEvent, _, cx| {
                if !event.standard_click() {
                    return;
                }
                if let Some(card) = this.card.as_mut() {
                    card.selected = index;
                    card.list.selected = index;
                }
                this.choose_plugin(cx);
                cx.notify();
            }),
        )
    }

    fn render_plugins(
        &self,
        index: usize,
        plugins: &PluginsRow,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let kit = kit();
        let selected = self.selected == index;
        let ground = RowGround::of(selected, self.body_focused);
        SettingsRow::setting(("updates-plugins", index), kit)
            .selected(selected, self.body_focused)
            .attention(plugins.attention)
            .opens(true)
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                if event.standard_click() {
                    this.select_row(index, Selection::Plugins, cx);
                }
            }))
            .child(settings_label_group(
                PLUGINS_TITLE,
                Some(plugins.description.clone().into()),
                ground,
                kit,
            ))
            .child(
                settings_value_group()
                    .children(plugins.spinner.then(|| {
                        settings_connection_spinner(
                            ("updates-plugins-spinner", index),
                            self.connection(),
                            kit,
                        )
                    }))
                    .child(settings_tag(
                        plugins.value.clone(),
                        value_tone(plugins.tone),
                        ground,
                        kit,
                    )),
            )
            .child(deck::bounds_recorder(Rc::clone(&self.row_bounds), index))
            .into_any_element()
    }

    fn render_build(&self, index: usize, build: &BuildRow, cx: &mut Context<Self>) -> AnyElement {
        let kit = kit();
        let selected = self.selected == index;
        let ground = RowGround::of(selected, self.body_focused);
        SettingsRow::setting(("updates-pull-request-build", index), kit)
            .selected(selected, self.body_focused)
            .attention(build.attention)
            .opens(build.opens)
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                if event.standard_click() {
                    this.select_row(index, Selection::PullRequestBuild, cx);
                }
            }))
            .child(settings_label_group(
                pull_request_build::TITLE,
                Some(build.description.clone().into()),
                ground,
                kit,
            ))
            .child(
                settings_value_group()
                    .children(build.spinner.then(|| {
                        settings_connection_spinner(
                            ("updates-build-spinner", index),
                            self.connection(),
                            kit,
                        )
                    }))
                    .child(settings_tag(
                        build.value.clone(),
                        SettingsValueTone::Normal,
                        ground,
                        kit,
                    )),
            )
            .child(deck::bounds_recorder(Rc::clone(&self.row_bounds), index))
            .into_any_element()
    }

    fn render_list(&self, rows: &[PageRow], cx: &mut Context<Self>) -> AnyElement {
        let total = rows.len();
        let mut list = settings_list()
            .id("updates-list")
            .on_scroll_wheel(
                cx.listener(|this: &mut Self, event: &ScrollWheelEvent, _, cx| {
                    for step in wheel_steps(&event.delta, qol_theme::HEIGHT_SETTING_ROW) {
                        this.move_selection(step);
                    }
                    cx.notify();
                }),
            );
        let cursor_group = self
            .selected
            .checked_add(1)
            .and_then(|end| rows.get(..end))
            .and_then(|seen| {
                seen.iter()
                    .rposition(|row| matches!(row, PageRow::Header { .. }))
            });
        let range = self.list.visible_range(total);
        for index in range.clone() {
            let current = self.body_focused && cursor_group == Some(index);
            list = list.child(self.render_row(index, &rows[index], current, cx));
        }
        list = list.child(self.list_height.recorder(cx.weak_entity()));
        list = list.child(kit().scroll_cue(
            "updates-list-bar",
            qol_gpui::scrollbar::ScrollSource::window(
                range.start,
                range.len(),
                total,
                cx.listener(move |view: &mut Self, at: &f32, _, cx| {
                    view.list.seek(*at, total);
                    let rows = view.page_rows();
                    let navigable = navigable(&rows);
                    if !navigable.is_empty() {
                        let position = nearest_navigable(&navigable, view.list.selected);
                        view.select_position(&navigable, position, rows.len());
                    }
                    cx.notify();
                }),
            ),
            kit().grounds.pane,
        ));
        list.into_any_element()
    }

    fn render_row(
        &self,
        index: usize,
        row: &PageRow,
        current: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let kit = kit();
        match row {
            PageRow::Header { title, detail } => {
                SettingsGroupHeader::new(title.clone(), Some((*detail).into()), kit)
                    .current(current)
                    .into_any_element()
            }
            PageRow::Summary(summary) => self.render_summary(index, summary, cx),
            PageRow::PullRequestBuild(build) => self.render_build(index, build, cx),
            PageRow::Check(target) => self.render_target(index, target, Selection::Check, cx),
            PageRow::Host(target) => self.render_target(index, target, Selection::Host, cx),
            PageRow::Plugins(plugins) => self.render_plugins(index, plugins, cx),
        }
    }

    fn render_summary(
        &self,
        index: usize,
        summary: &Summary,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let kit = kit();
        let ground = RowGround::of(self.selected == index, self.body_focused);
        let row = SettingsRow::setting(("updates-summary", index), kit)
            .selected(self.selected == index, self.body_focused)
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                if event.standard_click() {
                    this.select_row(index, Selection::Summary, cx);
                }
            }));
        let label = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(qol_theme::SPACE_STACK))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(qol_theme::SPACE_INSET))
                    .children(summary.busy.then(|| {
                        settings_connection_spinner(
                            ("updates-summary-spinner", index),
                            self.connection(),
                            kit,
                        )
                    }))
                    .children(summary.dot.map(|dot| summary_dot(dot, kit)))
                    .child(settings_label(summary.label.clone(), kit)),
            )
            .child(settings_description(
                summary.description.clone(),
                ground,
                kit,
            ));
        row.child(label)
            .child(
                settings_value_group().children(summary.action_label.map(|verb| {
                    settings_action_word(
                        ("updates-summary-action", index),
                        verb.to_lowercase(),
                        false,
                        ground,
                        kit,
                    )
                    .when(summary.dimmed(), |control| control.opacity(DIMMED_OPACITY))
                })),
            )
            .into_any_element()
    }

    fn render_target(
        &self,
        index: usize,
        target: &TargetRow,
        selection: Selection,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.target_row(
            &PAGE_TARGET,
            index,
            target,
            self.selected == index,
            self.body_focused,
            cx.listener(move |this, event: &ClickEvent, _, cx| {
                if event.standard_click() {
                    this.select_row(index, selection.clone(), cx);
                }
            }),
        )
    }

    fn target_row(
        &self,
        ids: &TargetIds,
        index: usize,
        target: &TargetRow,
        selected: bool,
        focused: bool,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> AnyElement {
        let kit = kit();
        let ground = RowGround::of(selected, focused);
        let row = SettingsRow::setting((ids.row, index), kit)
            .selected(selected, focused)
            .attention(target.attention)
            .on_click(on_click);
        row.child(settings_label_group(
            target.name.clone(),
            target.description.clone().map(Into::into),
            ground,
            kit,
        ))
        .child(
            settings_value_group()
                .children(target.spinner.then(|| {
                    settings_connection_spinner((ids.spinner, index), self.connection(), kit)
                }))
                .child(settings_tag(
                    target.value.clone(),
                    value_tone(target.tone),
                    ground,
                    kit,
                ))
                .children(target.action_label.map(|verb| {
                    settings_action_word(
                        (ids.action, index),
                        verb.to_lowercase(),
                        false,
                        ground,
                        kit,
                    )
                    .when(target.dimmed(), |control| control.opacity(DIMMED_OPACITY))
                })),
        )
        .into_any_element()
    }
}

impl CustomSettingsBreadcrumbs for UpdatesView {
    fn settings_page_shown(&mut self, cx: &mut Context<Self>) {
        self.reload(cx);
    }

    fn settings_breadcrumbs(&self) -> Vec<SettingsDestination> {
        let Some(card) = &self.card else {
            return Vec::new();
        };
        let (title, asking) = match &card.kind {
            CardKind::Builds(builds) => (
                pull_request_build::TITLE,
                builds
                    .question
                    .as_ref()
                    .map(|question| question.title().as_str()),
            ),
            CardKind::Plugins => (PLUGINS_TITLE, None),
        };
        [Some(title), asking]
            .into_iter()
            .flatten()
            .filter_map(|label| SettingsDestination::new(label).ok())
            .collect()
    }

    fn settings_hints(&self) -> Option<CustomHints> {
        if let Some(question) = self.card.as_ref().and_then(Card::question) {
            return Some(question.hints());
        }
        if let Some(number) = self.card.as_ref().and_then(Card::trying) {
            return Some(CustomHints {
                left: vec![SettingsHint::busy(format!("getting #{number}"))],
                right: vec![SettingsHint::new(Key::ESC, "back")],
            });
        }
        if let Some(card) = &self.card {
            let mut left = Vec::new();
            let verb: Option<String> = match &card.kind {
                CardKind::Builds(builds) => self
                    .card_rows(card)
                    .get(card.selected)
                    .and_then(|row| row.verb)
                    .filter(|_| builds.builds.is_some())
                    .map(str::to_string),
                CardKind::Plugins => self
                    .plugin_rows()
                    .get(card.selected)
                    .filter(|row| row.action.is_some())
                    .and_then(|row| row.action_label)
                    .map(str::to_lowercase),
            };
            if let Some(verb) = verb {
                left.push(SettingsHint::new(Key::ENTER, verb));
            }
            left.push(SettingsHint::new(Key::UP_DOWN, "move"));
            return Some(CustomHints {
                left,
                right: Vec::new(),
            });
        }
        let rows = self.page_rows();
        let mut left = Vec::new();
        let selected = rows.get(self.selected);
        if let Some(label) = selected.and_then(PageRow::action_label) {
            left.push(SettingsHint::new(Key::ENTER, label.to_lowercase()));
        }
        let enter_checks = selected.and_then(PageRow::action) == Some(&RowAction::Check);
        if !enter_checks && self.snapshot.as_ref().is_some_and(can_check) {
            left.push(SettingsHint::new(Key::letter('c'), "check now"));
        }
        left.push(SettingsHint::new(Key::UP_DOWN, "move"));
        Some(CustomHints {
            left,
            right: Vec::new(),
        })
    }
}

impl Focusable for UpdatesView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for UpdatesView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.body_focused = self.focus_handle.is_focused(window);
        if self.comes_into_view() {
            cx.background_spawn(async { super::super::check_updates() })
                .detach();
            self.reload(cx);
        }
        self.last_render = Some(Instant::now());
        let rows = self.page_rows();
        self.sync_selection(&rows);
        self.list
            .fit_to(&self.list_height, rows.len(), SETTINGS_LIST_GAP, |index| {
                row_height(&rows[index])
            });
        if let Some(card) = &self.card {
            let total = self.card_len(card);
            if let Some(card) = self.card.as_mut() {
                if matches!(card.kind, CardKind::Plugins) {
                    card.selected = card.selected.min(total.saturating_sub(1));
                    card.list.selected = card.selected;
                }
                card.list
                    .fit_to(&card.list_height, total, SETTINGS_LIST_GAP, |_| {
                        qol_theme::HEIGHT_SETTING_ROW
                    });
            }
        }
        div()
            .id("qol-native-updates-body")
            .track_focus(&self.focus_handle)
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .overflow_hidden()
            .on_key_down(
                cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    this.on_key(event, window, cx)
                }),
            )
            .child(deck::body_recorder(Rc::clone(&self.body_bounds)))
            .child(
                div()
                    .id("qol-native-updates-content")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(self.render_body(&rows, cx)),
            )
    }
}

fn row_height(row: &PageRow) -> f32 {
    match row {
        PageRow::Header { .. } => SettingsGroupHeader::height_with_detail(),
        PageRow::Summary(_)
        | PageRow::Check(_)
        | PageRow::Host(_)
        | PageRow::Plugins(_)
        | PageRow::PullRequestBuild(_) => qol_theme::HEIGHT_SETTING_ROW,
    }
}

fn has_update_work(state: TargetState) -> bool {
    matches!(
        state,
        TargetState::Available | TargetState::Queued | TargetState::Updating | TargetState::Failed
    )
}

fn navigable(rows: &[PageRow]) -> Vec<(usize, Selection)> {
    rows.iter()
        .enumerate()
        .filter_map(|(index, row)| row.selection().map(|selection| (index, selection)))
        .collect()
}

fn nearest_navigable(navigable: &[(usize, Selection)], index: usize) -> usize {
    navigable
        .iter()
        .position(|(row, _)| *row >= index)
        .unwrap_or_else(|| navigable.len().saturating_sub(1))
}

fn summary_dot(dot: SummaryDot, kit: Kit) -> Div {
    let (tone, halo) = match dot {
        SummaryDot::Danger => (kit.palette.danger, kit.washes.halo_invalid),
        SummaryDot::Warning => (kit.palette.warning, kit.washes.halo_attention),
        SummaryDot::Success => (kit.palette.success, kit.washes.halo_success),
    };
    kit.status_dot(tone, halo.packed())
}

fn value_tone(tone: ValueTone) -> SettingsValueTone {
    match tone {
        ValueTone::Normal => SettingsValueTone::Normal,
        ValueTone::Muted => SettingsValueTone::Muted,
        ValueTone::Attention => SettingsValueTone::Attention,
        ValueTone::Danger => SettingsValueTone::Danger,
        ValueTone::Success => SettingsValueTone::Success,
    }
}

#[cfg(test)]
mod tests {
    use super::super::model::{Summary, TargetRow, TargetState, UpdatesSnapshot, ValueTone};
    use super::{
        has_update_work, navigable, nearest_navigable, page_try_outcome, rows_for, Job, PageRow,
        PageTryOutcome, Selection,
    };

    fn target_json(id: &str, state: &str) -> String {
        format!(
            r#"{{"id":"{id}","name":"{id}","current":"1.0.0","latest":"1.1.0","state":"{state}"}}"#
        )
    }

    fn snapshot_with(states: &[&str], can_try_pull_requests: bool) -> UpdatesSnapshot {
        let plugins = states
            .iter()
            .enumerate()
            .map(|(index, state)| target_json(&format!("plugin-{index}"), state))
            .collect::<Vec<_>>()
            .join(",");
        serde_json::from_str(&format!(
            r#"{{"checking":false,"checks_enabled":true,"running":false,"last_checked_secs":60,"can_try_pull_requests":{can_try_pull_requests},"host":{},"plugins":[{plugins}]}}"#,
            target_json("qol-tray", "up_to_date"),
        ))
        .unwrap()
    }

    fn snapshot(can_try_pull_requests: bool) -> UpdatesSnapshot {
        snapshot_with(&["available", "up_to_date"], can_try_pull_requests)
    }

    #[test]
    fn the_development_rows_follow_the_plugins_only_while_the_flag_is_on() {
        let off = rows_for(&snapshot(false));
        let on = rows_for(&snapshot(true));
        assert_eq!(on.len(), off.len() + 2);
        assert!(matches!(off.last(), Some(PageRow::Plugins(_))));
        assert!(matches!(
            &on[off.len()],
            PageRow::Header { title, .. } if title == "Development"
        ));
        assert!(matches!(on.last(), Some(PageRow::PullRequestBuild(_))));
    }

    fn summary() -> Summary {
        Summary {
            dot: None,
            busy: false,
            label: "Everything is up to date".to_string(),
            description: "No updates are waiting".to_string(),
            action: None,
            action_label: None,
        }
    }

    fn target() -> TargetRow {
        TargetRow {
            id: "qol-tray".to_string(),
            name: "Version".to_string(),
            value: "3.66.1".to_string(),
            tone: ValueTone::Muted,
            description: Some("Updates come from Recompile".to_string()),
            action: None,
            action_label: None,
            attention: false,
            spinner: false,
        }
    }

    #[test]
    fn the_plugins_stay_one_row_however_many_are_installed() {
        for states in [vec![], vec!["available"], vec!["trial"; 23]] {
            let rows = rows_for(&snapshot_with(&states, false));
            let count = rows
                .iter()
                .filter(|row| matches!(row, PageRow::Plugins(_)))
                .count();
            assert_eq!(count, 1, "{} plugins", states.len());
        }
    }

    #[test]
    fn the_plugins_row_navigates_and_opens() {
        let rows = rows_for(&snapshot_with(&["trial"; 23], true));
        let navigable = navigable(&rows);
        assert!(navigable
            .iter()
            .any(|(_, selection)| *selection == Selection::Plugins));
        let row = rows
            .iter()
            .find(|row| matches!(row, PageRow::Plugins(_)))
            .unwrap();
        assert_eq!(row.action_label(), Some("open"));
        assert_eq!(row.action(), None);
    }

    #[test]
    fn only_rows_with_update_work_are_remembered_for_the_visit() {
        let cases = [
            (TargetState::UpToDate, false),
            (TargetState::Unchecked, false),
            (TargetState::DevLinked, false),
            (TargetState::Trial, false),
            (TargetState::Available, true),
            (TargetState::Queued, true),
            (TargetState::Updating, true),
            (TargetState::Failed, true),
        ];
        for (state, expected) in cases {
            assert_eq!(has_update_work(state), expected, "state: {state:?}");
        }
    }

    #[test]
    fn every_row_but_a_header_navigates_even_without_an_action() {
        let rows = vec![
            PageRow::Header {
                title: "Status".to_string(),
                detail: "What the last check found.",
            },
            PageRow::Summary(summary()),
            PageRow::Header {
                title: "qol-tray".to_string(),
                detail: "The tray itself.",
            },
            PageRow::Host(target()),
        ];
        let navigable = navigable(&rows);
        assert_eq!(
            navigable,
            vec![(1, Selection::Summary), (3, Selection::Host)]
        );
    }

    #[test]
    fn a_dimmed_button_shows_but_offers_no_enter_hint() {
        let dimmed = TargetRow {
            action_label: Some("Check now"),
            ..target()
        };
        assert!(dimmed.dimmed());
        assert_eq!(PageRow::Check(dimmed).action_label(), None);
        assert!(!target().dimmed());
    }

    #[test]
    fn nearest_navigable_keeps_the_cursor_close_when_a_row_disappears() {
        let navigable = [
            (2usize, Selection::Summary),
            (5, Selection::Plugins),
            (9, Selection::Host),
        ];
        let cases = [(0, 0), (2, 0), (3, 1), (5, 1), (8, 2), (40, 2)];
        for (index, expected) in cases {
            assert_eq!(
                nearest_navigable(&navigable, index),
                expected,
                "index={index}"
            );
        }
    }

    #[test]
    fn page_try_outcome_tracks_summary_initiated_pr_updates() {
        assert_eq!(
            page_try_outcome(None, Some(&Job::NeedsTray { number: 720 })),
            PageTryOutcome::Idle
        );
        assert_eq!(
            page_try_outcome(Some(720), Some(&Job::Getting { number: 720 })),
            PageTryOutcome::Wait
        );
        assert_eq!(
            page_try_outcome(Some(720), Some(&Job::NeedsTray { number: 720 })),
            PageTryOutcome::AskTray
        );
        assert_eq!(
            page_try_outcome(
                Some(720),
                Some(&Job::Failed {
                    message: "boom".to_string()
                })
            ),
            PageTryOutcome::Failed("boom".to_string())
        );
        assert_eq!(page_try_outcome(Some(720), None), PageTryOutcome::Done);
        assert_eq!(
            page_try_outcome(Some(720), Some(&Job::NeedsTray { number: 999 })),
            PageTryOutcome::Done
        );
    }
}
