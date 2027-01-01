use qol_gpui::kit::Chip;
use qol_gpui::Word;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

use gpui::prelude::*;
use gpui::*;
use qol_gpui::deck;
use qol_gpui::list_keys::ListStep;
use qol_gpui::pictures::PictureContext;
use qol_gpui::scroll_list::SelectionScroll;
use qol_gpui::settings_panel::commit::words;
use qol_gpui::settings_panel::components::{
    settings_busy_message, settings_description, settings_label, settings_label_group,
    settings_page, settings_tag, settings_tagged_label_group, settings_tile_rows,
    settings_value_group, tile_art, tile_arts, tile_layout, ChoiceArt, ChooseKey, ChooseMoment,
    QuestionKey, RowGround, SettingsGroupHeader, SettingsKeyCombination, SettingsQuestion,
    SettingsRow, SettingsTextField, SettingsTile, SettingsToggle, SettingsValueTone, SettingsWell,
    TileArt,
};
use qol_gpui::settings_panel::number_slider::{CompactField, CompactSlider, SliderChange};
use qol_gpui::settings_panel::{
    escape_step, intent, settings_list, settings_rows, wrapping_visible_row, CustomHints,
    CustomPanelCallback, CustomPanelNoticeTone, CustomPanelNotifier, CustomSettingsBreadcrumbs,
    EscapeStep, Intent, SettingsDestination,
};
use qol_gpui::surface::SurfaceDismisser;
use qol_gpui::text_edit::{self, TextField, TextPress};

use qol_runtime::{could_not, no, Absent, CouldNot};

use crate::hotkeys::HotkeyBinding;
use crate::shortcuts::model::Shortcut;

use super::data::{self, ActionOption, PluginOption, RegistrationError};
use super::keys::{Command, Field, Item, Moment, KEYS};
use super::model::{
    action_cards, available_actions, chord_from_keystroke, editor_question, modifier_is_secondary,
    same_card, shortcut_is_managed, shortcut_kind_label, shortcut_summary, switch_name, switch_of,
    switch_sides, AppRefKind, EditorAnswer, EditorQuestion, HoldKey, HotkeyDraft,
    ShortcutActionKind, ShortcutDraft, SwitchSide, ToolKind, HOLD_FIELD, HOTKEY_FIELDS,
    OS_ONLY_FIELD, SWITCH_FIELD, SWITCH_HOTKEY_FIELDS,
};

const EDITOR_DEPTH: usize = 1;
const CHOOSE_DEPTH: usize = EDITOR_DEPTH + 1;
const QUESTION_DEPTH: usize = EDITOR_DEPTH + 1;
const OS_ONLY_LABEL: &str = "Only on this kind of computer";
const HOLD_LABEL: (&str, &str) = (
    "Hold to run",
    "Runs once the keys are held this long. Off runs on press.",
);
const HOLD_UNIT: &str = "ms";
const HOLD_OFF: &str = "Off";
const SHORTCUT_ENABLED: (&str, &str) = ("Enabled", "The shortcut does nothing while this is off.");
const SHOW_IN_LAUNCHER: (&str, &str) = (
    "Show in launcher",
    "List this shortcut when you search the launcher.",
);
const EDITOR_ANIMATION: &str = "native-tools-editor-slide";
const CHOOSE_ANIMATION: &str = "native-tools-choose-slide";
const QUESTION_ANIMATION: &str = "native-tools-question-slide";

#[derive(Clone)]
enum Mode {
    List,
    Shortcut(ShortcutDraft),
    Hotkey(HotkeyDraft),
}

struct Editor {
    initial: Mode,
    crumb: String,
    question: Option<SettingsQuestion<EditorAnswer>>,
    choose: Option<ToolChoose>,
}

#[derive(Clone, Copy)]
struct ToolChoose {
    field: usize,
    select: SelectField,
    highlighted: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SelectField {
    ActionKind,
    TargetKind,
    BrowserKind,
    Plugin,
    Action,
    Switch,
}

struct TextFieldSpec<'a> {
    index: usize,
    label: (&'static str, &'static str),
    value: &'a str,
    placeholder: &'static str,
    selected: bool,
}

pub(super) struct NativeToolsView {
    focus_handle: FocusHandle,
    body_focused: bool,
    body_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    editor: Option<Editor>,
    editor_transition: deck::Transition,
    choose_closing: Option<ToolChoose>,
    question_closing: Option<SettingsQuestion<EditorAnswer>>,
    marks: Vec<Option<f32>>,
    list_bounds: Rc<RefCell<HashMap<usize, Bounds<Pixels>>>>,
    field_bounds: Rc<RefCell<HashMap<usize, Bounds<Pixels>>>>,
    dismisser: SurfaceDismisser,
    on_back: Option<CustomPanelCallback>,
    notify: CustomPanelNotifier,
    tool: ToolKind,
    initial_editor: bool,
    mode: Mode,
    closing: Option<(Mode, String)>,
    editor_text: TextField,
    editor_text_key: Option<(usize, ShortcutActionKind, bool)>,
    hold: CompactSlider,
    shortcuts: Vec<Shortcut>,
    hotkeys: Vec<HotkeyBinding>,
    plugins: Vec<PluginOption>,
    registration_errors: Vec<RegistrationError>,
    shortcut_selected: usize,
    hotkey_selected: usize,
    shortcut_scroll: SelectionScroll,
    hotkey_scroll: SelectionScroll,
    loading: bool,
    pending: bool,
    sequence: u64,
}

impl NativeToolsView {
    pub(super) fn new(
        tool: ToolKind,
        initial_editor: bool,
        dismisser: SurfaceDismisser,
        on_back: Option<CustomPanelCallback>,
        notify: CustomPanelNotifier,
        cx: &mut Context<Self>,
    ) -> Self {
        let sequence = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        let view = Self {
            focus_handle: cx.focus_handle(),
            body_focused: false,
            body_bounds: Rc::new(Cell::new(None)),
            editor: None,
            editor_transition: deck::Transition::default(),
            choose_closing: None,
            question_closing: None,
            marks: Vec::new(),
            list_bounds: Rc::new(RefCell::new(HashMap::new())),
            field_bounds: Rc::new(RefCell::new(HashMap::new())),
            dismisser,
            on_back,
            notify,
            tool,
            initial_editor,
            mode: Mode::List,
            closing: None,
            editor_text: TextField::new(),
            editor_text_key: None,
            hold: CompactSlider::default(),
            shortcuts: Vec::new(),
            hotkeys: Vec::new(),
            plugins: Vec::new(),
            registration_errors: Vec::new(),
            shortcut_selected: 0,
            hotkey_selected: 0,
            shortcut_scroll: SelectionScroll::new(),
            hotkey_scroll: SelectionScroll::new(),
            loading: true,
            pending: false,
            sequence,
        };
        Self::spawn_load(cx);
        view
    }

