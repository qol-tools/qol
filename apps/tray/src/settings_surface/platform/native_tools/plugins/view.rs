use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::prelude::*;
use gpui::{
    canvas, div, AnyElement, App, AsyncApp, Bounds, Context, Div, FocusHandle, Focusable,
    KeyDownEvent, Keystroke, Pixels, Render, Subscription, WeakEntity, Window,
};
use qol_gpui::deck;
use qol_gpui::kit::kit;
use qol_gpui::list_keys::ListStep;
use qol_gpui::scroll_list::SelectionScroll;
use qol_gpui::settings_panel::components::{
    settings_label, settings_label_group, settings_page, settings_value_group, RowGround,
    SettingsTextField,
};
use qol_gpui::settings_panel::{
    escape_step, settings_action_spinner, settings_action_word, settings_busy_message,
    settings_list, settings_rows, settings_tag, CustomHints, CustomPanelCallback,
    CustomPanelNoticeTone, CustomPanelNotifier, CustomSettingsBreadcrumbs, EscapeStep,
    SettingsDestination, SettingsGroupHeader, SettingsRow,
};
use qol_gpui::text_edit::{self, TextField, TextPress};

use qol_runtime::{could_not, CouldNot};

use super::data;
use super::keys::{Command, Moment, KEYS};
use super::model::{self, Enter, Level, NewInstalls, Row, RowAction, RowKind, Snapshot, Visit};

const POLL_INTERVAL: Duration = Duration::from_secs(2);
const POLL_STALE_AFTER: Duration = Duration::from_secs(5);
const SOURCES_DEPTH: usize = 1;
const SOURCES_ANIMATION: &str = "plugins-sources-slide";

pub(super) struct PluginsView {
    focus: FocusHandle,
    on_back: CustomPanelCallback,
    notify: CustomPanelNotifier,
    snapshot: Option<Snapshot>,
    level: Level,
    return_to: usize,
    requested: Vec<String>,
    installs: NewInstalls,
    naming: bool,
    adding: bool,
    field: TextField,
    selected: usize,
    plugins_scroll: SelectionScroll,
    sources_scroll: SelectionScroll,
    last_render: Option<Instant>,
    activation: Option<Subscription>,
    body_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    row_bounds: Rc<RefCell<HashMap<usize, Bounds<Pixels>>>>,
    transition: deck::Transition,
    mark: Option<f32>,
    closing: bool,
}

