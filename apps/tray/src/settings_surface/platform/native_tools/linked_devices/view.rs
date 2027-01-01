use super::super::data::{request_json, REQUEST_TIMEOUT};
use super::keys::{Command, Moment, KEYS};
use super::model::{self, Action, Control, Known, Place, Row, NAME_RULE};
use super::snapshot::{self, Snapshot};
use crate::features::linked_devices::settings::{self, CatalogOperation, Failure, InvitationInfo};
use gpui::prelude::*;
use gpui::{
    div, AnyElement, App, AsyncApp, ClipboardItem, Context, FocusHandle, Focusable, KeyDownEvent,
    Keystroke, Render, WeakEntity, Window,
};
use qol_gpui::deck;
use qol_gpui::kit::kit;
use qol_gpui::list_keys::ListStep;
use qol_gpui::scroll_list::SelectionScroll;
use qol_gpui::settings_panel::components::{
    settings_label_group, settings_page, settings_value_group, RowGround, SettingsTextField,
    SettingsToggle,
};
use qol_gpui::settings_panel::failure::{ACTION_FAILED, LOAD_FAILED};
use qol_gpui::settings_panel::{
    escape_step, settings_action_spinner, settings_action_word, settings_busy_message,
    settings_list, settings_rows, settings_tag, CustomHints, CustomPanelCallback,
    CustomPanelNoticeTone, CustomPanelNotifier, CustomSettingsBreadcrumbs, EscapeStep,
    SettingsDestination, SettingsGroupHeader, SettingsRow,
};
use qol_gpui::text_edit::{self, TextField, TextPress};
use qol_peers::admin::{Request, Response};
use qol_peers::enrollment::ExportedInvitation;
use qol_runtime::local_http::Method;
use qol_runtime::PlatformStateClient;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

const POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(1500);
const CARD_ANIMATION: &str = "linked-devices-card-slide";
const COPIED: &str =
    "Invitation copied. Paste it on the other device, then approve its request here.";
const NOTHING_COPIED: &str = "Copy the invitation on the other device first, then paste it here.";
const NOT_AN_INVITATION: &str = "The clipboard does not hold an invitation. Nothing was sent.";
const LAYER_IDS: [[&str; 4]; 2] = [
    [
        "linked-devices-list",
        "linked-devices-row",
        "linked-devices-spinner",
        "linked-devices-action",
    ],
    [
        "linked-devices-card-list",
        "linked-devices-card-row",
        "linked-devices-card-spinner",
        "linked-devices-card-action",
    ],
];

struct Level {
    place: Place,
    return_to: usize,
    mark: Option<f32>,
    scroll: SelectionScroll,
}

struct Closing {
    level: Level,
    depth: usize,
    selected: usize,
}

#[derive(Clone, Copy)]
struct Layer<'a> {
    depth: usize,
    selected: usize,
    scroll: &'a SelectionScroll,
    live: bool,
    focused: bool,
}

enum Editing {
    None,
    Name,
}

pub(super) struct LinkedDevicesView {
    focus: FocusHandle,
    on_back: CustomPanelCallback,
    notify: CustomPanelNotifier,
    snapshot: Option<Snapshot>,
    catalog: Option<Vec<CatalogOperation>>,
    withheld: Vec<crate::plugins::PluginId>,
    levels: Vec<Level>,
    closing: Option<Closing>,
    transition: deck::Transition,
    body_bounds: deck::BodyBounds,
    row_bounds: deck::RowBounds,
    stopped: bool,
    enabling: bool,
    source: Option<(ExportedInvitation, InvitationInfo)>,
    invitation: Option<Response>,
    pending: bool,
    polling: bool,
    poller: bool,
    selected: usize,
    page_scroll: SelectionScroll,
    sequence: u64,
    editing: Editing,
    field: TextField,
    subscriptions: Vec<gpui::Subscription>,
    refresh_on_focus: bool,
}

