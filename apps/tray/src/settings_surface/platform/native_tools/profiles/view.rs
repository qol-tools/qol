use qol_gpui::HintLabel;
use qol_gpui::Word;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use gpui::prelude::*;
use gpui::{
    div, px, AnyElement, App, AsyncApp, ClickEvent, ClipboardItem, Context, Div, FocusHandle,
    Focusable, KeyDownEvent, Keystroke, PathPromptOptions, Render, WeakEntity, Window,
};
use qol_gpui::deck;
use qol_gpui::kit::{kit, Kit};
use qol_gpui::list_keys::ListStep;
use qol_gpui::scroll_list::SelectionScroll;
use qol_gpui::settings_panel::components::{
    settings_label, settings_launch_description, settings_page, settings_tag,
    settings_tagged_label_group, settings_value_group, ChoiceArt, Launch, QuestionKey, RowGround,
    SettingsQuestion, SettingsTextField, SettingsToggle, SettingsValueTone, SettingsWell,
};
use qol_gpui::settings_panel::{
    escape_step, settings_action_spinner, settings_action_word, settings_busy_message,
    settings_description, settings_list, settings_rows, CustomHints, CustomPanelCallback,
    CustomPanelNoticeTone, CustomPanelNotifier, CustomSettingsBreadcrumbs, EscapeStep,
    SettingsDestination, SettingsGroupHeader, SettingsRow,
};
use qol_gpui::text_edit::{self, TextField, TextPress};

use qol_runtime::could_not;

use super::data::{self, Backup, GitHubConnect, Review, Side, Snapshot};
use super::keys::{Command, Moment, KEYS};
use super::model::{self, Action, ChoiceAnswer, Dot, Level, Page, Row, Value};

const POLL_INTERVAL: Duration = Duration::from_secs(2);
const MAX_NAME_BYTES: usize = 64;
const CARD_DEPTH: usize = 1;
const CARD_ANIMATION: &str = "profiles-card-slide";

pub(super) struct ProfilesView {
    focus: FocusHandle,
    on_back: CustomPanelCallback,
    notify: CustomPanelNotifier,
    snapshot: Option<Snapshot>,
    backups: Option<Vec<Backup>>,
    review: Option<Review>,
    picks: Vec<Side>,
    level: Level,
    return_to: usize,
    closing: Option<Level>,
    transition: deck::Transition,
    mark: Option<f32>,
    body_bounds: deck::BodyBounds,
    row_bounds: deck::RowBounds,
    syncing: bool,
    pending: bool,
    note: Option<String>,
    naming: bool,
    field: TextField,
    selected: usize,
    main_scroll: SelectionScroll,
    card_scroll: SelectionScroll,
    polling: bool,
    poller: bool,
    question: SettingsQuestion<ChoiceAnswer>,
    raised: Vec<Level>,
}