    fn spawn_load(cx: &mut Context<Self>) {
        cx.spawn(|this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut async_cx = cx.clone();
            async move {
                let result = async_cx.background_spawn(async { data::load() }).await;
                let _ = this.update(&mut async_cx, |view, cx| {
                    view.loading = false;
                    match result {
                        Ok(data) => {
                            view.shortcuts = data.shortcuts;
                            view.hotkeys = data.hotkeys;
                            view.plugins = data.plugins;
                            view.registration_errors = data.registration_errors;
                            view.sync_lists();
                            if view.initial_editor {
                                view.initial_editor = false;
                                view.open_add();
                            }
                        }
                        Err(error) => view.fail(could_not("load this page").caused_by(&error), cx),
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn sync_lists(&mut self) {
        self.shortcut_selected = clamp_selection(self.shortcut_selected, self.shortcuts.len() + 1);
        self.hotkey_selected = clamp_selection(self.hotkey_selected, self.hotkeys.len() + 1);
    }

    fn item_count(&self) -> usize {
        match self.tool {
            ToolKind::Hotkeys => self.hotkeys.len(),
            ToolKind::Shortcuts => self.shortcuts.len(),
        }
    }

    fn list_len(&self) -> usize {
        self.item_count() + 1
    }

    fn selected(&self) -> usize {
        match self.tool {
            ToolKind::Hotkeys => self.hotkey_selected,
            ToolKind::Shortcuts => self.shortcut_selected,
        }
    }

    fn selected_mut(&mut self) -> &mut usize {
        match self.tool {
            ToolKind::Hotkeys => &mut self.hotkey_selected,
            ToolKind::Shortcuts => &mut self.shortcut_selected,
        }
    }

    fn scroll(&self) -> &SelectionScroll {
        match self.tool {
            ToolKind::Hotkeys => &self.hotkey_scroll,
            ToolKind::Shortcuts => &self.shortcut_scroll,
        }
    }

    fn selected_item(&self) -> Option<usize> {
        self.selected().checked_sub(1)
    }

    fn set_selected_index(&mut self, index: usize) {
        let total = self.list_len();
        *self.selected_mut() = clamp_selection(index, total);
    }

    fn report(&self, message: &str, cx: &mut Context<Self>) {
        (self.notify)(CustomPanelNoticeTone::Success, message.to_string(), cx);
    }

    fn fail(&self, failure: CouldNot, cx: &mut Context<Self>) {
        (self.notify)(CustomPanelNoticeTone::Failure, failure.into(), cx);
    }

    fn open_add(&mut self) {
        let mode = match self.tool {
            ToolKind::Hotkeys => Mode::Hotkey(HotkeyDraft::blank(&self.plugins, &self.hotkeys)),
            ToolKind::Shortcuts => Mode::Shortcut(ShortcutDraft::blank()),
        };
        self.open_editor(mode);
    }

    fn open_editor(&mut self, mode: Mode) {
        self.closing = None;
        let crumb = mode_crumb(&mode, &self.plugins);
        self.editor = Some(Editor {
            initial: mode.clone(),
            crumb,
            question: None,
            choose: None,
        });
        self.mode = mode;
        self.editor_text_key = None;
        self.hold.cancel();
        self.editor_transition.push();
        self.marks.push(self.list_mark());
    }

    fn activate_selected(&mut self) {
        let Some(item) = self.selected_item() else {
            self.open_add();
            return;
        };
        match self.tool {
            ToolKind::Shortcuts => {
                let Some(shortcut) = self.shortcuts.get(item) else {
                    return;
                };
                self.open_editor(Mode::Shortcut(ShortcutDraft::from_shortcut(shortcut)));
            }
            ToolKind::Hotkeys => {
                let Some(hotkey) = self.hotkeys.get(item) else {
                    return;
                };
                self.open_editor(Mode::Hotkey(HotkeyDraft::from_hotkey(hotkey)));
            }
        }
    }

    fn close_editor(&mut self, cx: &mut Context<Self>) {
        self.cancel_capture();
        let crumb = self
            .editor
            .take()
            .map(|editor| editor.crumb)
            .unwrap_or_default();
        self.choose_closing = None;
        self.question_closing = None;
        self.marks.clear();
        self.editor_text_key = None;
        self.hold.cancel();
        let leaving = std::mem::replace(&mut self.mode, Mode::List);
        if matches!(leaving, Mode::List) {
            return;
        }
        self.editor_transition.leave();
        self.closing = Some((leaving, crumb));
        deck::after_transition(cx, |view, cx| {
            view.closing = None;
            cx.notify();
        });
    }

    fn sync_editor_text(&mut self) {
        let Mode::Shortcut(draft) = &mut self.mode else {
            return;
        };
        let key = shortcut_text_target_key(draft);
        if key == self.editor_text_key {
            return;
        }
        let value = shortcut_text_target(draft).map(|value| value.clone());
        match value {
            Some(value) => self.editor_text.set_text(value),
            None => self.editor_text.clear(),
        }
        self.editor_text_key = key;
    }

    fn move_list(&mut self, step: ListStep) {
        let total = self.list_len();
        let page = self.scroll().page(total);
        let selected = self.selected_mut();
        *selected = step.along(total, *selected, page);
        let index = self.selected();
        self.scroll().reveal(index);
    }

    fn delete_selected(&mut self, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        match self.tool {
            ToolKind::Shortcuts => self.delete_shortcut(cx),
            ToolKind::Hotkeys => self.delete_hotkey(cx),
        }
    }

    fn delete_shortcut(&mut self, cx: &mut Context<Self>) {
        let Some(shortcut) = self
            .selected_item()
            .and_then(|item| self.shortcuts.get(item))
        else {
            return;
        };
        if shortcut_is_managed(shortcut) {
            self.fail(
                could_not("delete the shortcut").because("Its plugin manages it."),
                cx,
            );
            return;
        }
        let id = shortcut.id.clone();
        self.pending = true;
        cx.spawn(move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut async_cx = cx.clone();
            async move {
                let result = async_cx
                    .background_spawn(async move { data::delete_shortcut(&id) })
                    .await;
                let _ = this.update(&mut async_cx, |view, cx| {
                    view.pending = false;
                    match result {
                        Ok(shortcuts) => {
                            view.shortcuts = shortcuts;
                            view.sync_lists();
                            view.report("Shortcut deleted", cx);
                        }
                        Err(error) => {
                            view.fail(could_not("delete the shortcut").caused_by(&error), cx)
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn delete_hotkey(&mut self, cx: &mut Context<Self>) {
        let Some(item) = self.selected_item() else {
            return;
        };
        if self.hotkeys.get(item).is_none() {
            return;
        }
        let mut next = self.hotkeys.clone();
        next.remove(item);
        self.pending = true;
        cx.spawn(move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut async_cx = cx.clone();
            async move {
                let result = async_cx
                    .background_spawn({
                        let next = next.clone();
                        async move { data::save_hotkeys(&next) }
                    })
                    .await;
                let _ = this.update(&mut async_cx, |view, cx| {
                    view.pending = false;
                    match result {
                        Ok(()) => {
                            view.hotkeys = next;
                            view.sync_lists();
                            view.report("Hotkey deleted", cx);
                        }
                        Err(error) => {
                            view.fail(could_not("delete the hotkey").caused_by(&error), cx)
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn run_shortcut(&mut self, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        let Some(shortcut) = self
            .selected_item()
            .and_then(|item| self.shortcuts.get(item))
        else {
            return;
        };
        let id = shortcut.id.clone();
        self.pending = true;
        cx.spawn(move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut async_cx = cx.clone();
            async move {
                let result = async_cx
                    .background_spawn(async move { data::run_shortcut(&id) })
                    .await;
                let _ = this.update(&mut async_cx, |view, cx| {
                    view.pending = false;
                    match result {
                        Ok(()) => view.report("Shortcut launched", cx),
                        Err(error) => {
                            view.fail(could_not("run the shortcut").caused_by(&error), cx)
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn save_shortcut(&mut self, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        let Mode::Shortcut(draft) = &self.mode else {
            return;
        };
        if !draft.can_save() {
            self.open_question();
            return;
        }
        let existing_ids = self
            .shortcuts
            .iter()
            .map(|shortcut| shortcut.id.clone())
            .collect::<Vec<_>>();
        let shortcut = draft.build(&existing_ids);
        let editing = draft.original_id.is_some();
        let selected_id = shortcut.id.clone();
        self.pending = true;
        self.question_busy(true);
        cx.spawn(move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut async_cx = cx.clone();
            async move {
                let result = async_cx
                    .background_spawn(async move {
                        if editing {
                            data::update_shortcut(&shortcut)
                        } else {
                            data::create_shortcut(&shortcut)
                        }
                    })
                    .await;
                let _ = this.update(&mut async_cx, |view, cx| {
                    view.pending = false;
                    match result {
                        Ok(shortcuts) => {
                            view.shortcuts = shortcuts;
                            view.shortcut_selected = view
                                .shortcuts
                                .iter()
                                .position(|shortcut| shortcut.id == selected_id)
                                .map_or(0, |item| item + 1);
                            view.sync_lists();
                            view.shortcut_scroll.reveal(view.shortcut_selected);
                            view.close_editor(cx);
                            view.report(
                                if editing {
                                    "Shortcut saved"
                                } else {
                                    "Shortcut added"
                                },
                                cx,
                            );
                        }
                        Err(error) => {
                            view.question_busy(false);
                            view.fail(could_not("save the shortcut").caused_by(&error), cx);
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn save_hotkey(&mut self, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        let Mode::Hotkey(draft) = &self.mode else {
            return;
        };
        if !draft.can_save() {
            self.open_question();
            return;
        }
        self.sequence = self.sequence.wrapping_add(1);
        let binding = draft.build(self.sequence);
        let editing = draft.original_id.is_some();
        let selected_id = binding.id.clone();
        let mut next = self.hotkeys.clone();
        if editing {
            if let Some(index) = next.iter().position(|hotkey| hotkey.id == binding.id) {
                next[index] = binding;
            }
        } else {
            next.push(binding);
        }
        self.pending = true;
        self.question_busy(true);
        cx.spawn(move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut async_cx = cx.clone();
            async move {
                let result = async_cx
                    .background_spawn({
                        let next = next.clone();
                        async move { data::save_hotkeys(&next) }
                    })
                    .await;
                let _ = this.update(&mut async_cx, |view, cx| {
                    view.pending = false;
                    match result {
                        Ok(()) => {
                            view.hotkeys = next;
                            view.hotkey_selected = view
                                .hotkeys
                                .iter()
                                .position(|hotkey| hotkey.id == selected_id)
                                .map_or(0, |item| item + 1);
                            view.sync_lists();
                            view.hotkey_scroll.reveal(view.hotkey_selected);
                            view.close_editor(cx);
                            view.report(
                                if editing {
                                    "Hotkey saved"
                                } else {
                                    "Hotkey added"
                                },
                                cx,
                            );
                        }
                        Err(error) => {
                            view.question_busy(false);
                            view.fail(could_not("save the hotkey").caused_by(&error), cx);
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn start_capture(&mut self, cx: &mut Context<Self>) {
        let Mode::Hotkey(draft) = &mut self.mode else {
            return;
        };
        self.sequence = self.sequence.wrapping_add(1);
        let session = self.sequence;
        draft.recording = true;
        draft.capture_session = Some(session);
        draft.key.clear();
        cx.spawn(move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut async_cx = cx.clone();
            async move {
                let result = async_cx
                    .background_spawn(async move { data::capture_hotkey(session) })
                    .await;
                let _ = this.update(&mut async_cx, |view, cx| {
                    let Mode::Hotkey(draft) = &mut view.mode else {
                        return;
                    };
                    if draft.capture_session != Some(session) || !draft.recording {
                        return;
                    }
                    match result {
                        Ok(result) if result.native => {
                            draft.recording = false;
                            draft.capture_session = None;
                            if let Some(key) = result.key {
                                draft.key = key;
                            } else if result.canceled {
                                view.report("Recording canceled", cx);
                            }
                        }
                        Ok(_) => {
                            draft.recording = false;
                            draft.capture_session = None;
                            view.fail(crate::hotkeys::capture::recording_unavailable(), cx);
                        }
                        Err(error) => {
                            draft.recording = false;
                            draft.capture_session = None;
                            view.fail(could_not("record the key").caused_by(&error), cx);
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn cancel_capture(&mut self) {
        let Mode::Hotkey(draft) = &mut self.mode else {
            return;
        };
        let Some(session) = draft.capture_session.take() else {
            draft.recording = false;
            return;
        };
        draft.recording = false;
        std::thread::spawn(move || {
            let _ = data::cancel_hotkey_capture(session);
        });
    }

    fn record_chord(&mut self, keystroke: &Keystroke) {
        let Mode::Hotkey(draft) = &mut self.mode else {
            return;
        };
        let Some(chord) = chord_from_keystroke(keystroke) else {
            return;
        };
        let session = draft.capture_session.take();
        draft.recording = false;
        draft.key = chord;
        if let Some(session) = session {
            std::thread::spawn(move || {
                let _ = data::cancel_hotkey_capture(session);
            });
        }
    }

    fn go_back(&self, window: &mut Window, cx: &mut App) {
        if let Some(on_back) = &self.on_back {
            on_back(window, cx);
        } else {
            self.dismisser.dismiss(cx);
        }
    }

    fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let depth = usize::from(!matches!(self.mode, Mode::List));
        match escape_step(depth, false, self.on_back.is_some()) {
            EscapeStep::CloseFilter => {}
            EscapeStep::PopCard => self.close_editor(cx),
            EscapeStep::AscendRail | EscapeStep::Dismiss => self.go_back(window, cx),
        }
    }

    fn moment(&self) -> Moment {
        if self.capture_recording() {
            return Moment::Recording;
        }
        if self.loading || self.pending {
            return Moment::Waiting;
        }
        match &self.mode {
            Mode::List => Moment::List {
                tool: self.tool,
                rows: self.list_len(),
                item: self.list_item(),
            },
            Mode::Shortcut(draft) => Moment::Editor(
                self.choose_field(draft.selected)
                    .unwrap_or_else(|| shortcut_field(draft)),
            ),
            Mode::Hotkey(draft) => Moment::Editor(
                self.choose_field(draft.selected)
                    .unwrap_or_else(|| hotkey_field(draft, &self.hold)),
            ),
        }
    }

    fn list_item(&self) -> Option<Item> {
        let item = self.selected_item()?;
        match self.tool {
            ToolKind::Shortcuts => self.shortcuts.get(item).map(shortcut_item),
            ToolKind::Hotkeys => self.hotkeys.get(item).map(|_| Item::Own),
        }
    }

    fn choose_field(&self, selected: usize) -> Option<Field> {
        self.select_field_at(selected).map(|select| Field::Choose {
            options: self.choose_count(select),
        })
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_editor_text();
        cx.stop_propagation();
        let now = self.moment();
        if self.on_card_key(&event.keystroke, now, cx) {
            cx.notify();
            return;
        }
        let keystroke = asked_keystroke(&event.keystroke, now);
        match KEYS.action(&keystroke, &now) {
            Some(command) => self.run(command, &keystroke, window, cx),
            None => self.type_key(&keystroke, now, cx),
        }
        cx.notify();
    }

    fn run(
        &mut self,
        command: Command,
        keystroke: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match command {
            Command::Move => {
                if let Some(step) = ListStep::of(keystroke) {
                    self.move_list(step);
                }
            }
            Command::Open => self.activate_selected(),
            Command::Add => self.open_add(),
            Command::Remove => self.delete_selected(cx),
            Command::Run => self.run_shortcut(cx),
            Command::Save => self.save_or_ask(cx),
            Command::Activate => self.activate_editor_field(cx),
            Command::NextText => self.select_editor_field(self.editor_selected() + 1),
            Command::MoveField | Command::FinishHold | Command::StepHold | Command::CancelHold => {
                self.on_form_key(keystroke, cx)
            }
            Command::CancelCapture => {
                self.cancel_capture();
                self.report("Recording canceled", cx);
            }
            Command::Back => self.escape_editor(window, cx),
            Command::Leave => self.go_back(window, cx),
        }
    }

    fn type_key(&mut self, keystroke: &Keystroke, now: Moment, cx: &mut Context<Self>) {
        match now {
            Moment::Recording => self.record_chord(keystroke),
            Moment::Editor(Field::Text { .. }) => self.type_text(keystroke, cx),
            Moment::Editor(Field::HoldEditing) => self.on_form_key(keystroke, cx),
            Moment::Editor(Field::Toggle | Field::Choose { .. } | Field::Record | Field::Hold)
            | Moment::List { .. }
            | Moment::Waiting => {}
        }
    }

    fn type_text(&mut self, keystroke: &Keystroke, cx: &mut Context<Self>) {
        let Mode::Shortcut(draft) = &mut self.mode else {
            return;
        };
        if text_edit::apply_edit_key(&mut self.editor_text, keystroke, cx)
            == text_edit::EditKey::Changed
        {
            sync_shortcut_target(draft, &self.editor_text);
        }
    }

    fn on_form_key(&mut self, keystroke: &Keystroke, cx: &mut Context<Self>) {
        let fields = self.editor_fields();
        match &mut self.mode {
            Mode::Shortcut(draft) => {
                let typing = shortcut_text_target(draft).is_some();
                navigate_form_key(&mut draft.selected, &fields, keystroke, typing);
            }
            Mode::Hotkey(draft) => {
                hotkey_form_key(draft, &mut self.hold, &fields, keystroke, cx);
            }
            Mode::List => {}
        }
    }

    fn save_or_ask(&mut self, cx: &mut Context<Self>) {
        if let Mode::Hotkey(draft) = &mut self.mode {
            draft.commit_hold_edit(&mut self.hold);
        }
        if self.editor_first_empty().is_some() {
            self.open_question();
            return;
        }
        self.save_current(cx);
    }

    fn on_card_key(&mut self, keystroke: &Keystroke, now: Moment, cx: &mut Context<Self>) -> bool {
        if now == Moment::Recording {
            return false;
        }
        self.on_question_key(keystroke, cx)
            || now != Moment::Waiting && self.on_choose_key(keystroke, cx)
    }

    fn choose_moment(&self, choose: ToolChoose) -> ChooseMoment {
        ChooseMoment {
            highlighted: choose.highlighted,
            count: self.choose_count(choose.select),
            enter: Some(Word::CHOOSE),
        }
    }

    fn on_choose_key(&mut self, keystroke: &Keystroke, cx: &mut Context<Self>) -> bool {
        let Some(choose) = self.editor.as_ref().and_then(|editor| editor.choose) else {
            return false;
        };
        match self.choose_moment(choose).on_key(keystroke) {
            ChooseKey::Choose => self.choose_index(choose.highlighted, cx),
            ChooseKey::Moved(next) => self.highlight_choice(next),
            ChooseKey::Back => self.close_choose(cx),
            ChooseKey::Held => {}
        }
        true
    }

    fn highlight_choice(&mut self, index: usize) {
        if let Some(choose) = self
            .editor
            .as_mut()
            .and_then(|editor| editor.choose.as_mut())
        {
            choose.highlighted = index;
        }
    }

    fn on_question_key(&mut self, keystroke: &Keystroke, cx: &mut Context<Self>) -> bool {
        let Some(question) = self
            .editor
            .as_mut()
            .and_then(|editor| editor.question.as_mut())
        else {
            return false;
        };
        match question.on_key(keystroke) {
            QuestionKey::Answer(answer) => self.answer_question(answer, cx),
            QuestionKey::Back => self.close_question(cx),
            QuestionKey::Moved | QuestionKey::Held => {}
        }
        true
    }

    fn answer_question(&mut self, answer: EditorAnswer, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        match answer {
            EditorAnswer::Save => self.save_current(cx),
            EditorAnswer::Discard => self.close_editor(cx),
            EditorAnswer::Fill(field) => {
                self.close_question(cx);
                self.select_editor_field(field);
            }
        }
    }

    fn current_plugin(&self, uid: &str) -> Option<&PluginOption> {
        self.plugins.iter().find(|plugin| plugin.uid == uid)
    }

    fn render_body(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.loading {
            return settings_busy_message(
                "native-tools-loading",
                "Loading shortcuts and hotkeys",
                qol_gpui::kit::kit(),
            )
            .into_any_element();
        }
        let kit = qol_gpui::kit::kit();
        let width = self.body_width();
        let on_sliver = Self::sliver_click(cx);
        if let Some(question) = self
            .editor
            .as_ref()
            .and_then(|state| state.question.as_ref())
        {
            let deck = deck::render(
                kit,
                self.page(self.render_question_page(question, cx)),
                deck::DeckFrame {
                    depth: QUESTION_DEPTH,
                    slide: self.editor_transition.entrance(QUESTION_DEPTH, width),
                    closing: None,
                    animation_id: QUESTION_ANIMATION,
                    marks: self.marks.iter().take(QUESTION_DEPTH).copied().collect(),
                    on_sliver: Some(Rc::clone(&on_sliver)),
                },
            );
            return deck::shell(deck);
        }
        if let Some(choose) = self.editor.as_ref().and_then(|state| state.choose) {
            let deck = deck::render(
                kit,
                self.page(self.render_choose_page(choose, cx)),
                deck::DeckFrame {
                    depth: CHOOSE_DEPTH,
                    slide: self.editor_transition.entrance(CHOOSE_DEPTH, width),
                    closing: None,
                    animation_id: CHOOSE_ANIMATION,
                    marks: self.marks.iter().take(CHOOSE_DEPTH).copied().collect(),
                    on_sliver: Some(Rc::clone(&on_sliver)),
                },
            );
            return deck::shell(deck);
        }
        if let Some(editor) = self.render_mode_card(&self.mode, &self.editor_crumb(), cx) {
            let closing = match (&self.choose_closing, &self.question_closing) {
                (Some(choose), _) => Some((
                    self.page(self.render_choose_page(*choose, cx)),
                    self.editor_transition.exit(CHOOSE_DEPTH, width),
                )),
                (None, Some(question)) => Some((
                    self.page(self.render_question_page(question, cx)),
                    self.editor_transition.exit(QUESTION_DEPTH, width),
                )),
                (None, None) => None,
            };
            let deck = deck::render(
                kit,
                self.page(editor),
                deck::DeckFrame {
                    depth: EDITOR_DEPTH,
                    slide: self.editor_transition.entrance(EDITOR_DEPTH, width),
                    closing,
                    animation_id: EDITOR_ANIMATION,
                    marks: self.marks.iter().take(EDITOR_DEPTH).copied().collect(),
                    on_sliver: Some(Rc::clone(&on_sliver)),
                },
            );
            return deck::shell(deck);
        }
        let leaving = match &self.closing {
            Some((mode, crumb)) => self.render_mode_card(mode, crumb, cx),
            None => None,
        };
        match leaving {
            Some(card) => deck::shell(deck::reveal(
                kit,
                self.page(self.render_list(cx)),
                self.page(card),
                self.editor_transition.exit(EDITOR_DEPTH, width),
            )),
            None => self.page(self.render_list(cx)).into_any_element(),
        }
    }

    fn render_mode_card(
        &self,
        mode: &Mode,
        crumb: &str,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        match mode {
            Mode::List => None,
            Mode::Shortcut(draft) => Some(self.render_shortcut_editor(draft, crumb, cx)),
            Mode::Hotkey(draft) => Some(self.render_hotkey_editor(draft, crumb, cx)),
        }
    }

    fn measure_body_bounds(&self) -> impl IntoElement {
        deck::body_recorder(Rc::clone(&self.body_bounds))
    }

    fn body_width(&self) -> f32 {
        deck::body_width(self.body_bounds.get())
    }

    fn sliver_click(cx: &mut Context<Self>) -> deck::SliverClick {
        let view = cx.weak_entity();
        Rc::new(move |level, window, cx| {
            let _ = view.update(cx, |this, cx| this.click_sliver(level, window, cx));
        })
    }

    fn click_sliver(&mut self, level: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        let (choosing, asking) = self.editor.as_ref().map_or((false, false), |editor| {
            (editor.choose.is_some(), editor.question.is_some())
        });
        if choosing && level >= EDITOR_DEPTH {
            self.close_choose(cx);
        } else if asking && level >= EDITOR_DEPTH {
            self.close_question(cx);
        } else {
            self.drop_choose();
            self.drop_question();
            self.escape_editor(window, cx);
        }
        cx.notify();
    }

    fn list_mark(&self) -> Option<f32> {
        deck::row_mark(&self.list_bounds, self.selected(), self.body_bounds.get())
    }

    fn field_mark(&self, index: usize) -> Option<f32> {
        deck::row_mark(&self.field_bounds, index, self.body_bounds.get())
    }

    fn page(&self, body: AnyElement) -> Div {
        settings_page().child(body)
    }

    fn render_list(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(qol_theme::SPACE_TIGHT))
            .child(
                SettingsGroupHeader::new(
                    self.list_title(),
                    Some(self.list_detail().into()),
                    qol_gpui::kit::kit(),
                )
                .current(self.body_focused),
            )
            .child(self.render_rows(cx))
            .into_any_element()
    }

    fn list_title(&self) -> &'static str {
        match self.tool {
            ToolKind::Shortcuts => "Shortcuts",
            ToolKind::Hotkeys => "Hotkeys",
        }
    }

    fn list_detail(&self) -> &'static str {
        match self.tool {
            ToolKind::Shortcuts => "Names you can run from the launcher.",
            ToolKind::Hotkeys => "Keys you press to run something.",
        }
    }

    fn render_rows(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut rows = Vec::with_capacity(self.list_len() + 1);
        for index in 0..self.list_len() {
            rows.push(match index.checked_sub(1) {
                None => self.render_add_row(cx),
                Some(item) => match self.tool {
                    ToolKind::Shortcuts => self.render_shortcut_row(item, cx),
                    ToolKind::Hotkeys => self.render_hotkey_row(item, cx),
                },
            });
        }
        if self.item_count() == 0 {
            rows.push(
                qol_gpui::kit::kit()
                    .empty(self.nothing_added(), None)
                    .into_any_element(),
            );
        }
        self.scroll()
            .scroller(
                "native-tools-list",
                settings_list(),
                settings_rows(),
                rows,
                qol_gpui::kit::kit().grounds.pane,
            )
            .into_any_element()
    }

    fn nothing_added(&self) -> Absent {
        match self.tool {
            ToolKind::Shortcuts => no("shortcuts"),
            ToolKind::Hotkeys => no("hotkeys"),
        }
    }

    fn render_add_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let kit = qol_gpui::kit::kit();
        let label = match self.tool {
            ToolKind::Shortcuts => "Add shortcut",
            ToolKind::Hotkeys => "Add hotkey",
        };
        SettingsRow::add("native-tools-add", kit)
            .selected(self.selected() == 0, self.body_focused)
            .on_click(cx.listener(|this, _, _, cx| {
                this.set_selected_index(0);
                this.open_add();
                cx.notify();
            }))
            .child(settings_label(format!("+ {label}"), kit))
            .child(deck::bounds_recorder(Rc::clone(&self.list_bounds), 0))
            .into_any_element()
    }

    fn render_shortcut_row(&self, item: usize, cx: &mut Context<Self>) -> AnyElement {
        let kit = qol_gpui::kit::kit();
        let Some(shortcut) = self.shortcuts.get(item) else {
            return div().into_any_element();
        };
        let selected = self.selected() == item + 1;
        let row = RowGround::of(selected, self.body_focused);
        let kind = shortcut_kind_label(shortcut);
        SettingsRow::setting(("native-shortcut-row", item), kit)
            .selected(selected, self.body_focused)
            .opens(true)
            .dimmed(!shortcut.enabled)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.set_selected_index(item + 1);
                this.activate_selected();
                cx.notify();
            }))
            .child(settings_label_group(
                shortcut.name.clone(),
                Some(shortcut_summary(shortcut).into()),
                row,
                kit,
            ))
            .children(kind.map(|kind| {
                settings_value_group()
                    .child(kit.value(kind))
                    .into_any_element()
            }))
            .child(deck::bounds_recorder(
                Rc::clone(&self.list_bounds),
                item + 1,
            ))
            .into_any_element()
    }

    fn render_hotkey_row(&self, item: usize, cx: &mut Context<Self>) -> AnyElement {
        let kit = qol_gpui::kit::kit();
        let Some(hotkey) = self.hotkeys.get(item) else {
            return div().into_any_element();
        };
        let selected = self.selected() == item + 1;
        let row = RowGround::of(selected, self.body_focused);
        let plugin = self.current_plugin(hotkey.plugin_uid.as_str());
        let plugin_name = plugin
            .map(|plugin| plugin.name.clone())
            .unwrap_or_else(|| hotkey.plugin_uid.as_str().to_string());
        let action = plugin
            .and_then(|plugin| plugin.saved_action(&hotkey.action))
            .map(|action| action.label.clone())
            .unwrap_or_else(|| hotkey.action.clone());
        let elsewhere = plugin.is_some_and(|plugin| plugin.runs_elsewhere(&hotkey.action));
        let action = hotkey_detail(&action, hotkey.hold_ms, hotkey.os_only, elsewhere);
        SettingsRow::setting(("native-hotkey-row", item), kit)
            .selected(selected, self.body_focused)
            .opens(true)
            .dimmed(!hotkey.enabled || elsewhere)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.set_selected_index(item + 1);
                this.activate_selected();
                cx.notify();
            }))
            .child(settings_label_group(
                plugin_name,
                Some(action.into()),
                row,
                kit,
            ))
            .child(
                settings_value_group()
                    .children(self.registration_chip(&hotkey.key, row))
                    .child(SettingsKeyCombination::new(
                        hotkey.key.clone(),
                        false,
                        false,
                        row,
                        kit,
                    )),
            )
            .child(deck::bounds_recorder(
                Rc::clone(&self.list_bounds),
                item + 1,
            ))
            .into_any_element()
    }

    fn registration_chip(&self, key: &str, row: RowGround) -> Option<Div> {
        let failure = self
            .registration_errors
            .iter()
            .find(|error| error.key == key)?;
        let kit = qol_gpui::kit::kit();
        Some(kit.chip(
            Chip::Status {
                tone: qol_gpui::theme::StatusTone::Warning,
                text: failure.error.clone().into(),
            },
            row.rest(kit),
        ))
    }

    fn editor_crumb(&self) -> String {
        self.editor
            .as_ref()
            .map(|editor| editor.crumb.clone())
            .unwrap_or_default()
    }

    fn render_shortcut_editor(
        &self,
        draft: &ShortcutDraft,
        crumb: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut body = self.editor_body(crumb, draft.sub_header());
        if let Some(managed) = &draft.managed {
            return body
                .child(self.boolean_field(
                    0,
                    SHORTCUT_ENABLED,
                    draft.enabled,
                    draft.selected == 0,
                    cx,
                ))
                .child(self.boolean_field(
                    1,
                    SHOW_IN_LAUNCHER,
                    draft.export_to_launcher,
                    draft.selected == 1,
                    cx,
                ))
                .child(self.read_only_field(
                    0,
                    ("Runs", "What the shortcut does."),
                    &managed.action,
                ))
                .child(self.read_only_field(
                    1,
                    ("Owned by", "The plugin that made this shortcut."),
                    &managed.plugin_id,
                ))
                .into_any_element();
        }
        body = body
            .child(self.boolean_field(0, SHORTCUT_ENABLED, draft.enabled, draft.selected == 0, cx))
            .child(self.boolean_field(
                1,
                SHOW_IN_LAUNCHER,
                draft.export_to_launcher,
                draft.selected == 1,
                cx,
            ))
            .child(self.text_field(
                TextFieldSpec {
                    index: 2,
                    label: ("Name", "The name the launcher shows."),
                    value: &draft.name,
                    placeholder: "My Shortcut",
                    selected: draft.selected == 2,
                },
                cx,
            ))
            .child(self.select_field(
                3,
                SelectField::ActionKind,
                draft.action_kind.label(),
                draft.selected == 3,
                cx,
            ));
        match draft.action_kind {
            ShortcutActionKind::App => {
                body = body
                    .child(self.select_field(
                        4,
                        SelectField::TargetKind,
                        draft.target_kind.label(),
                        draft.selected == 4,
                        cx,
                    ))
                    .child(self.text_field(
                        TextFieldSpec {
                            index: 5,
                            label: ("App", "The app to open."),
                            value: &draft.target,
                            placeholder: app_placeholder(draft.target_kind),
                            selected: draft.selected == 5,
                        },
                        cx,
                    ));
            }
            ShortcutActionKind::Url => {
                body = body
                    .child(self.text_field(
                        TextFieldSpec {
                            index: 4,
                            label: ("URL", "The web page to open."),
                            value: &draft.target,
                            placeholder: "https://example.com",
                            selected: draft.selected == 4,
                        },
                        cx,
                    ))
                    .child(self.boolean_field(
                        5,
                        (
                            "Open in a specific browser",
                            "Open the page in a browser you pick.",
                        ),
                        draft.browser_override,
                        draft.selected == 5,
                        cx,
                    ));
                if draft.browser_override {
                    body = body
                        .child(self.select_field(
                            6,
                            SelectField::BrowserKind,
                            draft.browser_kind.label(),
                            draft.selected == 6,
                            cx,
                        ))
                        .child(self.text_field(
                            TextFieldSpec {
                                index: 7,
                                label: ("Browser", "The browser that opens the page."),
                                value: &draft.browser,
                                placeholder: app_placeholder(draft.browser_kind),
                                selected: draft.selected == 7,
                            },
                            cx,
                        ));
                }
            }
        }
        body.into_any_element()
    }

    fn render_hotkey_editor(
        &self,
        draft: &HotkeyDraft,
        crumb: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let plugin = self.current_plugin(&draft.plugin_uid);
        let plugin_label = plugin
            .map(|plugin| plugin.name.as_str())
            .unwrap_or("No available plugin");
        let action_label = plugin
            .and_then(|plugin| {
                switch_of(plugin, &draft.action)
                    .map(switch_name)
                    .or_else(|| Some(plugin.saved_action(&draft.action)?.label.clone()))
            })
            .unwrap_or_else(|| {
                if draft.action.is_empty() {
                    "No available action".to_string()
                } else {
                    draft.action.clone()
                }
            });
        let sides = self.draft_sides();
        let side = sides
            .iter()
            .find(|(_, id)| *id == draft.action)
            .map(|(side, _)| side.label());
        self.editor_body(crumb, draft.sub_header())
            .child(self.boolean_field(
                0,
                ("Enabled", "The hotkey does nothing while this is off."),
                draft.enabled,
                draft.selected == 0,
                cx,
            ))
            .child(self.select_field(
                1,
                SelectField::Plugin,
                plugin_label,
                draft.selected == 1,
                cx,
            ))
            .child(self.select_field(
                2,
                SelectField::Action,
                &action_label,
                draft.selected == 2,
                cx,
            ))
            .children(side.map(|side| {
                self.select_field(
                    SWITCH_FIELD,
                    SelectField::Switch,
                    side,
                    draft.selected == SWITCH_FIELD,
                    cx,
                )
            }))
            .child(self.capture_field(draft, cx))
            .child(self.hold_field(draft, cx))
            .child(self.boolean_field(
                OS_ONLY_FIELD,
                (
                    OS_ONLY_LABEL,
                    "Your other kinds of computer skip this hotkey.",
                ),
                draft.os_only,
                draft.selected == OS_ONLY_FIELD,
                cx,
            ))
            .into_any_element()
    }

    fn save_current(&mut self, cx: &mut Context<Self>) {
        match self.mode {
            Mode::Shortcut(_) => self.save_shortcut(cx),
            Mode::Hotkey(_) => self.save_hotkey(cx),
            Mode::List => {}
        }
    }

    fn editor_body(&self, crumb: &str, sub_header: &'static str) -> Div {
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(qol_theme::SPACE_TIGHT))
            .child(
                SettingsGroupHeader::new(
                    crumb.to_owned(),
                    Some(sub_header.into()),
                    qol_gpui::kit::kit(),
                )
                .current(self.body_focused),
            )
    }

    fn read_only_field(
        &self,
        index: usize,
        label: (&'static str, &'static str),
        value: &str,
    ) -> AnyElement {
        let kit = qol_gpui::kit::kit();
        SettingsRow::rule(("native-tools-readonly", index), kit)
            .readout()
            .child(field_label(
                label,
                RowGround::of(false, self.body_focused),
                kit,
            ))
            .child(settings_description(
                value.to_string(),
                RowGround::of(false, self.body_focused),
                kit,
            ))
            .into_any_element()
    }

    fn editor_fields(&self) -> Vec<usize> {
        match &self.mode {
            Mode::Shortcut(draft) => (0..draft.field_count()).collect(),
            Mode::Hotkey(_) if self.draft_sides().is_empty() => HOTKEY_FIELDS.to_vec(),
            Mode::Hotkey(_) => SWITCH_HOTKEY_FIELDS.to_vec(),
            Mode::List => Vec::new(),
        }
    }

    fn boolean_field(
        &self,
        index: usize,
        label: (&'static str, &'static str),
        value: bool,
        selected: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let kit = qol_gpui::kit::kit();
        let row = RowGround::of(selected, self.body_focused);
        SettingsRow::rule(("native-tools-boolean", index), kit)
            .selected(selected, self.body_focused)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.select_editor_field(index);
                this.activate_editor_field(cx);
                cx.notify();
            }))
            .child(field_label(label, row, kit))
            .child(SettingsToggle::new(value, row, kit))
            .child(deck::bounds_recorder(Rc::clone(&self.field_bounds), index))
            .into_any_element()
    }

    fn select_field(
        &self,
        index: usize,
        select: SelectField,
        value: &str,
        selected: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let kit = qol_gpui::kit::kit();
        let row = RowGround::of(selected, self.body_focused);
        let tag = (!value.is_empty())
            .then(|| settings_tag(value.to_string(), SettingsValueTone::Normal, row, kit));
        SettingsRow::rule(("native-tools-select", index), kit)
            .selected(selected, self.body_focused)
            .opens(true)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.select_editor_field(index);
                this.activate_editor_field(cx);
                cx.notify();
            }))
            .child(settings_tagged_label_group(
                choose_label(select),
                tag,
                Some(choose_sub_header(select).into()),
                row,
                kit,
            ))
            .child(SettingsWell::new(
                ChoiceArt::Picture(self.select_art(index, value)),
                row,
                kit,
            ))
            .child(deck::bounds_recorder(Rc::clone(&self.field_bounds), index))
            .into_any_element()
    }

    fn text_field(&self, spec: TextFieldSpec<'_>, cx: &mut Context<Self>) -> AnyElement {
        let TextFieldSpec {
            index,
            label,
            value,
            placeholder,
            selected,
        } = spec;
        let kit = qol_gpui::kit::kit();
        let row = RowGround::of(selected, self.body_focused);
        let field = if selected {
            let on_press = cx.listener(|this, press: &TextPress, _, cx| {
                this.editor_text.press_text(press);
                cx.notify();
            });
            SettingsTextField::live(self.editor_text.clone(), row, kit, on_press)
                .placeholder(placeholder)
        } else {
            SettingsTextField::new(value.to_owned(), value.is_empty(), row, kit)
                .placeholder(placeholder)
        };
        SettingsRow::rule(("native-tools-text", index), kit)
            .selected(selected, self.body_focused)
            .only_selects(true)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.select_editor_field(index);
                cx.notify();
            }))
            .child(field_label(label, row, kit))
            .child(field)
            .child(deck::bounds_recorder(Rc::clone(&self.field_bounds), index))
            .into_any_element()
    }

    fn capture_field(&self, draft: &HotkeyDraft, cx: &mut Context<Self>) -> AnyElement {
        let kit = qol_gpui::kit::kit();
        let selected = draft.selected == 3;
        let row = RowGround::of(selected, self.body_focused);
        let display = if draft.recording {
            "Press a key combination…  Esc cancels".to_string()
        } else if draft.key.is_empty() {
            "Press Enter to record".to_string()
        } else {
            draft.key.clone()
        };
        SettingsRow::rule("native-tools-capture", kit)
            .selected(selected, self.body_focused)
            .on_click(cx.listener(|this, _, _, cx| {
                this.select_editor_field(3);
                this.start_capture(cx);
                cx.notify();
            }))
            .child(field_label(
                ("Key combination", "The keys you press to run it."),
                row,
                kit,
            ))
            .child(SettingsKeyCombination::new(
                display,
                selected,
                draft.recording,
                row,
                kit,
            ))
            .child(deck::bounds_recorder(Rc::clone(&self.field_bounds), 3))
            .into_any_element()
    }

    fn hold_field(&self, draft: &HotkeyDraft, cx: &mut Context<Self>) -> AnyElement {
        let kit = qol_gpui::kit::kit();
        let selected = draft.selected == HOLD_FIELD;
        let row = RowGround::of(selected, self.body_focused);
        let field = CompactField::new(
            ("native-tools-hold-track", HOLD_FIELD),
            (),
            draft.hold_number(),
        )
        .unit(HOLD_UNIT)
        .zero(HOLD_OFF)
        .row(row);
        let value = self
            .hold
            .render(field, hold_slider, hold_changed, cx)
            .capture_any_mouse_down(cx.listener(|this, event: &MouseDownEvent, _, cx| {
                if event.button == MouseButton::Left {
                    this.select_editor_field(HOLD_FIELD);
                    cx.notify();
                }
            }));
        SettingsRow::rule(("native-tools-hold", HOLD_FIELD), kit)
            .selected(selected, self.body_focused)
            .on_click(cx.listener(|this, _, _, cx| {
                this.select_editor_field(HOLD_FIELD);
                this.activate_editor_field(cx);
                cx.notify();
            }))
            .child(field_label(HOLD_LABEL, row, kit))
            .child(value)
            .child(deck::bounds_recorder(
                Rc::clone(&self.field_bounds),
                HOLD_FIELD,
            ))
            .into_any_element()
    }

    fn select_editor_field(&mut self, index: usize) {
        match &mut self.mode {
            Mode::Shortcut(draft) => {
                draft.selected = index.min(draft.field_count().saturating_sub(1));
            }
            Mode::Hotkey(draft) => {
                draft.selected = index;
                if draft.selected != HOLD_FIELD {
                    draft.commit_hold_edit(&mut self.hold);
                }
            }
            Mode::List => {}
        }
    }

    fn activate_editor_field(&mut self, cx: &mut Context<Self>) {
        let field = self.editor_selected();
        if self.select_field_at(field).is_some() {
            self.open_choose(field);
            return;
        }
        match &mut self.mode {
            Mode::Shortcut(draft) => {
                activate_shortcut_field(draft);
            }
            Mode::Hotkey(draft) => match draft.selected {
                0 => draft.enabled = !draft.enabled,
                3 => self.start_capture(cx),
                HOLD_FIELD if !self.hold.editing(&()) => self.hold.begin((), &draft.hold_number()),
                OS_ONLY_FIELD => draft.os_only = !draft.os_only,
                _ => {}
            },
            Mode::List => {}
        }
    }

    fn editor_selected(&self) -> usize {
        match &self.mode {
            Mode::Shortcut(draft) => draft.selected,
            Mode::Hotkey(draft) => draft.selected,
            Mode::List => usize::MAX,
        }
    }

    fn select_field_at(&self, field: usize) -> Option<SelectField> {
        match &self.mode {
            Mode::Shortcut(draft) if draft.managed.is_none() => match (draft.action_kind, field) {
                (_, 3) => Some(SelectField::ActionKind),
                (ShortcutActionKind::App, 4) => Some(SelectField::TargetKind),
                (ShortcutActionKind::Url, 6) if draft.browser_override => {
                    Some(SelectField::BrowserKind)
                }
                _ => None,
            },
            Mode::Hotkey(_) => match field {
                1 => Some(SelectField::Plugin),
                2 => Some(SelectField::Action),
                SWITCH_FIELD => Some(SelectField::Switch),
                _ => None,
            },
            _ => None,
        }
    }

    fn draft_actions(&self) -> Vec<ActionOption> {
        let Mode::Hotkey(draft) = &self.mode else {
            return Vec::new();
        };
        let Some(plugin) = self.current_plugin(&draft.plugin_uid) else {
            return Vec::new();
        };
        action_cards(plugin, &self.hotkeys, draft.original_id.as_deref())
    }

    fn draft_sides(&self) -> Vec<(SwitchSide, String)> {
        mode_sides(&self.mode, &self.plugins, &self.hotkeys)
    }

    fn choose_count(&self, select: SelectField) -> usize {
        self.choose_options(select).len()
    }

    fn choose_options(&self, select: SelectField) -> Vec<(String, Option<String>)> {
        match select {
            SelectField::ActionKind => [ShortcutActionKind::App, ShortcutActionKind::Url]
                .iter()
                .map(|kind| (kind.label().to_string(), Some(kind.picture().to_string())))
                .collect(),
            SelectField::TargetKind => AppRefKind::ALL
                .iter()
                .map(|kind| (kind.label().to_string(), Some(kind.picture().to_string())))
                .collect(),
            SelectField::BrowserKind => AppRefKind::ALL
                .iter()
                .map(|kind| {
                    (
                        kind.label().to_string(),
                        Some(kind.browser_picture().to_string()),
                    )
                })
                .collect(),
            SelectField::Plugin => self
                .plugins
                .iter()
                .map(|plugin| (plugin.name.clone(), plugin.picture.clone()))
                .collect(),
            SelectField::Action => self
                .draft_actions()
                .into_iter()
                .map(|action| (action.label, action.picture))
                .collect(),
            SelectField::Switch => self
                .draft_sides()
                .into_iter()
                .map(|(side, _)| (side.label().to_string(), Some(side.picture().to_string())))
                .collect(),
        }
    }

    fn select_art(&self, index: usize, value: &str) -> String {
        match self.select_field_at(index) {
            Some(select) => chosen_art(
                &choose_arts(&self.choose_options(select)),
                mode_select_index(&self.mode, select, &self.plugins, &self.hotkeys),
                value,
            ),
            None => chosen_art(&[], None, value),
        }
    }

    fn choose_saved(&self, select: SelectField) -> Option<usize> {
        let editor = self.editor.as_ref()?;
        match (&self.mode, &editor.initial) {
            (Mode::Hotkey(current), Mode::Hotkey(initial)) => {
                if initial.original_id.is_none()
                    || (select == SelectField::Action && current.plugin_uid != initial.plugin_uid)
                    || (select == SelectField::Switch
                        && !self
                            .current_plugin(&current.plugin_uid)
                            .is_some_and(|plugin| {
                                current.plugin_uid == initial.plugin_uid
                                    && same_card(plugin, &current.action, &initial.action)
                            }))
                {
                    return None;
                }
            }
            (_, Mode::Shortcut(initial)) => {
                if initial.original_id.is_none()
                    || (select == SelectField::TargetKind
                        && initial.action_kind != ShortcutActionKind::App)
                    || (select == SelectField::BrowserKind
                        && (initial.action_kind != ShortcutActionKind::Url
                            || !initial.browser_override))
                {
                    return None;
                }
            }
            _ => return None,
        }
        mode_select_index(&editor.initial, select, &self.plugins, &self.hotkeys)
    }

    fn select_index(&self, select: SelectField) -> usize {
        mode_select_index(&self.mode, select, &self.plugins, &self.hotkeys).unwrap_or(0)
    }

    fn open_choose(&mut self, field: usize) {
        let Some(select) = self.select_field_at(field) else {
            return;
        };
        if self.choose_count(select) == 0 {
            return;
        }
        let highlighted = self.select_index(select);
        let mark = self.field_mark(field);
        if let Some(editor) = self.editor.as_mut() {
            editor.choose = Some(ToolChoose {
                field,
                select,
                highlighted,
            });
        }
        self.marks.push(mark);
        self.editor_transition.push();
    }

    fn close_choose(&mut self, cx: &mut Context<Self>) {
        let Some(choose) = self.editor.as_mut().and_then(|editor| editor.choose.take()) else {
            return;
        };
        self.choose_closing = Some(choose);
        self.marks.pop();
        self.editor_transition.leave();
        deck::after_transition(cx, |view, cx| {
            view.choose_closing = None;
            cx.notify();
        });
    }

    fn drop_choose(&mut self) {
        if let Some(editor) = self.editor.as_mut() {
            editor.choose = None;
        }
        self.choose_closing = None;
        self.editor_transition.leave();
        self.marks.truncate(EDITOR_DEPTH);
    }

    fn choose_index(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(choose) = self.editor.as_ref().and_then(|editor| editor.choose) else {
            return;
        };
        self.apply_choice(choose.field, index);
        self.close_choose(cx);
    }

    fn apply_choice(&mut self, field: usize, choice: usize) {
        let Some(select) = self.select_field_at(field) else {
            return;
        };
        match select {
            SelectField::ActionKind => {
                let kinds = [ShortcutActionKind::App, ShortcutActionKind::Url];
                if let (Mode::Shortcut(draft), Some(kind)) = (&mut self.mode, kinds.get(choice)) {
                    draft.action_kind = *kind;
                    let count = draft.field_count();
                    draft.selected = draft.selected.min(count.saturating_sub(1));
                }
            }
            SelectField::TargetKind => {
                if let (Mode::Shortcut(draft), Some(kind)) =
                    (&mut self.mode, AppRefKind::ALL.get(choice))
                {
                    draft.target_kind = *kind;
                }
            }
            SelectField::BrowserKind => {
                if let (Mode::Shortcut(draft), Some(kind)) =
                    (&mut self.mode, AppRefKind::ALL.get(choice))
                {
                    draft.browser_kind = *kind;
                }
            }
            SelectField::Plugin => {
                let Some(plugin) = self.plugins.get(choice).cloned() else {
                    return;
                };
                if let Mode::Hotkey(draft) = &mut self.mode {
                    if draft.plugin_uid != plugin.uid {
                        let action =
                            action_cards(&plugin, &self.hotkeys, draft.original_id.as_deref())
                                .first()
                                .map(|action| action.id.clone())
                                .unwrap_or_default();
                        draft.plugin_uid = plugin.uid.clone();
                        draft.action = action;
                    }
                }
            }
            SelectField::Action => {
                let Some(action) = self.draft_actions().get(choice).cloned() else {
                    return;
                };
                let plugins = &self.plugins;
                if let Mode::Hotkey(draft) = &mut self.mode {
                    let kept = plugins
                        .iter()
                        .find(|plugin| plugin.uid == draft.plugin_uid)
                        .is_some_and(|plugin| same_card(plugin, &draft.action, &action.id));
                    if !kept {
                        draft.action = action.id;
                    }
                }
            }
            SelectField::Switch => {
                let Some((_, action)) = self.draft_sides().into_iter().nth(choice) else {
                    return;
                };
                if let Mode::Hotkey(draft) = &mut self.mode {
                    draft.action = action;
                }
            }
        }
    }

    fn editor_changed(&self) -> bool {
        let Some(editor) = &self.editor else {
            return false;
        };
        match (&self.mode, &editor.initial) {
            (Mode::Shortcut(draft), Mode::Shortcut(initial)) => !draft.same_values(initial),
            (Mode::Hotkey(draft), Mode::Hotkey(initial)) => !draft.same_values(initial),
            _ => false,
        }
    }

    fn editor_first_empty(&self) -> Option<(usize, &'static str)> {
        match &self.mode {
            Mode::Shortcut(draft) => draft.first_empty(),
            Mode::Hotkey(draft) => draft.first_empty(),
            Mode::List => None,
        }
    }

    fn editor_question(&self) -> Option<SettingsQuestion<EditorAnswer>> {
        let question = EditorQuestion::for_empty(self.editor_first_empty());
        let crumb = self.editor_crumb();
        match &self.mode {
            Mode::Shortcut(draft) => {
                let name = draft.original_id.as_ref().map(|_| crumb.as_str());
                let card = editor_question(question, "shortcut", name);
                let target = draft.target.trim();
                Some(match name {
                    Some(name)
                        if question == EditorQuestion::Save
                            && draft.action_kind == ShortcutActionKind::Url
                            && !target.is_empty() =>
                    {
                        card.detail(
                            EditorAnswer::Save,
                            format!("{name} opens {target} from now on."),
                        )
                    }
                    _ => card,
                })
            }
            Mode::Hotkey(draft) => {
                let name = draft.original_id.as_ref().map(|_| crumb.as_str());
                Some(editor_question(question, "hotkey", name))
            }
            Mode::List => None,
        }
    }

    fn open_question(&mut self) {
        let Some(question) = self.editor_question() else {
            return;
        };
        let mark = self.field_mark(self.editor_selected());
        let Some(editor) = self.editor.as_mut() else {
            return;
        };
        if editor.question.is_some() {
            return;
        }
        editor.question = Some(question);
        self.question_closing = None;
        self.marks.truncate(EDITOR_DEPTH);
        self.marks.push(mark);
        self.editor_transition.push();
    }

    fn close_question(&mut self, cx: &mut Context<Self>) {
        let Some(question) = self
            .editor
            .as_mut()
            .and_then(|editor| editor.question.take())
        else {
            return;
        };
        self.question_closing = Some(question);
        self.marks.truncate(EDITOR_DEPTH);
        self.editor_transition.leave();
        deck::after_transition(cx, |view, cx| {
            view.question_closing = None;
            cx.notify();
        });
    }

    fn drop_question(&mut self) {
        if let Some(editor) = self.editor.as_mut() {
            editor.question = None;
        }
        self.question_closing = None;
        self.editor_transition.leave();
        self.marks.truncate(EDITOR_DEPTH);
    }

    fn question_busy(&mut self, busy: bool) {
        if let Some(question) = self
            .editor
            .as_mut()
            .and_then(|editor| editor.question.as_mut())
        {
            question.set_busy(busy.then_some(EditorAnswer::Save));
        }
    }

    fn escape_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editor_changed() {
            self.open_question();
        } else {
            self.escape(window, cx);
        }
    }

    fn render_question_page(
        &self,
        question: &SettingsQuestion<EditorAnswer>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        question
            .render(
                "native-tools-question",
                self.body_focused,
                qol_gpui::kit::kit(),
                |answer| {
                    cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.answer_question(answer, cx);
                        cx.notify();
                    })
                },
            )
            .into_any_element()
    }

    fn card_hints(&self, now: Moment) -> Option<CustomHints> {
        let editor = self.editor.as_ref().filter(|_| now != Moment::Recording)?;
        if let Some(question) = &editor.question {
            return Some(question.hints());
        }
        let choose = editor.choose.filter(|_| now != Moment::Waiting)?;
        Some(self.choose_moment(choose).hints())
    }

    fn capture_recording(&self) -> bool {
        matches!(&self.mode, Mode::Hotkey(draft) if draft.recording)
    }

    fn render_choose_page(&self, choose: ToolChoose, cx: &mut Context<Self>) -> AnyElement {
        let kit = qol_gpui::kit::kit();
        let options = self.choose_options(choose.select);
        let arts = choose_arts(&options);
        let layout = tile_layout(arts.len());
        let context = PictureContext::for_accent(
            qol_theme::runtime_theme().mode,
            qol_theme::runtime_accent_key(),
        );
        let saved = self.choose_saved(choose.select);
        let mut tiles = Vec::with_capacity(arts.len());
        for (index, ((name, _), art)) in options.iter().zip(arts).enumerate() {
            tiles.push(
                SettingsTile::new(
                    ("native-tools-choose-tile", index),
                    name.clone(),
                    art,
                    layout,
                    context,
                    kit,
                )
                .highlighted(index == choose.highlighted && self.body_focused)
                .ticked(saved == Some(index))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.choose_index(index, cx);
                    cx.notify();
                }))
                .into_any_element(),
            );
        }
        let mut body = div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(qol_theme::SPACE_TIGHT))
            .child(
                SettingsGroupHeader::new(
                    choose_label(choose.select),
                    Some(choose_sub_header(choose.select).into()),
                    kit,
                )
                .current(self.body_focused),
            );
        for row in settings_tile_rows(layout.per_row, tiles) {
            body = body.child(row);
        }
        body.into_any_element()
    }
}

fn choose_arts(options: &[(String, Option<String>)]) -> Vec<TileArt> {
    let names = options
        .iter()
        .map(|(name, _)| name.as_str())
        .collect::<Vec<_>>();
    let pictures = options
        .iter()
        .map(|(_, picture)| picture.as_deref())
        .collect::<Vec<_>>();
    tile_arts(&names, &pictures)
}

fn chosen_art(arts: &[TileArt], position: Option<usize>, value: &str) -> String {
    if let Some(TileArt::Picture(spec)) = position.and_then(|at| arts.get(at)) {
        return spec.clone();
    }
    tile_art(value)
}

impl CustomSettingsBreadcrumbs for NativeToolsView {
    fn settings_breadcrumbs(&self) -> Vec<SettingsDestination> {
        let Some(editor) = &self.editor else {
            return Vec::new();
        };
        let choose = editor.choose.map(|choose| choose.select);
        let question = editor
            .question
            .as_ref()
            .map(|question| question.title().as_str());
        breadcrumbs(&editor.crumb, choose, question)
    }

    fn settings_hints(&self) -> Option<CustomHints> {
        let now = self.moment();
        if let Some(hints) = self.card_hints(now) {
            return Some(hints);
        }
        let mut hints = KEYS.settings_hints(&now);
        if now == Moment::Waiting && self.editor.is_some() {
            hints.left.push(words::saving());
        }
        Some(hints)
    }
}

fn breadcrumbs(
    crumb: &str,
    choose: Option<SelectField>,
    question: Option<&str>,
) -> Vec<SettingsDestination> {
    let mut destinations = Vec::new();
    if let Ok(destination) = SettingsDestination::new(crumb) {
        destinations.push(destination);
    }
    if let Some(select) = choose {
        if let Ok(destination) = SettingsDestination::new(choose_label(select)) {
            destinations.push(destination);
        }
    }
    if let Some(destination) = question.and_then(|title| SettingsDestination::new(title).ok()) {
        destinations.push(destination);
    }
    destinations
}

fn mode_crumb(mode: &Mode, plugins: &[PluginOption]) -> String {
    match mode {
        Mode::List => "add".to_string(),
        Mode::Shortcut(draft) => draft.crumb(),
        Mode::Hotkey(draft) => hotkey_crumb(draft, plugins),
    }
}

fn hotkey_crumb(draft: &HotkeyDraft, plugins: &[PluginOption]) -> String {
    if draft.original_id.is_none() {
        return "add".to_string();
    }
    let label = plugins
        .iter()
        .find(|plugin| plugin.uid == draft.plugin_uid)
        .and_then(|plugin| plugin.saved_action(&draft.action))
        .map(|action| action.label.clone());
    match label {
        Some(label) => label,
        None if draft.action.is_empty() => "hotkey".to_string(),
        None => draft.action.clone(),
    }
}

fn field_label(
    label: (&'static str, &'static str),
    row: RowGround,
    kit: qol_gpui::kit::Kit,
) -> Div {
    settings_label_group(label.0, Some(label.1.into()), row, kit)
}

fn choose_label(select: SelectField) -> &'static str {
    match select {
        SelectField::ActionKind | SelectField::Action => "Action",
        SelectField::TargetKind => "Find app by",
        SelectField::BrowserKind => "Find browser by",
        SelectField::Plugin => "Plugin",
        SelectField::Switch => "Switch",
    }
}

fn choose_sub_header(select: SelectField) -> &'static str {
    match select {
        SelectField::ActionKind => "What the shortcut does.",
        SelectField::TargetKind => "How qol finds the app.",
        SelectField::BrowserKind => "How qol finds the browser.",
        SelectField::Plugin => "Which plugin the hotkey runs.",
        SelectField::Action => "What the hotkey does.",
        SelectField::Switch => "Flip it each time, or only turn it on or off.",
    }
}

fn mode_sides(
    mode: &Mode,
    plugins: &[PluginOption],
    hotkeys: &[HotkeyBinding],
) -> Vec<(SwitchSide, String)> {
    let Mode::Hotkey(draft) = mode else {
        return Vec::new();
    };
    plugins
        .iter()
        .find(|plugin| plugin.uid == draft.plugin_uid)
        .and_then(|plugin| {
            let toggle = switch_of(plugin, &draft.action)?;
            let free = available_actions(plugin, hotkeys, draft.original_id.as_deref());
            Some(switch_sides(toggle, &free))
        })
        .unwrap_or_default()
}

fn mode_select_index(
    mode: &Mode,
    select: SelectField,
    plugins: &[PluginOption],
    hotkeys: &[HotkeyBinding],
) -> Option<usize> {
    match (mode, select) {
        (Mode::Shortcut(draft), SelectField::ActionKind) => {
            Some(usize::from(draft.action_kind == ShortcutActionKind::Url))
        }
        (Mode::Shortcut(draft), SelectField::TargetKind) => AppRefKind::ALL
            .iter()
            .position(|kind| *kind == draft.target_kind),
        (Mode::Shortcut(draft), SelectField::BrowserKind) => AppRefKind::ALL
            .iter()
            .position(|kind| *kind == draft.browser_kind),
        (Mode::Hotkey(draft), SelectField::Plugin) => plugins
            .iter()
            .position(|plugin| plugin.uid == draft.plugin_uid),
        (Mode::Hotkey(draft), SelectField::Action) => {
            let plugin = plugins
                .iter()
                .find(|plugin| plugin.uid == draft.plugin_uid)?;
            action_cards(plugin, hotkeys, draft.original_id.as_deref())
                .iter()
                .position(|card| same_card(plugin, &card.id, &draft.action))
        }
        (Mode::Hotkey(draft), SelectField::Switch) => mode_sides(mode, plugins, hotkeys)
            .iter()
            .position(|(_, id)| *id == draft.action),
        _ => None,
    }
}

fn shortcut_field_is_text(draft: &ShortcutDraft, selected: usize) -> bool {
    match (draft.action_kind, selected) {
        (_, 2) => true,
        (ShortcutActionKind::App, 5) => true,
        (ShortcutActionKind::Url, 4) => true,
        (ShortcutActionKind::Url, 7) => draft.browser_override,
        _ => false,
    }
}

fn shortcut_item(shortcut: &Shortcut) -> Item {
    if shortcut_is_managed(shortcut) {
        Item::Managed
    } else {
        Item::Own
    }
}

fn shortcut_field(draft: &ShortcutDraft) -> Field {
    if !shortcut_field_is_text(draft, draft.selected) {
        return Field::Toggle;
    }
    Field::Text {
        last: draft.selected + 1 >= draft.field_count(),
    }
}

fn hotkey_field(draft: &HotkeyDraft, hold: &CompactSlider) -> Field {
    match draft.selected {
        3 => Field::Record,
        HOLD_FIELD if hold.editing(&()) => Field::HoldEditing,
        HOLD_FIELD => Field::Hold,
        _ => Field::Toggle,
    }
}

fn asked_keystroke(keystroke: &Keystroke, now: Moment) -> Keystroke {
    let modifiers = match (now, keystroke.key.as_str()) {
        (Moment::Recording, "escape") => Modifiers::none(),
        (Moment::Editor(_), "enter") if modifier_is_secondary(&keystroke.modifiers) => {
            Modifiers::secondary_key()
        }
        _ => keystroke.modifiers,
    };
    Keystroke {
        modifiers,
        ..keystroke.clone()
    }
}

impl Focusable for NativeToolsView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for NativeToolsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_editor_text();
        self.sync_lists();
        self.body_focused = self.focus_handle.is_focused(window);
        div()
            .id("qol-native-shortcuts-hotkeys-body")
            .track_focus(&self.focus_handle)
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .on_key_down(
                cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    this.on_key(event, window, cx)
                }),
            )
            .child(
                div()
                    .id("qol-native-shortcuts-hotkeys-content")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(self.measure_body_bounds())
                    .child(self.render_body(cx)),
            )
    }
}

fn clamp_selection(selected: usize, count: usize) -> usize {
    selected.min(count.saturating_sub(1))
}

fn hold_slider(view: &mut NativeToolsView) -> &mut CompactSlider {
    &mut view.hold
}

fn hold_changed(
    view: &mut NativeToolsView,
    change: SliderChange,
    _cx: &mut Context<NativeToolsView>,
) {
    let (SliderChange::Preview(value) | SliderChange::Commit(value)) = change;
    if let Mode::Hotkey(draft) = &mut view.mode {
        draft.set_hold(value);
    }
}

fn hotkey_form_key(
    draft: &mut HotkeyDraft,
    hold: &mut CompactSlider,
    fields: &[usize],
    keystroke: &Keystroke,
    clipboard: &dyn text_edit::Clipboard,
) -> HoldKey {
    let mut selected = draft.selected;
    let typing = hold.editing(&());
    if navigate_form_key(&mut selected, fields, keystroke, typing) {
        draft.commit_hold_edit(hold);
        draft.selected = selected;
        return HoldKey::Held;
    }
    if draft.selected != HOLD_FIELD {
        return HoldKey::Passed;
    }
    draft.hold_key(hold, keystroke, clipboard)
}

fn navigate_form_key(
    selected: &mut usize,
    fields: &[usize],
    keystroke: &Keystroke,
    typing: bool,
) -> bool {
    if intent(&keystroke.key) == Some(Intent::Tab) {
        let direction = if keystroke.modifiers.shift { -1 } else { 1 };
        *selected = wrapping_visible_row(fields, *selected, direction);
        return true;
    }
    let step = if typing {
        ListStep::beside_text(keystroke)
    } else {
        ListStep::of(keystroke)
    };
    let Some(step) = step else {
        return false;
    };
    if let Some(field) = step.walk(fields, *selected, fields.len()) {
        *selected = field;
    }
    true
}

fn hotkey_detail(action: &str, hold_ms: Option<u32>, os_only: bool, elsewhere: bool) -> String {
    let mut detail = action.to_string();
    if let Some(hold_ms) = hold_ms {
        detail.push_str(&format!(" · hold {hold_ms} ms"));
    }
    if elsewhere {
        detail.push_str(" · not on this kind of computer");
        return detail;
    }
    if os_only {
        detail.push_str(" · this kind of computer only");
    }
    detail
}

fn sync_shortcut_target(draft: &mut ShortcutDraft, field: &TextField) {
    if let Some(value) = shortcut_text_target(draft) {
        value.clear();
        value.push_str(field.text());
    }
}

fn activate_shortcut_field(draft: &mut ShortcutDraft) {
    match draft.selected {
        0 => draft.enabled = !draft.enabled,
        1 => draft.export_to_launcher = !draft.export_to_launcher,
        5 if draft.action_kind == ShortcutActionKind::Url => {
            draft.browser_override = !draft.browser_override;
        }
        _ => return,
    }
    let count = draft.field_count();
    draft.selected = draft.selected.min(count.saturating_sub(1));
}

fn shortcut_text_target_key(draft: &ShortcutDraft) -> Option<(usize, ShortcutActionKind, bool)> {
    let editing = shortcut_field_is_text(draft, draft.selected);
    editing.then_some((draft.selected, draft.action_kind, draft.browser_override))
}

fn shortcut_text_target(draft: &mut ShortcutDraft) -> Option<&mut String> {
    match (draft.action_kind, draft.selected) {
        (_, 2) => Some(&mut draft.name),
        (ShortcutActionKind::App, 5) => Some(&mut draft.target),
        (ShortcutActionKind::Url, 4) => Some(&mut draft.target),
        (ShortcutActionKind::Url, 7) if draft.browser_override => Some(&mut draft.browser),
        _ => None,
    }
}

fn app_placeholder(kind: AppRefKind) -> &'static str {
    match kind {
        AppRefKind::BundleId => "com.example.App",
        AppRefKind::Name => "App name",
        AppRefKind::Path => "Path to the app",
    }
}

#[cfg(test)]
mod breadcrumb_tests {
    use super::{
        breadcrumbs, mode_crumb, ActionOption, HotkeyDraft, Mode, PluginOption, SelectField,
        SettingsDestination, ShortcutDraft,
    };

    fn labels(destinations: &[SettingsDestination]) -> Vec<String> {
        destinations
            .iter()
            .map(|destination| destination.label().to_string())
            .collect()
    }

    fn plugin() -> PluginOption {
        PluginOption {
            uid: "plugin-a".to_string(),
            name: "Alt Tab".to_string(),
            loaded: true,
            picture: Some("mark:alt-tab".to_string()),
            actions: vec![ActionOption {
                id: "open".to_string(),
                label: "Open Switcher".to_string(),
                picture: Some("next-window".to_string()),
                hotkey: true,
                switch: None,
            }],
            elsewhere: vec![ActionOption {
                id: "peek".to_string(),
                label: "Peek at desktop".to_string(),
                picture: None,
                hotkey: true,
                switch: None,
            }],
        }
    }

    #[test]
    fn new_editors_trail_add() {
        let shortcut = Mode::Shortcut(ShortcutDraft::blank());
        assert_eq!(
            labels(&breadcrumbs(&mode_crumb(&shortcut, &[]), None, None)),
            ["add"]
        );
        let hotkey = Mode::Hotkey(HotkeyDraft::blank(&[], &[]));
        assert_eq!(
            labels(&breadcrumbs(&mode_crumb(&hotkey, &[]), None, None)),
            ["add"]
        );
    }

    #[test]
    fn an_existing_shortcut_trails_its_name() {
        let mut draft = ShortcutDraft::blank();
        draft.original_id = Some("docs".to_string());
        draft.name = "  Docs  ".to_string();
        let mode = Mode::Shortcut(draft);
        assert_eq!(
            labels(&breadcrumbs(&mode_crumb(&mode, &[]), None, None)),
            ["Docs"]
        );
    }

    #[test]
    fn a_hotkey_trails_its_action_label() {
        let plugins = [plugin()];
        let mut draft = HotkeyDraft::blank(&plugins, &[]);
        draft.original_id = Some("hk-1".to_string());
        let mode = Mode::Hotkey(draft);
        assert_eq!(
            labels(&breadcrumbs(&mode_crumb(&mode, &plugins), None, None)),
            ["Open Switcher"]
        );
    }

    #[test]
    fn a_saved_hotkey_keeps_the_name_of_an_action_of_another_system() {
        let plugins = [plugin()];
        let mut draft = HotkeyDraft::blank(&plugins, &[]);
        draft.original_id = Some("hk-1".to_string());
        draft.action = "peek".to_string();
        assert_eq!(
            mode_crumb(&Mode::Hotkey(draft), &plugins),
            "Peek at desktop"
        );
        for (action, elsewhere) in [("open", false), ("peek", true)] {
            assert_eq!(plugins[0].runs_elsewhere(action), elsewhere, "{action}");
        }
    }

    #[test]
    fn a_choose_card_appends_its_label() {
        assert_eq!(
            labels(&breadcrumbs("Docs", Some(SelectField::TargetKind), None)),
            ["Docs", "Find app by"]
        );
    }

    #[test]
    fn a_question_card_appends_its_title() {
        assert_eq!(
            labels(&breadcrumbs("Docs", None, Some("save changes"))),
            ["Docs", "save changes"]
        );
    }
}

#[cfg(test)]
mod hotkey_field_tests {
    use gpui::Keystroke;
    use qol_gpui::settings_panel::number_slider::CompactSlider;
    use qol_gpui::text_edit::MemoryClipboard;

    use super::{
        hotkey_detail, hotkey_form_key, navigate_form_key, HoldKey, HotkeyDraft, HOLD_FIELD,
        HOTKEY_FIELDS, OS_ONLY_FIELD, SWITCH_FIELD, SWITCH_HOTKEY_FIELDS,
    };

    fn press(selected: usize, key: &str, shift: bool) -> (usize, bool) {
        let mut selected = selected;
        let mut keystroke = Keystroke::parse(key).expect("a readable key");
        keystroke.modifiers.shift = shift;
        let handled = navigate_form_key(&mut selected, HOTKEY_FIELDS, &keystroke, false);
        (selected, handled)
    }

    #[test]
    fn down_walks_every_field_in_order_and_stops_at_the_last() {
        let mut at = 0;
        let mut seen = vec![at];
        for _ in 0..HOTKEY_FIELDS.len() + 2 {
            at = press(at, "down", false).0;
            if seen.last() != Some(&at) {
                seen.push(at);
            }
        }
        assert_eq!(seen, [0, 1, 2, 3, HOLD_FIELD, OS_ONLY_FIELD]);
    }

    #[test]
    fn a_switch_action_adds_its_row_right_under_the_action() {
        let mut at = 0;
        let mut seen = vec![at];
        let down = Keystroke::parse("down").expect("a readable key");
        for _ in SWITCH_HOTKEY_FIELDS {
            navigate_form_key(&mut at, SWITCH_HOTKEY_FIELDS, &down, false);
            if seen.last() != Some(&at) {
                seen.push(at);
            }
        }
        assert_eq!(seen, SWITCH_HOTKEY_FIELDS);
        assert_eq!(seen[2..5], [2, SWITCH_FIELD, 3]);
    }

    #[test]
    fn up_walks_back_through_the_hold_field_and_stops_at_the_first() {
        assert_eq!(press(OS_ONLY_FIELD, "up", false), (HOLD_FIELD, true));
        assert_eq!(press(HOLD_FIELD, "up", false), (3, true));
        assert_eq!(press(0, "up", false), (0, true));
    }

    #[test]
    fn home_and_end_reach_the_first_and_last_field() {
        assert_eq!(press(3, "home", false), (0, true));
        assert_eq!(press(3, "pageup", false), (0, true));
        assert_eq!(press(0, "end", false), (OS_ONLY_FIELD, true));
        assert_eq!(press(0, "pagedown", false), (OS_ONLY_FIELD, true));
    }

    #[test]
    fn tab_wraps_through_all_six_fields_both_ways() {
        assert_eq!(press(3, "tab", false), (HOLD_FIELD, true));
        assert_eq!(press(HOLD_FIELD, "tab", false), (OS_ONLY_FIELD, true));
        assert_eq!(press(OS_ONLY_FIELD, "tab", false), (0, true));
        assert_eq!(press(0, "tab", true), (OS_ONLY_FIELD, true));
        assert_eq!(press(OS_ONLY_FIELD, "tab", true), (HOLD_FIELD, true));
    }

    #[test]
    fn keys_the_hold_row_owns_never_move_the_cursor() {
        for key in ["left", "right", "enter", "space", "1"] {
            assert_eq!(press(HOLD_FIELD, key, false), (HOLD_FIELD, false), "{key}");
        }
    }

    fn editor_key(draft: &mut HotkeyDraft, hold: &mut CompactSlider, key: &str) -> HoldKey {
        let keystroke = Keystroke {
            key: key.to_string(),
            ..Keystroke::default()
        }
        .with_simulated_ime();
        hotkey_form_key(
            draft,
            hold,
            HOTKEY_FIELDS,
            &keystroke,
            &MemoryClipboard::default(),
        )
    }

    #[test]
    fn the_editor_keys_walk_every_field_and_step_into_the_hold_row() {
        let moved = HoldKey::Held;
        let mut draft = HotkeyDraft::blank(&[], &[]);
        let mut hold = CompactSlider::default();
        draft.selected = 0;
        let mut seen = vec![draft.selected];
        for _ in 0..HOTKEY_FIELDS.len() + 1 {
            assert_eq!(editor_key(&mut draft, &mut hold, "down"), moved);
            if seen.last() != Some(&draft.selected) {
                seen.push(draft.selected);
            }
        }
        assert_eq!(seen, [0, 1, 2, 3, HOLD_FIELD, OS_ONLY_FIELD]);
        assert_eq!(editor_key(&mut draft, &mut hold, "enter"), HoldKey::Passed);
        assert_eq!(editor_key(&mut draft, &mut hold, "up"), moved);
        assert_eq!(draft.selected, HOLD_FIELD);
        assert_eq!(editor_key(&mut draft, &mut hold, "enter"), moved);
        assert!(hold.editing(&()));
        for digit in ["7", "5", "0"] {
            editor_key(&mut draft, &mut hold, digit);
        }
        assert_eq!(draft.hold_ms, None, "typing only previews");
        assert_eq!(editor_key(&mut draft, &mut hold, "tab"), moved);
        assert_eq!(draft.selected, OS_ONLY_FIELD);
        assert_eq!(draft.hold_ms, Some(750), "leaving the row applies the edit");
        assert!(!hold.editing(&()));
        assert_eq!(editor_key(&mut draft, &mut hold, "escape"), HoldKey::Passed);
    }

    #[test]
    fn typing_a_hold_time_then_enter_stores_it_and_zero_stores_none() {
        let cases: [(&[&'static str], Option<u32>, usize); 7] = [
            (
                &["enter", "1", "5", "0", "0", "enter"],
                Some(1500),
                HOLD_FIELD,
            ),
            (&["enter", "0", "enter"], None, HOLD_FIELD),
            (
                &["enter", "2", "0", "0", "0", "down"],
                Some(2000),
                OS_ONLY_FIELD,
            ),
            (&["enter", "2", "0", "0", "0", "escape"], None, HOLD_FIELD),
            (&["enter", "right", "right", "enter"], Some(100), HOLD_FIELD),
            (&["enter", "end", "enter"], Some(3000), HOLD_FIELD),
            (&["space", "4", "5", "enter"], Some(50), HOLD_FIELD),
        ];
        for (keys, stored, selected) in cases {
            let mut draft = HotkeyDraft::blank(&[], &[]);
            let mut hold = CompactSlider::default();
            draft.selected = HOLD_FIELD;
            for key in keys {
                editor_key(&mut draft, &mut hold, key);
            }
            assert_eq!(draft.hold_ms, stored, "{keys:?}");
            assert_eq!(draft.selected, selected, "{keys:?}");
            assert!(!hold.editing(&()), "{keys:?}");
        }
        let mut held = HotkeyDraft::blank(&[], &[]);
        let mut hold = CompactSlider::default();
        held.selected = HOLD_FIELD;
        held.hold_ms = Some(1500);
        for key in ["enter", "0", "enter"] {
            editor_key(&mut held, &mut hold, key);
        }
        assert_eq!(held.build(1).hold_ms, None);
    }

    #[test]
    fn the_list_detail_adds_the_hold_before_the_computer_suffix() {
        for (hold_ms, os_only, elsewhere, added) in [
            (None, false, false, ""),
            (Some(1000), false, false, " · hold 1000 ms"),
            (None, true, false, " · this kind of computer only"),
            (
                Some(250),
                true,
                false,
                " · hold 250 ms · this kind of computer only",
            ),
            (None, false, true, " · not on this kind of computer"),
            (None, true, true, " · not on this kind of computer"),
        ] {
            assert_eq!(
                hotkey_detail("Take Screenshot", hold_ms, os_only, elsewhere),
                format!("Take Screenshot{added}")
            );
        }
    }
}

#[cfg(test)]
mod moment_tests {
    use gpui::Keystroke;
    use qol_gpui::settings_panel::number_slider::CompactSlider;

    use super::{
        asked_keystroke, hotkey_field, shortcut_field, Field, HotkeyDraft, Moment,
        ShortcutActionKind, ShortcutDraft, HOLD_FIELD, OS_ONLY_FIELD,
    };

    #[test]
    fn only_the_last_shortcut_field_ends_the_text_walk() {
        let toggle = Field::Toggle;
        let text = |last| Field::Text { last };
        let cases = [
            (ShortcutActionKind::App, false, 0, toggle),
            (ShortcutActionKind::App, false, 2, text(false)),
            (ShortcutActionKind::App, false, 5, text(true)),
            (ShortcutActionKind::Url, false, 4, text(false)),
            (ShortcutActionKind::Url, false, 5, toggle),
            (ShortcutActionKind::Url, true, 5, toggle),
            (ShortcutActionKind::Url, true, 7, text(true)),
        ];
        for (action_kind, browser_override, selected, expected) in cases {
            let draft = ShortcutDraft {
                action_kind,
                browser_override,
                selected,
                ..ShortcutDraft::blank()
            };
            assert_eq!(
                shortcut_field(&draft),
                expected,
                "{action_kind:?} {selected}"
            );
        }
    }

    #[test]
    fn the_hold_row_changes_its_keys_while_it_is_edited() {
        let mut draft = HotkeyDraft::blank(&[], &[]);
        let mut hold = CompactSlider::default();
        for (selected, expected) in [
            (0, Field::Toggle),
            (3, Field::Record),
            (HOLD_FIELD, Field::Hold),
            (OS_ONLY_FIELD, Field::Toggle),
        ] {
            draft.selected = selected;
            assert_eq!(hotkey_field(&draft, &hold), expected, "{selected}");
        }
        draft.selected = HOLD_FIELD;
        hold.begin((), &draft.hold_number());
        assert_eq!(hotkey_field(&draft, &hold), Field::HoldEditing);
    }

    #[test]
    fn a_held_modifier_never_turns_escape_into_a_recorded_chord() {
        let held = Keystroke::parse("ctrl-escape").expect("a readable key");
        let plain = Keystroke::parse("escape").expect("a readable key");
        assert_eq!(asked_keystroke(&held, Moment::Recording), plain);
        assert_eq!(asked_keystroke(&held, Moment::Waiting), held);
        let chord = Keystroke::parse("ctrl-shift-enter").expect("a readable key");
        assert_eq!(asked_keystroke(&chord, Moment::Recording), chord);
    }
}

#[cfg(test)]
mod choose_arts_tests {
    use super::{choose_arts, chosen_art, tile_art, ShortcutActionKind, TileArt};

    #[test]
    fn choose_arts_keep_pictures_and_letter_the_rest() {
        let kinds = [ShortcutActionKind::App, ShortcutActionKind::Url]
            .iter()
            .map(|kind| (kind.label().to_string(), Some(kind.picture().to_string())))
            .collect::<Vec<_>>();
        assert_eq!(
            choose_arts(&kinds),
            [
                TileArt::Picture("launch-app".to_string()),
                TileArt::Picture("open-url".to_string()),
            ]
        );
        let plugins = [
            ("Alt Tab".to_string(), None),
            ("Launcher".to_string(), None),
        ];
        assert_eq!(
            choose_arts(&plugins),
            [
                TileArt::Picture("letters:AT".to_string()),
                TileArt::Picture("letters:L".to_string()),
            ]
        );
    }

    #[test]
    fn chosen_art_letters_a_value_that_is_not_an_option() {
        let options = [
            ("Launch App".to_string(), Some("launch-app".to_string())),
            ("Open URL".to_string(), Some("open-url".to_string())),
        ];
        let arts = choose_arts(&options);
        let second = chosen_art(&arts, Some(1), "No available plugin");
        assert_eq!(second, "open-url");
        let letters = tile_art("No available plugin");
        let missing = chosen_art(&arts, None, "No available plugin");
        assert_eq!(missing, letters);
        let out_of_range = chosen_art(&arts, Some(5), "No available plugin");
        assert_eq!(out_of_range, letters);
    }
}