impl LinkedDevicesView {
    pub(super) fn new(
        on_back: CustomPanelCallback,
        notify: CustomPanelNotifier,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            focus: cx.focus_handle(),
            on_back,
            notify,
            snapshot: None,
            catalog: None,
            withheld: Vec::new(),
            levels: Vec::new(),
            closing: None,
            transition: deck::Transition::default(),
            body_bounds: Rc::new(Cell::new(None)),
            row_bounds: Rc::new(RefCell::new(HashMap::new())),
            stopped: false,
            enabling: false,
            source: None,
            invitation: None,
            pending: false,
            polling: false,
            poller: false,
            selected: 1,
            page_scroll: SelectionScroll::new(),
            sequence: 0,
            editing: Editing::None,
            field: TextField::new(),
            subscriptions: Vec::new(),
            refresh_on_focus: true,
        }
    }

    fn fail(&self, message: &str, cx: &mut Context<Self>) {
        (self.notify)(CustomPanelNoticeTone::Failure, message.to_owned(), cx);
    }

    fn work(&mut self, request: Option<Request>, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        self.refresh_on_focus = false;
        if matches!(&request, Some(Request::Stop { .. })) {
            self.stopped = true;
        }
        if matches!(
            &request,
            Some(Request::Enrollment {
                request: qol_peers::admin::EnrollmentRequest::CancelInvitation { .. },
            })
        ) {
            self.invitation = None;
        }
        self.pending = true;
        self.sequence = self.sequence.wrapping_add(1);
        let sequence = self.sequence;
        let failed = match request {
            Some(_) => ACTION_FAILED,
            None => LOAD_FAILED,
        };
        let receiver = load(request);
        cx.spawn(move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut cx = cx.clone();
            async move {
                let result = receiver.await;
                let _ = this.update(&mut cx, |view, cx| {
                    view.pending = false;
                    if view.sequence != sequence {
                        cx.notify();
                        return;
                    }
                    match result {
                        Ok((response, snapshot, catalog)) => {
                            view.catalog = catalog;
                            if let Some(next) = view.apply(response, snapshot, cx) {
                                view.work(Some(next), cx);
                            }
                        }
                        Err(_) => view.fail(failed, cx),
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn poll(&mut self, cx: &mut Context<Self>) {
        self.polling = true;
        let sequence = self.sequence;
        let receiver = load(None);
        cx.spawn(move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut cx = cx.clone();
            async move {
                let result = receiver.await;
                let _ = this.update(&mut cx, |view, cx| {
                    view.polling = false;
                    if view.sequence != sequence || view.pending {
                        return;
                    }
                    if let Ok((_, Ok(snapshot), catalog)) = result {
                        view.catalog = catalog.or(view.catalog.take());
                        if let Some(next) = view.apply(Ok(None), Ok(snapshot), cx) {
                            view.work(Some(next), cx);
                        }
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    fn start_polling(&mut self, cx: &mut Context<Self>) {
        if self.poller {
            return;
        }
        self.poller = true;
        cx.spawn(move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut cx = cx.clone();
            async move {
                loop {
                    cx.background_executor().timer(POLL_INTERVAL).await;
                    let alive = this.update(&mut cx, |view, cx| {
                        if !view.pending && !view.polling && matches!(view.editing, Editing::None) {
                            view.poll(cx);
                        }
                    });
                    if alive.is_err() {
                        break;
                    }
                }
            }
        })
        .detach();
    }

    fn apply(
        &mut self,
        response: Result<Option<Response>, Failure>,
        snapshot: Result<Snapshot, Failure>,
        cx: &mut Context<Self>,
    ) -> Option<Request> {
        let mut next = None;
        if let Ok(Some(response @ Response::Invitation { .. })) = &response {
            self.invitation = Some(response.clone());
        }
        if let (Ok(Some(Response::JoinPrepared { transaction, .. })), Some((document, _))) =
            (&response, &self.source)
        {
            if let Ok(current) = &snapshot {
                if let Some(authority) = &current.status.authority {
                    next = Some(Request::Enrollment {
                        request: qol_peers::admin::EnrollmentRequest::Redeem {
                            expected: authority.expected(),
                            transaction: *transaction,
                            document: document.clone(),
                        },
                    });
                }
            }
        }
        match snapshot {
            Ok(snapshot) => {
                if next.is_none()
                    && !self.stopped
                    && !self.enabling
                    && model::wants_enable(&snapshot)
                {
                    self.enabling = true;
                    next = Some(Request::Enable);
                }
                self.snapshot = Some(snapshot);
            }
            Err(error) => {
                log::warn!("Linked devices request failed: {error:?}");
                let failed = match response {
                    Ok(_) => LOAD_FAILED,
                    Err(_) => ACTION_FAILED,
                };
                self.fail(failure_message(&error, failed), cx);
            }
        }
        next
    }

    fn opened(&self, place: Place) -> Option<(String, Vec<Row>)> {
        model::page(
            Known {
                snapshot: self.snapshot.as_ref(),
                catalog: self.catalog.as_deref(),
                withheld: &self.withheld,
                source: self.source.as_ref(),
                invitation: self.invitation.as_ref(),
            },
            place,
        )
    }

    fn open(&mut self, place: Place) {
        self.closing = None;
        self.levels.push(Level {
            place,
            return_to: self.selected,
            mark: deck::row_mark(&self.row_bounds, self.selected, self.body_bounds.get()),
            scroll: SelectionScroll::new(),
        });
        self.selected = 0;
        self.transition.push();
    }

    fn close_to(&mut self, depth: usize) -> Option<Closing> {
        let closing = Closing {
            depth: self.levels.len(),
            selected: self.selected,
            level: self.levels.pop()?,
        };
        let lowest = self.levels.drain(depth.min(self.levels.len())..).next();
        self.selected = lowest.map_or(closing.level.return_to, |level| level.return_to);
        self.scroll().reveal(self.selected);
        Some(closing)
    }

    fn close_vanished(&mut self) {
        let vanished = self
            .levels
            .iter()
            .position(|level| self.opened(level.place).is_none());
        if let Some(depth) = vanished {
            self.close_to(depth);
        }
    }

    fn leave_to(&mut self, depth: usize, cx: &mut Context<Self>) {
        if depth >= self.levels.len() {
            return;
        }
        self.closing = self.close_to(depth);
        self.transition.leave();
        let step = self.transition.step();
        deck::after_transition(cx, move |view, cx| {
            if view.transition.step() == step {
                view.closing = None;
            }
            cx.notify();
        });
    }

    fn leave(&mut self, cx: &mut Context<Self>) {
        self.leave_to(self.levels.len().saturating_sub(1), cx);
    }

    fn sliver_click(cx: &mut Context<Self>) -> deck::SliverClick {
        let view = cx.weak_entity();
        Rc::new(move |depth, _, cx| {
            let _ = view.update(cx, |view, cx| {
                view.leave_to(depth, cx);
                cx.notify();
            });
        })
    }

    fn rows(&self) -> Vec<Row> {
        match self.levels.last() {
            Some(level) => self
                .opened(level.place)
                .map(|(_, rows)| rows)
                .unwrap_or_default(),
            None => model::rows(self.snapshot.as_ref()),
        }
    }

    fn suspend(&mut self, cx: &mut Context<Self>) {
        self.sequence = self.sequence.wrapping_add(1);
        self.refresh_on_focus = true;
        self.enabling = false;
        self.source = None;
        self.invitation = None;
        self.editing = Editing::None;
        self.field.clear();
        cx.notify();
    }

    fn activate(&mut self, action: Action, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        match action {
            Action::Refresh => self.work(None, cx),
            Action::Name => {
                let name = self
                    .snapshot
                    .as_ref()
                    .and_then(|snapshot| snapshot.status.authority.as_ref())
                    .map(|authority| authority.name.clone())
                    .unwrap_or_default();
                self.field.set_text(name);
                self.editing = Editing::Name;
            }
            Action::Toggle(plugin) => {
                match self
                    .withheld
                    .iter()
                    .position(|withheld| *withheld == plugin)
                {
                    Some(index) => {
                        self.withheld.remove(index);
                    }
                    None => self.withheld.push(plugin),
                }
            }
            Action::Open(place) => self.open(place),
            Action::Paste => self.paste(cx),
            Action::Copy => {
                if let Some(Response::Invitation { document, .. }) = &self.invitation {
                    cx.write_to_clipboard(ClipboardItem::new_string(document.expose().to_owned()));
                    (self.notify)(CustomPanelNoticeTone::Success, COPIED.to_owned(), cx);
                }
            }
            Action::Send(request) => {
                let on_device = matches!(
                    self.levels.last().map(|level| level.place),
                    Some(Place::Device(_))
                );
                if on_device && matches!(request, Request::Nearby { .. } | Request::Revoke { .. }) {
                    self.leave(cx);
                }
                self.work(Some(request), cx)
            }
        }
        cx.notify();
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        self.source = None;
        let text = cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .filter(|text| !text.trim().is_empty());
        let Some(text) = text else {
            self.fail(NOTHING_COPIED, cx);
            return;
        };
        let document = ExportedInvitation::from_owned(zeroize::Zeroizing::new(text));
        let result = document.ok().and_then(|document| {
            settings::invitation_info(&document)
                .ok()
                .map(|info| (document, info))
        });
        let Some(source) = result else {
            self.fail(NOT_AN_INVITATION, cx);
            return;
        };
        let expected = self
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.status.authority.as_ref())
            .map(|authority| authority.expected());
        let document = source.0.clone();
        self.source = Some(source);
        if let Some(expected) = expected {
            self.work(
                Some(Request::Enrollment {
                    request: qol_peers::admin::EnrollmentRequest::Prepare { expected, document },
                }),
                cx,
            );
        }
    }

    fn finish_edit(&mut self, cx: &mut Context<Self>) {
        match std::mem::replace(&mut self.editing, Editing::None) {
            Editing::Name => {
                let name = self.field.text().trim().to_owned();
                if !qol_peers::is_valid_name(&name) {
                    self.fail(NAME_RULE, cx);
                    return;
                }
                let expected = self
                    .snapshot
                    .as_ref()
                    .and_then(|snapshot| snapshot.status.authority.as_ref())
                    .map(|authority| authority.expected());
                if let Some(expected) = expected {
                    self.work(Some(Request::Rename { expected, name }), cx);
                }
            }
            Editing::None => {}
        }
    }

    fn navigable(rows: &[Row]) -> Vec<usize> {
        rows.iter()
            .enumerate()
            .filter(|(_, row)| !row.header)
            .map(|(index, _)| index)
            .collect()
    }

    fn move_selection(&mut self, step: ListStep) {
        let rows = self.rows();
        let navigable = Self::navigable(&rows);
        let page = self.scroll().page(navigable.len());
        let Some(next) = step.walk(&navigable, self.selected, page) else {
            return;
        };
        self.selected = next;
        self.scroll().reveal(self.selected);
    }

    fn scroll(&self) -> &SelectionScroll {
        self.levels
            .last()
            .map_or(&self.page_scroll, |level| &level.scroll)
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
        match escape_step(self.levels.len(), false, true) {
            EscapeStep::CloseFilter => {}
            EscapeStep::PopCard => {
                self.leave(cx);
                cx.notify();
            }
            EscapeStep::AscendRail | EscapeStep::Dismiss => {
                self.suspend(cx);
                (self.on_back)(window, cx);
            }
        }
    }

    fn moment(&self) -> Moment {
        match self.editing {
            Editing::Name => Moment::Naming {
                pending: self.pending,
            },
            Editing::None => list_moment(&self.rows(), self.selected, self.pending),
        }
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let now = self.moment();
        match KEYS.action(&event.keystroke, &now) {
            Some(command) => self.obey(command, &event.keystroke, window, cx),
            None if matches!(now, Moment::Naming { .. }) => self.type_name(&event.keystroke, cx),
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
            Command::Activate => self.act(|row| row.action.clone(), cx),
            Command::Remove => self.act(|row| row.remove.clone().map(|(_, action)| action), cx),
            Command::FinishName => self.finish_edit(cx),
            Command::CancelName => {
                self.editing = Editing::None;
                self.field.clear();
            }
            Command::Back => self.escape(window, cx),
        }
    }

    fn act(&mut self, action: fn(&Row) -> Option<Action>, cx: &mut Context<Self>) {
        if let Some(action) = self.rows().get(self.selected).and_then(action) {
            self.activate(action, cx);
        }
    }

    fn type_name(&mut self, keystroke: &Keystroke, cx: &mut Context<Self>) {
        let mut next = self.field.clone();
        text_edit::apply_edit_key(&mut next, keystroke, cx);
        if next.text().len() <= qol_peers::MAX_NAME_BYTES {
            self.field = next;
        }
    }

    fn render_row(
        &self,
        layer: Layer<'_>,
        index: usize,
        row: &Row,
        current_group: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let [_, row_id, spinner_id, action_id] = ids(layer.depth);
        let focused = layer.focused;
        let kit = kit();
        if row.header {
            return SettingsGroupHeader::new(
                row.label.clone(),
                Some(row.detail.clone().into()),
                kit,
            )
            .current(current_group && focused)
            .into_any_element();
        }
        let selected = layer.selected == index;
        let ground = RowGround::of(selected, focused);
        let editing_name = layer.live && selected && matches!(self.editing, Editing::Name);
        let action = row.action.clone();
        let busy = layer.live && selected && self.pending;
        let mut values = settings_value_group();
        if busy && row.control != Control::Chip {
            values = values.child(settings_action_spinner((spinner_id, index), kit));
        }
        values = match &row.control {
            _ if editing_name => values.child(SettingsTextField::live(
                self.field.clone(),
                ground,
                kit,
                cx.listener(|view, press: &TextPress, _, cx| {
                    view.field.press_text(press);
                    cx.notify();
                }),
            )),
            Control::Value(text, tone) => {
                values.child(settings_tag(text.clone(), *tone, ground, kit))
            }
            Control::Toggle(on) => values.child(SettingsToggle::new(*on, ground, kit)),
            Control::Chip => values.children(
                row.verb
                    .filter(|_| !row.opens)
                    .map(|verb| settings_action_word((action_id, index), verb, busy, ground, kit)),
            ),
            Control::None => values,
        };
        SettingsRow::setting((row_id, index), kit)
            .selected(selected, focused)
            .opens(row.opens)
            .only_selects(action.is_none())
            .on_click(cx.listener(move |view, _, _, cx| {
                if !matches!(view.editing, Editing::None) {
                    return;
                }
                view.selected = index;
                if let Some(action) = action.clone() {
                    view.activate(action, cx);
                }
                cx.notify();
            }))
            .child(settings_label_group(
                row.label.clone(),
                Some(row.detail.clone().into()),
                ground,
                kit,
            ))
            .child(values)
            .children(
                layer
                    .live
                    .then(|| deck::bounds_recorder(Rc::clone(&self.row_bounds), index)),
            )
            .into_any_element()
    }

    fn render_list(&self, layer: Layer<'_>, rows: &[Row], cx: &mut Context<Self>) -> AnyElement {
        let total = rows.len();
        let cursor_group = rows
            .get(..=layer.selected.min(total.saturating_sub(1)))
            .and_then(|seen| seen.iter().rposition(|row| row.header));
        let mut children = Vec::with_capacity(total);
        for (index, row) in rows.iter().enumerate() {
            children.push(self.render_row(layer, index, row, cursor_group == Some(index), cx));
        }
        layer
            .scroll
            .scroller(
                ids(layer.depth)[0],
                settings_list(),
                settings_rows(),
                children,
                kit().grounds.pane,
            )
            .into_any_element()
    }

    fn render_deck(&self, rows: &[Row], focused: bool, cx: &mut Context<Self>) -> AnyElement {
        let kit = kit();
        let width = deck::body_width(self.body_bounds.get());
        let depth = self.levels.len();
        let front = settings_page().child(self.render_list(
            Layer {
                depth,
                selected: self.selected,
                scroll: self.scroll(),
                live: true,
                focused,
            },
            rows,
            cx,
        ));
        let leaving = self.closing.as_ref().and_then(|closing| {
            let (_, rows) = self.opened(closing.level.place)?;
            let card = settings_page().child(self.render_list(
                Layer {
                    depth: closing.depth,
                    selected: closing.selected,
                    scroll: &closing.level.scroll,
                    live: false,
                    focused: false,
                },
                &rows,
                cx,
            ));
            Some((card, self.transition.exit(closing.depth, width)))
        });
        if depth > 0 {
            return deck::shell(deck::render(
                kit,
                front,
                deck::DeckFrame {
                    depth,
                    slide: self.transition.entrance(depth, width),
                    closing: leaving,
                    animation_id: CARD_ANIMATION,
                    marks: self.levels.iter().map(|level| level.mark).collect(),
                    on_sliver: Some(Self::sliver_click(cx)),
                },
            ));
        }
        match leaving {
            Some((card, slide)) => deck::shell(deck::reveal(kit, front, card, slide)),
            None => front.into_any_element(),
        }
    }
}

impl CustomSettingsBreadcrumbs for LinkedDevicesView {
    fn settings_breadcrumbs(&self) -> Vec<SettingsDestination> {
        self.levels
            .iter()
            .filter_map(|level| self.opened(level.place))
            .filter_map(|(title, _)| SettingsDestination::new(title).ok())
            .collect()
    }

    fn settings_hints(&self) -> Option<CustomHints> {
        Some(KEYS.settings_hints(&self.moment()))
    }
}

fn list_moment(rows: &[Row], selected: usize, pending: bool) -> Moment {
    let row = rows.get(selected).filter(|_| !pending);
    Moment::List {
        rows: LinkedDevicesView::navigable(rows).len(),
        enter: row
            .filter(|row| row.action.is_some())
            .and_then(|row| row.verb),
        remove: row
            .and_then(|row| row.remove.as_ref())
            .map(|(verb, _)| *verb),
    }
}

impl Focusable for LinkedDevicesView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for LinkedDevicesView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.subscriptions.is_empty() {
            self.subscriptions
                .push(cx.on_blur(&self.focus, window, |view, _, cx| view.suspend(cx)));
            self.subscriptions
                .push(cx.observe_window_activation(window, |view, window, cx| {
                    if !window.is_window_active() {
                        view.suspend(cx);
                    }
                    cx.notify();
                }));
        }
        let focused = self.focus.is_focused(window);
        if self.sequence == 0 && !self.pending {
            self.work(None, cx);
        } else if focused && window.is_window_active() && self.refresh_on_focus && !self.pending {
            self.refresh_on_focus = false;
            self.poll(cx);
        }
        self.start_polling(cx);
        self.close_vanished();
        let rows = self.rows();
        self.sync_selection(&rows);
        let loading = self.snapshot.is_none() && (self.pending || self.polling);
        let body = if loading {
            settings_page()
                .child(settings_busy_message(
                    "linked-devices-loading",
                    "Loading linked devices",
                    kit(),
                ))
                .into_any_element()
        } else {
            self.render_deck(&rows, focused, cx)
        };
        div()
            .id("linked-devices-body")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(deck::body_recorder(Rc::clone(&self.body_bounds)))
            .child(body)
    }
}

fn failure_message(error: &Failure, failed: &'static str) -> &'static str {
    match error {
        Failure::Authority(qol_peers::admin::Error::Authority {
            error: qol_peers::AuthorityError::InvalidName,
        }) => NAME_RULE,
        Failure::Authority(_)
        | Failure::Transport(_)
        | Failure::OutcomeUnknown
        | Failure::Inconsistent => failed,
    }
}

fn ids(depth: usize) -> [&'static str; 4] {
    LAYER_IDS[depth % LAYER_IDS.len()]
}

type Loaded = (
    Result<Option<Response>, Failure>,
    Result<Snapshot, Failure>,
    Option<Vec<CatalogOperation>>,
);

fn load(request: Option<Request>) -> tokio::sync::oneshot::Receiver<Loaded> {
    let (sender, receiver) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        let client = PlatformStateClient::from_env();
        let response = request
            .map(|request| snapshot::request(&client, request))
            .transpose();
        let snapshot = match &response {
            Ok(_) => snapshot::load(&client),
            Err(error) => Err(error.clone()),
        };
        let catalog = request_json::<Vec<CatalogOperation>>(
            Method::Get,
            "/api/peers/catalog",
            None,
            REQUEST_TIMEOUT,
        );
        let _ = sender.send((response, snapshot, catalog.ok()));
    });
    receiver
}

#[cfg(test)]
mod tests {
    use qol_gpui::Word;

    use super::{list_moment, model, Moment};

    #[test]
    fn the_refresh_row_offers_nothing_while_it_loads() {
        let rows = model::rows(None);
        for (pending, enter) in [(false, Some(Word::REFRESH)), (true, None)] {
            assert_eq!(
                list_moment(&rows, 1, pending),
                Moment::List {
                    rows: 1,
                    enter,
                    remove: None,
                },
                "pending: {pending}"
            );
        }
    }
}