impl ProfilesView {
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
            backups: None,
            review: None,
            picks: Vec::new(),
            level: Level::Main,
            return_to: 1,
            closing: None,
            transition: deck::Transition::default(),
            mark: None,
            body_bounds: Rc::new(Cell::new(None)),
            row_bounds: Rc::new(RefCell::new(HashMap::new())),
            syncing: false,
            pending: false,
            note: None,
            naming: false,
            field: TextField::new(),
            selected: 1,
            main_scroll: SelectionScroll::new(),
            card_scroll: SelectionScroll::new(),
            polling: false,
            poller: false,
            question: model::profile_question(),
            raised: Vec::new(),
        }
    }

    fn rows(&self) -> Vec<Row> {
        self.rows_for(self.level)
    }

    fn rows_for(&self, level: Level) -> Vec<Row> {
        let Some(snapshot) = &self.snapshot else {
            return Vec::new();
        };
        let page = Page {
            snapshot,
            syncing: self.syncing,
            note: self.note.as_deref(),
            naming: self.naming,
            now_secs: chrono::Utc::now().timestamp(),
        };
        match level {
            Level::Main => model::main_rows(&page),
            Level::Profiles => model::profile_rows(&page),
            Level::Backups => model::backup_rows(self.backups.as_deref()),
            Level::Review => model::review_rows(self.review.as_ref(), &self.picks),
            Level::Choice => Vec::new(),
        }
    }

    fn accept(&mut self, snapshot: Snapshot, cx: &mut Context<Self>) {
        let card = model::card_to_raise(&snapshot.sync, self.level, &self.raised);
        self.snapshot = Some(snapshot);
        let Some(card) = card else {
            return;
        };
        self.raised.push(card);
        match card {
            Level::Choice => {
                self.question = model::profile_question();
                self.enter(Level::Choice, 0);
                Self::record_choice(false, cx);
            }
            Level::Profiles => self.open_profiles(),
            Level::Main | Level::Backups | Level::Review => {}
        }
    }

    fn record_choice(made: bool, cx: &mut Context<Self>) {
        cx.background_spawn(async move {
            if let Err(error) = data::record_choice(made) {
                log::warn!("Failed to record the profile choice: {error:#}");
            }
        })
        .detach();
    }

    fn open_profiles(&mut self) {
        let active = self
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.profiles.iter().position(|profile| profile.active))
            .unwrap_or(0);
        self.enter(Level::Profiles, active + 1);
    }

    fn back(&mut self, cx: &mut Context<Self>) {
        if self.level == Level::Choice {
            Self::record_choice(true, cx);
        }
        self.leave(cx);
    }

    fn answer(&mut self, answer: ChoiceAnswer, window: &mut Window, cx: &mut Context<Self>) {
        match answer {
            ChoiceAnswer::Existing => {
                self.leave(cx);
                self.activate(Action::Connect, window, cx);
            }
            ChoiceAnswer::Fresh => self.back(cx),
        }
        cx.notify();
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
                    let alive = this.update(&mut cx, |view, cx| {
                        if !view.pending && !view.polling && !view.naming {
                            view.reload(cx);
                        }
                    });
                    if alive.is_err() {
                        break;
                    }
                    cx.background_executor().timer(POLL_INTERVAL).await;
                }
            }
        })
        .detach();
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.polling = true;
        cx.spawn(move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut cx = cx.clone();
            async move {
                let result = cx.background_spawn(async { data::load() }).await;
                let _ = this.update(&mut cx, |view, cx| {
                    view.polling = false;
                    if let Ok(snapshot) = result {
                        view.accept(snapshot, cx);
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn run<T: Send + 'static>(
        &mut self,
        attempt: &'static str,
        work: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
        done: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.pending {
            return;
        }
        self.pending = true;
        cx.spawn(move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut cx = cx.clone();
            async move {
                let result = cx.background_spawn(async move { work() }).await;
                let snapshot = cx.background_spawn(async { data::load() }).await;
                let _ = this.update(&mut cx, |view, cx| {
                    view.pending = false;
                    view.syncing = false;
                    if let Ok(snapshot) = snapshot {
                        view.accept(snapshot, cx);
                    }
                    match result {
                        Ok(value) => done(view, value, cx),
                        Err(error) => view.tell(
                            CustomPanelNoticeTone::Failure,
                            could_not(attempt).caused_by(&error).into(),
                            cx,
                        ),
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn tell(&self, tone: CustomPanelNoticeTone, message: String, cx: &mut Context<Self>) {
        (self.notify)(tone, message, cx);
    }

    fn active_name(&self) -> Option<String> {
        self.snapshot
            .as_ref()?
            .profiles
            .iter()
            .find(|profile| profile.active)
            .map(|profile| profile.name.clone())
    }

    fn enter(&mut self, level: Level, selected: usize) {
        if self.level == Level::Main {
            self.return_to = self.selected;
            self.mark = deck::row_mark(&self.row_bounds, self.selected, self.body_bounds.get());
        }
        self.closing = None;
        self.level = level;
        self.selected = selected;
        self.card_scroll.rewind();
        self.reveal();
        self.transition.push();
    }

    fn leave(&mut self, cx: &mut Context<Self>) {
        if self.level == Level::Main {
            return;
        }
        self.closing = Some(self.level);
        self.level = Level::Main;
        self.naming = false;
        self.field.clear();
        self.selected = self.return_to;
        self.reveal();
        self.transition.leave();
        deck::after_transition(cx, |view, cx| {
            view.closing = None;
            cx.notify();
        });
    }

    fn sliver_click(cx: &mut Context<Self>) -> deck::SliverClick {
        let view = cx.weak_entity();
        Rc::new(move |_, _, cx| {
            let _ = view.update(cx, |view, cx| {
                view.back(cx);
                cx.notify();
            });
        })
    }

    fn activate(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        match action {
            Action::OpenProfiles => self.open_profiles(),
            Action::Use(name) if self.choosing() => self.run(
                "use this profile",
                move || data::adopt(Some(&name)),
                |view, (), cx| {
                    view.leave(cx);
                    view.selected = 1;
                    view.reveal();
                },
                cx,
            ),
            Action::InstallPlugins => self.run(
                "install the plugins",
                || data::adopt(None),
                |_, (), _| {},
                cx,
            ),
            Action::Use(name) => {
                let was = self.active_name().unwrap_or_default();
                let target = name.clone();
                self.run(
                    "use this profile",
                    move || data::use_profile(&target),
                    move |view, (), cx| {
                        view.note = Some(format!("Switched from {was} just now"));
                        view.leave(cx);
                        view.selected = 1;
                        view.reveal();
                    },
                    cx,
                );
            }
            Action::NewProfile => self.new_profile(cx),
            Action::Sync => {
                self.syncing = true;
                self.run("sync", data::sync_now, |_, (), _| {}, cx);
            }
            Action::Connect => {
                self.raised.retain(|level| *level != Level::Profiles);
                self.run(
                    "connect to GitHub",
                    data::connect_github,
                    |_, connect, cx| {
                        if let GitHubConnect::Waiting { user_code, .. } = connect {
                            cx.write_to_clipboard(ClipboardItem::new_string(user_code));
                        }
                    },
                    cx,
                )
            }
            Action::VisitGitHub => {
                if let Some(GitHubConnect::Waiting {
                    user_code,
                    verification_uri,
                }) = self
                    .snapshot
                    .as_ref()
                    .map(|snapshot| &snapshot.sync.github_connect)
                {
                    cx.write_to_clipboard(ClipboardItem::new_string(user_code.clone()));
                    let uri = verification_uri.clone();
                    cx.background_spawn(async move { crate::paths::open_url(&uri) })
                        .detach();
                }
            }
            Action::Auto {
                pull_on_launch,
                push_on_change,
            } => self.run(
                "change automatic sync",
                move || data::set_auto_sync(pull_on_launch, push_on_change),
                |_, (), _| {},
                cx,
            ),
            Action::Disconnect => self.run(
                "disconnect from GitHub",
                data::disconnect,
                |view, (), cx| {
                    view.tell(
                        CustomPanelNoticeTone::Success,
                        "This computer stopped syncing. Your settings stay here and on GitHub."
                            .to_string(),
                        cx,
                    )
                },
                cx,
            ),
            Action::OpenReview => {
                self.review = None;
                self.picks.clear();
                self.enter(Level::Review, 1);
                self.run(
                    "load the differences",
                    data::review,
                    |view, review, _| {
                        view.picks = model::default_picks(&review.conflicts);
                        view.review = Some(review);
                    },
                    cx,
                );
            }
            Action::Pick(index) => {
                if let Some(side) = self.picks.get_mut(index) {
                    *side = match side {
                        Side::Mine => Side::Remote,
                        Side::Remote => Side::Mine,
                    };
                }
            }
            Action::Resolve => self.resolve(cx),
            Action::OpenBackups => {
                self.backups = None;
                self.enter(Level::Backups, 1);
                self.run(
                    "load the backups",
                    data::backups,
                    |view, backups, _| view.backups = Some(backups),
                    cx,
                );
            }
            Action::LaunchBackup(file_name) => self.run(
                "open the backup",
                move || data::open_backup(&file_name),
                |_, (), _| {},
                cx,
            ),
            Action::Export => self.export(window, cx),
            Action::Import => self.import(cx),
        }
        cx.notify();
    }

    fn choosing(&self) -> bool {
        self.snapshot
            .as_ref()
            .is_some_and(|snapshot| snapshot.sync.github_connect == GitHubConnect::Choosing)
    }

    fn resolve(&mut self, cx: &mut Context<Self>) {
        let Some(review) = &self.review else {
            return;
        };
        let conflicts = review.conflicts.clone();
        let picks = self.picks.clone();
        self.run(
            "save your picks",
            move || data::resolve(&conflicts, &picks),
            |view, review, cx| match review {
                Some(review) => {
                    let earlier = view.review.take().unwrap_or_default();
                    view.picks =
                        model::carried_picks(&earlier.conflicts, &view.picks, &review.conflicts);
                    view.review = Some(review);
                    view.tell(
                        CustomPanelNoticeTone::Failure,
                        "Another computer changed settings while you picked. Check the list again."
                            .to_string(),
                        cx,
                    );
                }
                None => {
                    view.leave(cx);
                    view.tell(
                        CustomPanelNoticeTone::Success,
                        "Sync is back on. Both sides are saved in backups.".to_string(),
                        cx,
                    );
                }
            },
            cx,
        );
    }

    fn new_profile(&mut self, cx: &mut Context<Self>) {
        if !self.naming {
            self.naming = true;
            self.field.clear();
            return;
        }
        let name = self.field.text().trim().to_owned();
        let created = name.clone();
        self.run(
            "make the profile",
            move || data::create_profile(&name),
            move |view, (), cx| {
                view.naming = false;
                view.field.clear();
                if let Some(index) = view.snapshot.as_ref().and_then(|snapshot| {
                    snapshot
                        .profiles
                        .iter()
                        .position(|profile| profile.name == created)
                }) {
                    view.selected = index + 1;
                    view.reveal();
                }
                view.tell(
                    CustomPanelNoticeTone::Success,
                    format!("Made {created}. Press Enter on it to use it on this computer."),
                    cx,
                );
            },
            cx,
        );
    }

    fn export(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let folder = dirs::download_dir()
            .or_else(dirs::home_dir)
            .unwrap_or_else(std::env::temp_dir);
        let suggested = format!(
            "qol-profile-{}.json",
            chrono::Local::now().format("%Y-%m-%d")
        );
        let prompt = cx.prompt_for_new_path(&folder, Some(&suggested));
        cx.spawn(move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut cx = cx.clone();
            async move {
                let Ok(Ok(Some(path))) = prompt.await else {
                    return;
                };
                let _ = this.update(&mut cx, |view, cx| {
                    let shown = path.display().to_string();
                    view.run(
                        "save the file",
                        move || data::export_to(&path),
                        move |view, (), cx| {
                            view.tell(CustomPanelNoticeTone::Success, format!("Saved {shown}"), cx)
                        },
                        cx,
                    );
                });
            }
        })
        .detach();
    }

    fn import(&mut self, cx: &mut Context<Self>) {
        let prompt = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Import".into()),
        });
        cx.spawn(move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut cx = cx.clone();
            async move {
                let Ok(Ok(Some(paths))) = prompt.await else {
                    return;
                };
                let Some(path) = paths.into_iter().next() else {
                    return;
                };
                let _ = this.update(&mut cx, |view, cx| {
                    view.run(
                        "import the file",
                        move || data::import_from(&path),
                        |view, (), cx| {
                            view.tell(
                                CustomPanelNoticeTone::Success,
                                "Imported. This setup now matches the file.".to_string(),
                                cx,
                            )
                        },
                        cx,
                    );
                });
            }
        })
        .detach();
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
        let page = self.scroll(self.level).page(navigable.len());
        let Some(next) = step.walk(&navigable, self.selected, page) else {
            return;
        };
        self.selected = next;
        self.reveal();
    }

    fn scroll(&self, level: Level) -> &SelectionScroll {
        match level {
            Level::Main => &self.main_scroll,
            Level::Profiles | Level::Backups | Level::Review | Level::Choice => &self.card_scroll,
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
        match escape_step(usize::from(self.level != Level::Main), false, true) {
            EscapeStep::CloseFilter => {}
            EscapeStep::PopCard => self.back(cx),
            EscapeStep::AscendRail | EscapeStep::Dismiss => (self.on_back)(window, cx),
        }
        cx.notify();
    }

    fn moment(&self) -> Moment {
        if self.naming {
            return Moment::Naming {
                pending: self.pending,
            };
        }
        list_moment(&self.rows(), self.selected, self.pending)
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        if self.level == Level::Choice {
            match self.question.on_key(&event.keystroke) {
                QuestionKey::Answer(answer) => self.answer(answer, window, cx),
                QuestionKey::Back => self.back(cx),
                QuestionKey::Moved | QuestionKey::Held => {}
            }
            cx.notify();
            return;
        }
        match KEYS.action(&event.keystroke, &self.moment()) {
            Some(command) => self.obey(command, &event.keystroke, window, cx),
            None if self.naming => self.type_name(&event.keystroke, cx),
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
            Command::Activate => self.activate_selected(window, cx),
            Command::CreateProfile => self.new_profile(cx),
            Command::CancelName => {
                self.naming = false;
                self.field.clear();
            }
            Command::Back => self.escape(window, cx),
        }
    }

    fn activate_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(action) = self
            .rows()
            .get(self.selected)
            .and_then(|row| row.action.clone())
        {
            self.activate(action, window, cx);
        }
    }

    fn type_name(&mut self, keystroke: &Keystroke, cx: &mut Context<Self>) {
        let mut next = self.field.clone();
        text_edit::apply_edit_key(&mut next, keystroke, cx);
        if next.text().len() <= MAX_NAME_BYTES {
            self.field = next;
        }
    }

    fn render_label(&self, index: usize, row: &Row, ground: RowGround, kit: Kit) -> Div {
        if let Some(launch) = row
            .launch
            .as_ref()
            .filter(|launch| launch.file_name().is_some())
        {
            return div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(qol_theme::SPACE_STACK))
                .child(settings_label(row.label.clone(), kit))
                .child(settings_launch_description(
                    launch,
                    &row.detail,
                    ground,
                    kit,
                ));
        }
        let tag = match &row.value {
            Value::Text(text, tone) if !text.is_empty() => {
                Some(settings_tag(text.clone(), *tone, ground, kit))
            }
            Value::Choice { word, .. } if !word.is_empty() => Some(settings_tag(
                word.clone(),
                SettingsValueTone::Normal,
                ground,
                kit,
            )),
            _ => None,
        };
        if row.dot.is_none() && !row.spinner {
            return settings_tagged_label_group(
                row.label.clone(),
                tag,
                (!row.detail.is_empty()).then(|| row.detail.clone().into()),
                ground,
                kit,
            );
        }
        let copy =
            div()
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
                        .children(row.spinner.then(|| {
                            settings_action_spinner(("profiles-status-spinner", index), kit)
                        }))
                        .children(row.dot.map(|dot| status_dot(dot, kit)))
                        .child(settings_label(row.label.clone(), kit)),
                )
                .child(settings_description(row.detail.clone(), ground, kit));
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(qol_theme::SPACE_CELL))
            .child(copy)
            .children(tag)
    }

    fn render_values(
        &self,
        index: usize,
        row: &Row,
        selected: bool,
        ground: RowGround,
        kit: Kit,
        cx: &mut Context<Self>,
    ) -> Div {
        let busy = selected && self.pending && !row.spinner;
        let mut values = settings_value_group();
        if busy && row.value != Value::Chip {
            values = values.child(settings_action_spinner(("profiles-spinner", index), kit));
        }
        match &row.value {
            Value::None | Value::Text(..) => values,
            Value::Choice { art, .. } => values
                .child(SettingsWell::new(
                    ChoiceArt::Picture(art.clone()),
                    ground,
                    kit,
                ))
                .children(
                    (row.chip_when_selected && selected)
                        .then_some(row.verb)
                        .flatten()
                        .map(|verb| {
                            settings_action_word(
                                ("profiles-action", index),
                                verb,
                                busy,
                                ground,
                                kit,
                            )
                        }),
                ),
            Value::Toggle(on) => values.child(SettingsToggle::new(*on, ground, kit)),
            Value::Chip => values.children(
                (!row.chip_when_selected || selected)
                    .then_some(row.verb)
                    .flatten()
                    .map(|verb| {
                        settings_action_word(("profiles-action", index), verb, busy, ground, kit)
                    }),
            ),
            Value::Name => values.child(SettingsTextField::live(
                self.field.clone(),
                ground,
                kit,
                cx.listener(|view, press: &TextPress, _, cx| {
                    view.field.press_text(press);
                    cx.notify();
                }),
            )),
        }
    }

    fn render_row(
        &self,
        level: Level,
        index: usize,
        row: &Row,
        current_group: bool,
        focused: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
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
        let selected = self.selected == index;
        let ground = RowGround::of(selected, focused);
        let action = row.action.clone();
        SettingsRow::setting((row_id(level), index), kit)
            .selected(selected, focused)
            .opens(row.opens)
            .launches(row.launch.clone())
            .only_selects(action.is_none())
            .on_click(cx.listener(move |view, _, window, cx| {
                if view.naming && action != Some(Action::NewProfile) {
                    return;
                }
                view.selected = index;
                if let Some(action) = action.clone() {
                    view.activate(action, window, cx);
                }
                cx.notify();
            }))
            .child(self.render_label(index, row, ground, kit))
            .child(self.render_values(index, row, selected, ground, kit, cx))
            .children(
                (level == Level::Main)
                    .then(|| deck::bounds_recorder(Rc::clone(&self.row_bounds), index)),
            )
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
            .and_then(|seen| seen.iter().rposition(|row| row.header));
        let children: Vec<AnyElement> = rows
            .iter()
            .enumerate()
            .map(|(index, row)| {
                self.render_row(level, index, row, cursor_group == Some(index), focused, cx)
            })
            .collect();
        self.scroll(level)
            .scroller(
                list_id(level),
                settings_list(),
                settings_rows(),
                children,
                kit().grounds.pane,
            )
            .into_any_element()
    }

    fn render_level(
        &self,
        level: Level,
        rows: &[Row],
        focused: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if level != Level::Choice {
            return self.render_list(level, rows, focused, cx);
        }
        let view = cx.weak_entity();
        self.question
            .render("profiles-choice-answer", focused, kit(), |answer| {
                let view = view.clone();
                move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                    let _ = view.update(cx, |view, cx| view.answer(answer, window, cx));
                }
            })
            .into_any_element()
    }

    fn render_deck(&self, rows: &[Row], focused: bool, cx: &mut Context<Self>) -> AnyElement {
        let kit = kit();
        let width = deck::body_width(self.body_bounds.get());
        let page = self.render_level(self.level, rows, focused, cx);
        if self.level != Level::Main {
            return deck::shell(deck::render(
                kit,
                settings_page().child(page),
                deck::DeckFrame {
                    depth: CARD_DEPTH,
                    slide: self.transition.entrance(CARD_DEPTH, width),
                    closing: None,
                    animation_id: CARD_ANIMATION,
                    marks: vec![self.mark],
                    on_sliver: Some(Self::sliver_click(cx)),
                },
            ));
        }
        let Some(leaving) = self.closing else {
            return settings_page().child(page).into_any_element();
        };
        let card = self.render_level(leaving, &self.rows_for(leaving), false, cx);
        deck::shell(deck::reveal(
            kit,
            settings_page().child(page),
            settings_page().child(card),
            self.transition.exit(CARD_DEPTH, width),
        ))
    }
}

impl CustomSettingsBreadcrumbs for ProfilesView {
    fn settings_breadcrumbs(&self) -> Vec<SettingsDestination> {
        let title = match self.level {
            Level::Main => return Vec::new(),
            Level::Profiles => "profile",
            Level::Backups => "backups",
            Level::Review => "review",
            Level::Choice => "your profile",
        };
        SettingsDestination::new(title).ok().into_iter().collect()
    }

    fn settings_hints(&self) -> Option<CustomHints> {
        if self.level == Level::Choice {
            return Some(self.question.hints());
        }
        Some(KEYS.settings_hints(&self.moment()))
    }
}

fn list_moment(rows: &[Row], selected: usize, pending: bool) -> Moment {
    Moment::List {
        rows: ProfilesView::navigable(rows).len(),
        enter: rows
            .get(selected)
            .filter(|row| !pending && row.action.is_some())
            .and_then(|row| Some(enter_label(row.verb?, row.launch.as_ref()))),
    }
}

impl Focusable for ProfilesView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for ProfilesView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.start_polling(cx);
        let focused = self.focus.is_focused(window);
        let rows = self.rows();
        self.sync_selection(&rows);
        let body = if self.snapshot.is_none() {
            settings_page()
                .child(settings_busy_message(
                    "profiles-loading",
                    "Loading profiles",
                    kit(),
                ))
                .into_any_element()
        } else {
            self.render_deck(&rows, focused, cx)
        };
        div()
            .id("profiles-body")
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

fn status_dot(dot: Dot, kit: Kit) -> Div {
    let (tone, halo) = match dot {
        Dot::Idle => (kit.grounds.pane.faint, 0),
        Dot::Success => (kit.palette.success, kit.washes.halo_success.packed()),
        Dot::Warning => (kit.palette.warning, kit.washes.halo_attention.packed()),
        Dot::Danger => (kit.palette.danger, kit.washes.halo_invalid.packed()),
    };
    kit.status_dot(tone, halo)
}

fn list_id(level: Level) -> &'static str {
    match level {
        Level::Main => "profiles-list",
        Level::Profiles => "profiles-card-list",
        Level::Backups => "backups-card-list",
        Level::Review => "review-card-list",
        Level::Choice => "profiles-choice-list",
    }
}