impl PluginsView {
    pub(super) fn new(
        on_back: CustomPanelCallback,
        notify: CustomPanelNotifier,
        cx: &mut Context<Self>,
    ) -> Self {
        let view = Self {
            focus: cx.focus_handle(),
            on_back,
            notify,
            snapshot: None,
            level: Level::Plugins,
            return_to: 1,
            requested: Vec::new(),
            installs: NewInstalls::default(),
            naming: false,
            adding: false,
            field: TextField::new(),
            selected: 1,
            plugins_scroll: SelectionScroll::new(),
            sources_scroll: SelectionScroll::new(),
            last_render: None,
            activation: None,
            body_bounds: Rc::new(Cell::new(None)),
            row_bounds: Rc::new(RefCell::new(HashMap::new())),
            transition: deck::Transition::default(),
            mark: None,
            closing: false,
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
                                    view.apply_snapshot(snapshot);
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

    fn take_poll_tick(&mut self) -> bool {
        let due = self
            .last_render
            .is_none_or(|last| last.elapsed() < POLL_STALE_AFTER);
        if !due {
            self.installs.forget();
        }
        due
    }

    fn apply_snapshot(&mut self, snapshot: Snapshot) {
        self.installs.observe(&snapshot);
        self.snapshot = Some(snapshot);
    }

    fn watch_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.activation.is_some() {
            return;
        }
        self.installs.watch(window.is_window_active());
        self.activation = Some(cx.observe_window_activation(window, |view, window, cx| {
            view.installs.watch(window.is_window_active());
            cx.notify();
        }));
    }

    fn rows(&self) -> Vec<Row> {
        let Some(snapshot) = &self.snapshot else {
            return Vec::new();
        };
        match self.level {
            Level::Plugins => model::plugin_rows(
                snapshot,
                &Visit {
                    requested: &self.requested,
                    seen: self.installs.ids(),
                },
            ),
            Level::Sources => model::source_rows(snapshot, self.naming),
        }
    }

    fn leaving_rows(&self) -> Vec<Row> {
        self.snapshot
            .as_ref()
            .map(|snapshot| model::source_rows(snapshot, false))
            .unwrap_or_default()
    }

    fn run(&mut self, action: RowAction, cx: &mut Context<Self>) {
        if let RowAction::Install(id) = &action {
            self.requested.push(id.clone());
            self.installs.insert(id.clone());
        }
        cx.spawn(move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut async_cx = cx.clone();
            async move {
                let sent = action.clone();
                let result = async_cx
                    .background_spawn(async move { data::run(&sent) })
                    .await;
                let snapshot = async_cx.background_spawn(async { data::load() }).await;
                let _ = this.update(&mut async_cx, |view, cx| {
                    if let Ok(snapshot) = snapshot {
                        view.apply_snapshot(snapshot);
                    }
                    view.settle(&action, result.is_ok());
                    if let Err(error) = result {
                        view.fail(could_not(action.attempt()).caused_by(&error), cx);
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn settle(&mut self, action: &RowAction, succeeded: bool) {
        match action {
            RowAction::Install(id) => self.requested.retain(|sent| sent != id),
            RowAction::AddSource(_) => {
                self.adding = false;
                if succeeded {
                    self.stop_naming();
                }
            }
            _ => {}
        }
    }

    fn fail(&self, failure: CouldNot, cx: &mut Context<Self>) {
        (self.notify)(CustomPanelNoticeTone::Failure, failure.into(), cx);
    }

    fn activate(&mut self, cx: &mut Context<Self>) {
        let Some((enter, _)) = self
            .rows()
            .get(self.selected)
            .and_then(|row| row.enter.clone())
        else {
            return;
        };
        match enter {
            Enter::OpenSources => self.open_sources(),
            Enter::StartAdd => {
                self.naming = true;
                self.field.clear();
            }
            Enter::CommitAdd => self.commit_source(cx),
            Enter::Run(action) => self.run(action, cx),
        }
    }

    fn delete(&mut self, cx: &mut Context<Self>) {
        if let Some((action, _)) = self
            .rows()
            .get(self.selected)
            .and_then(|row| row.delete.clone())
        {
            self.run(action, cx);
        }
    }

    fn commit_source(&mut self, cx: &mut Context<Self>) {
        if self.adding {
            return;
        }
        self.adding = true;
        let repo = self.field.text().trim().to_owned();
        self.run(RowAction::AddSource(repo), cx);
    }

    fn stop_naming(&mut self) {
        self.naming = false;
        self.field.clear();
    }

    fn open_sources(&mut self) {
        self.mark = self.row_mark(self.selected);
        self.return_to = self.selected;
        self.level = Level::Sources;
        self.selected = 0;
        self.closing = false;
        self.transition.push();
        self.sources_scroll.rewind();
        self.reveal();
    }

    fn leave(&mut self, cx: &mut Context<Self>) {
        self.level = Level::Plugins;
        self.stop_naming();
        self.selected = self.return_to;
        self.transition.leave();
        self.closing = true;
        self.reveal();
        deck::after_transition(cx, |view, cx| {
            view.closing = false;
            cx.notify();
        });
    }

    fn row_mark(&self, index: usize) -> Option<f32> {
        let row = self.row_bounds.borrow().get(&index).copied()?;
        let body = self.body_bounds.get()?;
        Some((row.origin.y + row.size.height / 2.0 - body.origin.y).to_f64() as f32)
    }

    fn body_width(&self) -> f32 {
        self.body_bounds
            .get()
            .map(|bounds| bounds.size.width.to_f64() as f32)
            .unwrap_or(0.0)
    }

    fn sliver_click(cx: &mut Context<Self>) -> deck::SliverClick {
        let view = cx.weak_entity();
        Rc::new(move |_, _, cx| {
            let _ = view.update(cx, |view, cx| {
                if view.level == Level::Sources {
                    view.leave(cx);
                }
                cx.notify();
            });
        })
    }

    fn navigable(rows: &[Row]) -> Vec<usize> {
        rows.iter()
            .enumerate()
            .filter(|(_, row)| row.kind != RowKind::Header)
            .map(|(index, _)| index)
            .collect()
    }

    fn move_selection(&mut self, step: ListStep) {
        let rows = self.rows();
        let navigable = Self::navigable(&rows);
        let page = self.scroll(self.level).page(navigable.len());
        let Some(next) = step.walk(&navigable, self.selected, page) else {
            return;
        };
        self.selected = next;
        self.reveal();
    }

    fn scroll(&self, level: Level) -> &SelectionScroll {
        match level {
            Level::Plugins => &self.plugins_scroll,
            Level::Sources => &self.sources_scroll,
        }
    }

    fn reveal(&self) {
        self.scroll(self.level).reveal(self.selected);
    }

    fn sync_selection(&mut self, rows: &[Row]) {
        let navigable = Self::navigable(rows);
        self.selected = navigable
            .iter()
            .copied()
            .find(|index| *index >= self.selected)
            .or_else(|| navigable.last().copied())
            .unwrap_or(0);
    }

    fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match escape_step(usize::from(self.level == Level::Sources), false, true) {
            EscapeStep::CloseFilter => {}
            EscapeStep::PopCard => self.leave(cx),
            EscapeStep::AscendRail | EscapeStep::Dismiss => (self.on_back)(window, cx),
        }
        cx.notify();
    }

    fn moment(&self) -> Moment {
        if self.naming {
            return Moment::Naming {
                adding: self.adding,
            };
        }
        list_moment(&self.rows(), self.selected)
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        match KEYS.action(&event.keystroke, &self.moment()) {
            Some(command) => self.obey(command, &event.keystroke, window, cx),
            None if self.naming => {
                text_edit::apply_edit_key(&mut self.field, &event.keystroke, cx);
            }
            None => return,
        }
        cx.notify();
    }

    fn obey(
        &mut self,
        command: Command,
        keystroke: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match command {
            Command::Move => {
                if let Some(step) = ListStep::bound(keystroke) {
                    self.move_selection(step);
                }
            }
            Command::Activate => self.activate(cx),
            Command::Delete => self.delete(cx),
            Command::AddSource => self.commit_source(cx),
            Command::CancelName => self.stop_naming(),
            Command::Back => self.escape(window, cx),
        }
    }

    fn render_row(
        &self,
        index: usize,
        row: &Row,
        current_group: bool,
        focused: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let kit = kit();
        if row.kind == RowKind::Header {
            return SettingsGroupHeader::new(
                row.label.clone(),
                row.description.clone().map(Into::into),
                kit,
            )
            .current(current_group && focused)
            .into_any_element();
        }
        let selected = self.selected == index;
        let ground = RowGround::of(selected, focused);
        let on_click = cx.listener(move |view: &mut Self, _, _, cx| {
            if view.naming {
                return;
            }
            view.selected = index;
            view.activate(cx);
            cx.notify();
        });
        if row.kind == RowKind::Add {
            return SettingsRow::add(("plugins-add", index), kit)
                .selected(selected, focused)
                .on_click(on_click)
                .child(settings_label(row.label.clone(), kit))
                .into_any_element();
        }
        let mut values = settings_value_group();
        if row.kind == RowKind::Field {
            values = values
                .children(
                    self.adding
                        .then(|| settings_action_spinner(("plugins-adding", index), kit)),
                )
                .child(SettingsTextField::live(
                    self.field.clone(),
                    ground,
                    kit,
                    cx.listener(|view, press: &TextPress, _, cx| {
                        view.field.press_text(press);
                        cx.notify();
                    }),
                ));
        } else {
            values = values
                .children(
                    row.spinner
                        .then(|| settings_action_spinner(("plugins-spinner", index), kit)),
                )
                .children(
                    row.value
                        .clone()
                        .map(|value| settings_tag(value, row.tone, ground, kit)),
                )
                .children(row.affordance.filter(|_| !row.opens()).map(|verb| {
                    settings_action_word(("plugins-action", index), verb, false, ground, kit)
                }));
        }
        SettingsRow::setting(("plugins-row", index), kit)
            .selected(selected, focused)
            .opens(row.opens())
            .only_selects(row.enter.is_none())
            .on_click(on_click)
            .child(settings_label_group(
                row.label.clone(),
                row.description.clone().map(Into::into),
                ground,
                kit,
            ))
            .child(values)
            .child(bounds_recorder(Rc::clone(&self.row_bounds), index))
            .into_any_element()
    }

    fn render_list(
        &self,
        level: Level,
        rows: &[Row],
        focused: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let total = rows.len();
        let cursor_group = rows
            .get(..=self.selected.min(total.saturating_sub(1)))
            .and_then(|seen| seen.iter().rposition(|row| row.kind == RowKind::Header));
        let children: Vec<AnyElement> = rows
            .iter()
            .enumerate()
            .map(|(index, row)| {
                self.render_row(index, row, cursor_group == Some(index), focused, cx)
            })
            .collect();
        self.scroll(level)
            .scroller(
                list_id(level),
                settings_list(),
                settings_rows(rows.first().is_some_and(|row| row.kind == RowKind::Header)),
                children,
                kit().grounds.pane,
            )
            .into_any_element()
    }
}

fn list_id(level: Level) -> &'static str {
    match level {
        Level::Plugins => "plugins-list",
        Level::Sources => "plugins-sources-list",
    }
}

impl CustomSettingsBreadcrumbs for PluginsView {
    fn settings_breadcrumbs(&self) -> Vec<SettingsDestination> {
        match self.level {
            Level::Plugins => Vec::new(),
            Level::Sources => SettingsDestination::new("sources")
                .ok()
                .into_iter()
                .collect(),
        }
    }

    fn settings_hints(&self) -> Option<CustomHints> {
        Some(KEYS.settings_hints(&self.moment()))
    }
}

fn list_moment(rows: &[Row], selected: usize) -> Moment {
    let row = rows.get(selected);
    Moment::List {
        rows: PluginsView::navigable(rows).len(),
        enter: row
            .and_then(|row| row.enter.as_ref())
            .map(|(_, verb)| *verb),
        delete: row
            .and_then(|row| row.delete.as_ref())
            .map(|(_, verb)| *verb),
    }
}

impl Focusable for PluginsView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for PluginsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.last_render = Some(Instant::now());
        self.watch_window(window, cx);
        let focused = self.focus.is_focused(window);
        let rows = self.rows();
        self.sync_selection(&rows);
        let body = if self.snapshot.is_none() {
            settings_page()
                .child(settings_busy_message(
                    "plugins-loading",
                    "Loading plugins",
                    kit(),
                ))
                .into_any_element()
        } else {
            self.render_body(&rows, focused, cx)
        };
        let bounds = Rc::clone(&self.body_bounds);
        div()
            .id("plugins-body")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .child(
                canvas(
                    move |measured, _, _| bounds.set(Some(measured)),
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .child(body)
    }
}

impl PluginsView {
    fn render_body(&self, rows: &[Row], focused: bool, cx: &mut Context<Self>) -> AnyElement {
        let kit = kit();
        let width = self.body_width();
        let list = settings_page().child(self.render_list(self.level, rows, focused, cx));
        if self.level == Level::Sources {
            return deck_shell(deck::render(
                kit,
                list,
                deck::DeckFrame {
                    depth: SOURCES_DEPTH,
                    slide: self.transition.entrance(SOURCES_DEPTH, width),
                    closing: None,
                    animation_id: SOURCES_ANIMATION,
                    marks: vec![self.mark],
                    on_sliver: Some(Self::sliver_click(cx)),
                },
            ));
        }
        if self.closing {
            let leaving = settings_page().child(self.render_list(
                Level::Sources,
                &self.leaving_rows(),
                false,
                cx,
            ));
            return deck_shell(deck::reveal(
                kit,
                list,
                leaving,
                self.transition.exit(SOURCES_DEPTH, width),
            ));
        }
        list.into_any_element()
    }
}

fn deck_shell(deck: Div) -> AnyElement {
    div()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_row()
        .items_start()
        .child(deck)
        .into_any_element()
}

fn bounds_recorder(store: Rc<RefCell<HashMap<usize, Bounds<Pixels>>>>, index: usize) -> AnyElement {
    canvas(
        move |bounds, _, _| {
            store.borrow_mut().insert(index, bounds);
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
    .into_any_element()
}