fn row_id(level: Level) -> &'static str {
    match level {
        Level::Main => "profiles-row",
        Level::Profiles => "profiles-card-row",
        Level::Backups => "backups-card-row",
        Level::Review => "review-card-row",
        Level::Choice => "profiles-choice-row",
    }
}

fn enter_label(verb: Word, launch: Option<&Launch>) -> HintLabel {
    match launch
        .filter(|launch| launch.tag().is_some())
        .and_then(Launch::app)
    {
        Some(app) => verb.within(app),
        None => verb.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::{enter_label, list_moment, model, Backup, Launch, Moment};
    use qol_gpui::Word;

    #[test]
    fn a_file_names_the_app_it_opens_in() {
        let file = Launch::file("a-conflict.json", Some("Visual Studio Code".to_string()));
        assert_eq!(
            enter_label(Word::OPEN, Some(&file)),
            Word::OPEN.within("Visual Studio Code")
        );
        assert_eq!(
            enter_label(Word::OPEN, Some(&Launch::file("a-conflict.json", None))),
            Word::OPEN.into()
        );
        assert_eq!(
            enter_label(Word::OPEN_GITHUB, Some(&Launch::link())),
            Word::OPEN_GITHUB.into()
        );
        assert_eq!(enter_label(Word::TURN_ON, None), Word::TURN_ON.into());
    }

    #[test]
    fn a_list_offers_only_what_its_rows_can_do() {
        let backup = |name: &str| Backup {
            file_name: name.to_string(),
            size_bytes: 1,
            opens_with: None,
        };
        let two = [backup("a.json"), backup("b.json")];
        let cases = [
            (None, false, 0, None),
            (Some(&two[..0]), false, 1, None),
            (Some(&two[..1]), false, 1, Some(Word::OPEN.into())),
            (Some(&two[..]), false, 2, Some(Word::OPEN.into())),
            (Some(&two[..]), true, 2, None),
        ];
        for (backups, pending, rows, enter) in cases {
            let listed = model::backup_rows(backups);
            assert_eq!(
                list_moment(&listed, 1, pending),
                Moment::List { rows, enter },
                "{rows} rows, pending: {pending}"
            );
        }
    }
}
