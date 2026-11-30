use qol_gpui::key::Key;
use qol_gpui::kit::Chip;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

use gpui::prelude::*;
use gpui::*;
use qol_gpui::deck;
use qol_gpui::pictures::PictureContext;
use qol_gpui::scroll_list::{wheel_steps, ListHeight, ScrollList};
use qol_gpui::settings_panel::commit::words;
use qol_gpui::settings_panel::components::{
    choose_hints, choose_step, settings_busy_message, settings_description, settings_label,
    settings_label_group, settings_message, settings_page, settings_tag,
    settings_tagged_label_group, settings_tile_rows, settings_value_group, tile_arts, tile_layout,
    ChoiceArt, QuestionKey, RowGround, SettingsGroupHeader, SettingsHint, SettingsKeyCombination,
    SettingsQuestion, SettingsRow, SettingsTextField, SettingsTile, SettingsToggle,
    SettingsValueTone, SettingsWell, TileArt,
};
use qol_gpui::settings_panel::number_slider::{
    compact_track, NumberRelease, NumberSlider, Scrub, SliderField,
};
use qol_gpui::settings_panel::{
    adjacent_visible_row, escape_step, intent, settings_list, wrapping_visible_row, CustomHints,
    CustomPanelCallback, CustomPanelNoticeTone, CustomPanelNotifier, CustomSettingsBreadcrumbs,
    EscapeStep, Intent, SettingsDestination, SETTINGS_LIST_GAP,
};
use qol_gpui::surface::SurfaceDismisser;
use qol_gpui::text_edit::{self, TextField};

use crate::hotkeys::HotkeyBinding;
use crate::shortcuts::model::Shortcut;

use super::data::{self, ActionOption, PluginOption, RegistrationError};
use super::model::{
    available_actions, chord_from_keystroke, editor_question, modifier_is_secondary,
    shortcut_is_managed, shortcut_kind_label, shortcut_summary, AppRefKind, EditorAnswer,
    EditorQuestion, HoldKey, HotkeyDraft, ShortcutActionKind, ShortcutDraft, ToolKind, HOLD_FIELD,
    HOTKEY_FIELDS, OS_ONLY_FIELD,
};

const MAX_VISIBLE: usize = 9;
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

const ROW_HEIGHT: f32 = qol_gpui::theme::HEIGHT_SETTING_ROW;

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
    editor_step: usize,
    editor_motion: Option<deck::Motion>,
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
    hold_slider: NumberSlider<usize>,
    hold_drag: Option<usize>,
    shortcuts: Vec<Shortcut>,
    hotkeys: Vec<HotkeyBinding>,
    plugins: Vec<PluginOption>,
    registration_errors: Vec<RegistrationError>,
    shortcut_list: ScrollList,
    hotkey_list: ScrollList,
    list_height: ListHeight,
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
            editor_step: 0,
            editor_motion: None,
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
            hold_slider: NumberSlider::default(),
            hold_drag: None,
            shortcuts: Vec::new(),
            hotkeys: Vec::new(),
            plugins: Vec::new(),
            registration_errors: Vec::new(),
            shortcut_list: ScrollList::new(MAX_VISIBLE),
            hotkey_list: ScrollList::new(MAX_VISIBLE),
            list_height: ListHeight::default(),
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
                        Err(error) => view.fail(&format!("{error:#}"), cx),
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn sync_lists(&mut self) {
        self.shortcut_list.sync(self.shortcuts.len() + 1);
        self.hotkey_list.sync(self.hotkeys.len() + 1);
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

    fn fit_list(&mut self) {
        let total = self.list_len();
        let measured = self.list_height.clone();
        self.list_mut()
            .fit_to(&measured, total, SETTINGS_LIST_GAP, |index| match index {
                0 => qol_gpui::theme::HEIGHT_RULE_ROW,
                _ => ROW_HEIGHT,
            });
    }

    fn list(&self) -> &ScrollList {
        match self.tool {
            ToolKind::Hotkeys => &self.hotkey_list,
            ToolKind::Shortcuts => &self.shortcut_list,
        }
    }

    fn list_mut(&mut self) -> &mut ScrollList {
        match self.tool {
            ToolKind::Hotkeys => &mut self.hotkey_list,
            ToolKind::Shortcuts => &mut self.shortcut_list,
        }
    }

    fn selected_item(&self) -> Option<usize> {
        self.list().selected.checked_sub(1)
    }

    fn set_selected_index(&mut self, index: usize) {
        let total = self.list_len();
        let list = self.list_mut();
        list.selected = index;
        list.sync(total);
    }

    fn report(&self, message: &str, cx: &mut Context<Self>) {
        (self.notify)(CustomPanelNoticeTone::Success, message.to_string(), cx);
    }

    fn fail(&self, message: &str, cx: &mut Context<Self>) {
        (self.notify)(CustomPanelNoticeTone::Failure, message.to_string(), cx);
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
        self.drop_hold_slider();
        self.editor_step = self.editor_step.wrapping_add(1);
        self.editor_motion = Some(deck::Motion::Push);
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
        self.drop_hold_slider();
        let leaving = std::mem::replace(&mut self.mode, Mode::List);
        if matches!(leaving, Mode::List) {
            return;
        }
        self.editor_step = self.editor_step.wrapping_add(1);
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

    fn move_list(&mut self, direction: isize) {
        let total = self.list_len();
        let list = self.list_mut();
        if direction < 0 {
            list.move_up();
        } else {
            list.move_down(total);
        }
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
            self.fail("Plugin-managed shortcuts cannot be deleted here", cx);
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
                            view.shortcut_list.sync(view.shortcuts.len() + 1);
                            view.report("Shortcut deleted", cx);
                        }
                        Err(error) => view.fail(&format!("{error:#}"), cx),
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
                            view.hotkey_list.sync(view.hotkeys.len() + 1);
                            view.report("Hotkey deleted", cx);
                        }
                        Err(error) => view.fail(&format!("{error:#}"), cx),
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
                        Err(error) => view.fail(&format!("{error:#}"), cx),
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
                            view.shortcut_list.selected = view
                                .shortcuts
                                .iter()
                                .position(|shortcut| shortcut.id == selected_id)
                                .map_or(0, |item| item + 1);
                            view.shortcut_list.sync(view.shortcuts.len() + 1);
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
                            view.fail(&format!("{error:#}"), cx);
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
                            view.hotkey_list.selected = view
                                .hotkeys
                                .iter()
                                .position(|hotkey| hotkey.id == selected_id)
                                .map_or(0, |item| item + 1);
                            view.hotkey_list.sync(view.hotkeys.len() + 1);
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
                            view.fail(&format!("{error:#}"), cx);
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
                            view.fail(crate::hotkeys::capture::RECORDING_UNAVAILABLE, cx);
                        }
                        Err(error) => {
                            draft.recording = false;
                            draft.capture_session = None;
                            let message = format!("{error:#}");
                            view.fail(&message, cx);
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

    fn capture_local_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let Mode::Hotkey(draft) = &mut self.mode else {
            return false;
        };
        if !draft.recording {
            return false;
        }
        if matches!(event.keystroke.key.as_str(), "escape" | "esc") {
            self.cancel_capture();
            self.report("Recording canceled", cx);
            return true;
        }
        let Some(chord) = chord_from_keystroke(&event.keystroke) else {
            return true;
        };
        let session = draft.capture_session.take();
        draft.recording = false;
        draft.key = chord;
        if let Some(session) = session {
            std::thread::spawn(move || {
                let _ = data::cancel_hotkey_capture(session);
            });
        }
        true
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

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_editor_text();
        cx.stop_propagation();
        if self.capture_local_key(event, cx) {
            cx.notify();
            return;
        }
        if self.on_question_key(event, cx) {
            return;
        }
        if self.loading || self.pending {
            if matches!(event.keystroke.key.as_str(), "escape" | "esc") {
                self.go_back(window, cx);
            }
            return;
        }
        if self.on_choose_key(event, cx) {
            return;
        }
        if matches!(self.mode, Mode::List) {
            self.on_list_key(event, window, cx);
        } else {
            self.on_editor_key(event, window, cx);
        }
    }

    fn on_choose_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let Some(choose) = self.editor.as_ref().and_then(|editor| editor.choose) else {
            return false;
        };
        let key = event.keystroke.key.as_str();
        if matches!(key, "escape" | "esc") {
            self.close_choose(cx);
            cx.notify();
            return true;
        }
        if matches!(key, "enter" | "return" | "space") {
            self.choose_index(choose.highlighted, cx);
            cx.notify();
            return true;
        }
        if matches!(key, "left" | "right" | "up" | "down") {
            let count = self.choose_count(choose.select);
            let per_row = tile_layout(count).per_row;
            if let Some(next) = choose_step(choose.highlighted, count, per_row, key) {
                if let Some(editor) = self.editor.as_mut() {
                    if let Some(choose) = editor.choose.as_mut() {
                        choose.highlighted = next;
                    }
                }
                cx.notify();
            }
            return true;
        }
        true
    }

    fn on_question_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let key = event.keystroke.key.as_str();
        let key_char = event.keystroke.key_char.as_deref();
        let Some(question) = self
            .editor
            .as_mut()
            .and_then(|editor| editor.question.as_mut())
        else {
            return false;
        };
        match question.on_key(key, key_char) {
            QuestionKey::Answer(answer) => self.answer_question(answer, cx),
            QuestionKey::Back => self.close_question(cx),
            QuestionKey::Moved | QuestionKey::Held => {}
        }
        cx.notify();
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

    fn on_list_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        let modified = event.keystroke.modifiers.modified();
        match key {
            "escape" | "esc" => self.escape(window, cx),
            "up" => self.move_list(-1),
            "down" => self.move_list(1),
            "enter" | "return" => self.activate_selected(),
            "backspace" | "delete" => self.delete_selected(cx),
            "a" if !modified => self.open_add(),
            "r" if !modified && self.tool == ToolKind::Shortcuts => self.run_shortcut(cx),
            _ => return,
        }
        cx.notify();
    }

    fn on_editor_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        if modifier_is_secondary(&event.keystroke.modifiers) && matches!(key, "enter" | "return") {
            if let Mode::Hotkey(draft) = &mut self.mode {
                draft.commit_hold_edit();
            }
            if self.editor_first_empty().is_some() {
                self.open_question();
            } else {
                self.save_current(cx);
            }
            cx.notify();
            return;
        }
        if let Mode::Hotkey(draft) = &mut self.mode {
            let key_char = event.keystroke.key_char.as_deref();
            match hotkey_form_key(draft, key, key_char, event.keystroke.modifiers.shift) {
                HoldKey::Held { glow } => {
                    if glow {
                        self.hold_slider.glow(HOLD_FIELD, hold_slider, cx);
                    }
                    cx.notify();
                    return;
                }
                HoldKey::Passed => {}
            }
        }
        if matches!(key, "escape" | "esc") {
            self.escape_editor(window, cx);
            cx.notify();
            return;
        }
        let fields = self.editor_field_count();
        let navigated = match &mut self.mode {
            Mode::Shortcut(draft) => navigate_form(&mut draft.selected, fields, event),
            Mode::Hotkey(draft) => navigate_form(&mut draft.selected, fields, event),
            Mode::List => false,
        };
        if navigated {
            cx.notify();
            return;
        }
        let selected = self.editor_selected();
        if self.select_field_at(selected).is_some() {
            if matches!(key, "enter" | "return" | "space") {
                self.open_choose(selected);
                cx.notify();
            }
            return;
        }
        match &mut self.mode {
            Mode::Shortcut(draft) => {
                if shortcut_text_target(draft).is_some() {
                    if matches!(key, "enter" | "return") {
                        let count = draft.field_count();
                        draft.selected = (draft.selected + 1).min(count.saturating_sub(1));
                        cx.notify();
                    } else {
                        let changed =
                            text_edit::apply_edit_key(&mut self.editor_text, &event.keystroke, cx)
                                == text_edit::EditKey::Changed;
                        if changed {
                            sync_shortcut_target(draft, &self.editor_text);
                            cx.notify();
                        }
                    }
                } else if matches!(key, "enter" | "return" | "space")
                    && activate_shortcut_field(draft)
                {
                    cx.notify();
                }
            }
            Mode::Hotkey(draft) => match selected {
                0 if matches!(key, "enter" | "return" | "space") => {
                    draft.enabled = !draft.enabled;
                    cx.notify();
                }
                3 if matches!(key, "enter" | "return" | "space") => {
                    self.start_capture(cx);
                    cx.notify();
                }
                OS_ONLY_FIELD if matches!(key, "enter" | "return" | "space") => {
                    draft.os_only = !draft.os_only;
                    cx.notify();
                }
                _ => {}
            },
            Mode::List => {}
        }
    }

    fn current_plugin(&self, uid: &str) -> Option<&PluginOption> {
        self.plugins.iter().find(|plugin| plugin.uid == uid)
    }

    fn current_action<'a>(
        &'a self,
        plugin: &'a PluginOption,
        action_id: &str,
    ) -> Option<&'a ActionOption> {
        plugin.actions.iter().find(|action| action.id == action_id)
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
                    slide: deck::slide(self.editor_step, self.editor_motion, QUESTION_DEPTH, width),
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
                    slide: deck::slide(self.editor_step, self.editor_motion, CHOOSE_DEPTH, width),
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
                    deck::exit(self.editor_step, CHOOSE_DEPTH, width),
                )),
                (None, Some(question)) => Some((
                    self.page(self.render_question_page(question, cx)),
                    deck::exit(self.editor_step, QUESTION_DEPTH, width),
                )),
                (None, None) => None,
            };
            let deck = deck::render(
                kit,
                self.page(editor),
                deck::DeckFrame {
                    depth: EDITOR_DEPTH,
                    slide: deck::slide(self.editor_step, self.editor_motion, EDITOR_DEPTH, width),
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
                deck::exit(self.editor_step, EDITOR_DEPTH, width),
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
        deck::row_mark(
            &self.list_bounds,
            self.list().selected,
            self.body_bounds.get(),
        )
    }

    fn field_mark(&self, index: usize) -> Option<f32> {
        deck::row_mark(&self.field_bounds, index, self.body_bounds.get())
    }

    fn page(&self, body: AnyElement) -> Div {
        settings_page().child(body)
    }

    fn render_message(&self, message: &str, danger: bool) -> AnyElement {
        settings_message(message.to_string(), danger, qol_gpui::kit::kit()).into_any_element()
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
        let total = self.list_len();
        let mut list = settings_list()
            .id("native-tools-list")
            .on_scroll_wheel(
                cx.listener(|this: &mut Self, event: &ScrollWheelEvent, _, cx| {
                    for step in wheel_steps(&event.delta, ROW_HEIGHT) {
                        this.move_list(step);
                    }
                    cx.notify();
                }),
            );
        let range = self.list().visible_range(total);
        for index in range.clone() {
            list = list.child(match index.checked_sub(1) {
                None => self.render_add_row(cx),
                Some(item) => match self.tool {
                    ToolKind::Shortcuts => self.render_shortcut_row(item, cx),
                    ToolKind::Hotkeys => self.render_hotkey_row(item, cx),
                },
            });
        }
        if self.item_count() == 0 {
            list = list.child(self.render_message(self.empty_message(), false));
        }
        list = list.child(self.list_height.recorder(cx.weak_entity()));
        list = list.child(qol_gpui::kit::kit().scroll_cue(
            "native-tools-list-bar",
            qol_gpui::scrollbar::ScrollSource::window(
                range.start,
                range.len(),
                total,
                cx.listener(move |view: &mut Self, at: &f32, _, cx| {
                    view.list_mut().seek(*at, total);
                    cx.notify();
                }),
            ),
            qol_gpui::kit::kit().grounds.pane,
        ));
        list.into_any_element()
    }

    fn empty_message(&self) -> &'static str {
        match self.tool {
            ToolKind::Shortcuts => "No shortcuts yet.",
            ToolKind::Hotkeys => "No hotkeys yet.",
        }
    }

    fn render_add_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let kit = qol_gpui::kit::kit();
        let label = match self.tool {
            ToolKind::Shortcuts => "Add shortcut",
            ToolKind::Hotkeys => "Add hotkey",
        };
        SettingsRow::add("native-tools-add", kit)
            .selected(self.list().selected == 0, self.body_focused)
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
        let selected = self.list().selected == item + 1;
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
        let selected = self.list().selected == item + 1;
        let row = RowGround::of(selected, self.body_focused);
        let plugin = self.current_plugin(hotkey.plugin_uid.as_str());
        let plugin_name = plugin
            .map(|plugin| plugin.name.clone())
            .unwrap_or_else(|| hotkey.plugin_uid.as_str().to_string());
        let action = plugin
            .and_then(|plugin| self.current_action(plugin, &hotkey.action))
            .map(|action| action.label.clone())
            .unwrap_or_else(|| hotkey.action.clone());
        let action = hotkey_detail(&action, hotkey.hold_ms, hotkey.os_only);
        SettingsRow::setting(("native-hotkey-row", item), kit)
            .selected(selected, self.body_focused)
            .opens(true)
            .dimmed(!hotkey.enabled)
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
            .and_then(|plugin| self.current_action(plugin, &draft.action))
            .map(|action| action.label.as_str())
            .unwrap_or_else(|| {
                if draft.action.is_empty() {
                    "No available action"
                } else {
                    draft.action.as_str()
                }
            });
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
                action_label,
                draft.selected == 2,
                cx,
            ))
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

    fn editor_field_count(&self) -> usize {
        match &self.mode {
            Mode::Shortcut(draft) => draft.field_count(),
            Mode::Hotkey(_) => HOTKEY_FIELDS,
            Mode::List => 0,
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
            SettingsTextField::live(self.editor_text.clone(), row, kit).placeholder(placeholder)
        } else {
            SettingsTextField::new(value.to_owned(), value.is_empty(), false, row, kit)
                .placeholder(placeholder)
        };
        SettingsRow::rule(("native-tools-text", index), kit)
            .selected(selected, self.body_focused)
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
        let interact = |element: Div| {
            element.child(compact_track(
                cx,
                HOLD_FIELD,
                ("native-tools-hold-track", HOLD_FIELD),
                hold_drag,
                hold_slider,
                |view: &mut Self, fraction: f32, coarse: bool, cx: &mut Context<Self>| {
                    view.scrub_hold(fraction, coarse);
                    cx.notify();
                },
                |view: &mut Self, cx: &mut Context<Self>| {
                    view.release_hold();
                    cx.notify();
                },
            ))
        };
        let value = self.hold_slider.compact(
            SliderField {
                key: HOLD_FIELD,
                number: draft.hold_number(),
                edit: draft.hold_edit.as_ref().filter(|_| selected),
                dragging: self.hold_drag == Some(HOLD_FIELD),
                unit: Some(HOLD_UNIT.into()),
                zero: Some(HOLD_OFF.into()),
                stops: None,
            },
            interact,
            row,
            kit,
        );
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

    fn scrub_hold(&mut self, fraction: f32, coarse: bool) {
        let Mode::Hotkey(draft) = &mut self.mode else {
            return;
        };
        let number = draft.hold_number();
        let Some((scrub, value)) = self.hold_slider.drag(HOLD_FIELD, fraction, coarse, &number)
        else {
            return;
        };
        if scrub == Scrub::Began {
            draft.selected = HOLD_FIELD;
            draft.hold_edit = None;
        }
        draft.set_hold(value);
    }

    fn release_hold(&mut self) {
        let Mode::Hotkey(draft) = &mut self.mode else {
            self.hold_slider.clear();
            return;
        };
        let editing = draft.hold_edit.is_some();
        match self
            .hold_slider
            .release(HOLD_FIELD, draft.selected, editing)
        {
            NumberRelease::Finish => {
                self.hold_slider.take_drag_start();
            }
            NumberRelease::Edit { begin, .. } => {
                draft.selected = HOLD_FIELD;
                if begin {
                    draft.begin_hold_edit();
                }
            }
        }
    }

    fn drop_hold_slider(&mut self) {
        self.hold_drag = None;
        self.hold_slider.clear();
        self.hold_slider.take_drag_start();
    }

    fn select_editor_field(&mut self, index: usize) {
        match &mut self.mode {
            Mode::Shortcut(draft) => {
                draft.selected = index.min(draft.field_count().saturating_sub(1));
            }
            Mode::Hotkey(draft) => {
                draft.selected = index.min(HOTKEY_FIELDS - 1);
                if draft.selected != HOLD_FIELD {
                    draft.commit_hold_edit();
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
                HOLD_FIELD if draft.hold_edit.is_none() => draft.begin_hold_edit(),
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
        available_actions(plugin, &self.hotkeys, draft.original_id.as_deref())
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
                .map(|plugin| (plugin.name.clone(), None))
                .collect(),
            SelectField::Action => self
                .draft_actions()
                .into_iter()
                .map(|action| (action.label, action.picture))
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
        self.editor_step = self.editor_step.wrapping_add(1);
        self.editor_motion = Some(deck::Motion::Push);
    }

    fn close_choose(&mut self, cx: &mut Context<Self>) {
        let Some(choose) = self.editor.as_mut().and_then(|editor| editor.choose.take()) else {
            return;
        };
        self.choose_closing = Some(choose);
        self.marks.pop();
        self.editor_motion = None;
        self.editor_step = self.editor_step.wrapping_add(1);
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
        self.editor_motion = None;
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
                            available_actions(&plugin, &self.hotkeys, draft.original_id.as_deref())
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
                if let Mode::Hotkey(draft) = &mut self.mode {
                    draft.action = action.id;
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
        self.editor_step = self.editor_step.wrapping_add(1);
        self.editor_motion = Some(deck::Motion::Push);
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
        self.editor_motion = None;
        self.editor_step = self.editor_step.wrapping_add(1);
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
        self.editor_motion = None;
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

    fn list_hints(&self) -> CustomHints {
        let enter = if self.list().selected == 0 {
            "add"
        } else {
            "open"
        };
        let mut left = vec![
            SettingsHint::new(Key::UP_DOWN, "move"),
            SettingsHint::new(Key::ENTER, enter),
            SettingsHint::new(Key::letter('a'), "add"),
            SettingsHint::new(Key::BACKSPACE, "delete"),
        ];
        if self.tool == ToolKind::Shortcuts {
            left.push(SettingsHint::new(Key::letter('r'), "run"));
        }
        CustomHints {
            left,
            right: Vec::new(),
        }
    }

    fn field_hints(&self) -> CustomHints {
        let selected = self.editor_selected();
        if self.capture_recording() {
            return CustomHints {
                left: Vec::new(),
                right: vec![words::cancel()],
            };
        }
        let mut left = vec![
            SettingsHint::new(Key::ENTER, self.field_hint_label(selected)),
            SettingsHint::new(Key::UP_DOWN, "move"),
        ];
        if self.selected_field_is_text(selected) {
            left.push(SettingsHint::new(Key::TYPE, "edit"));
        }
        if self.hold_editing() {
            left.push(SettingsHint::new(Key::LEFT_RIGHT, "change"));
            left.push(SettingsHint::new(Key::TYPE, "type a time"));
            return CustomHints {
                left,
                right: vec![SettingsHint::new(Key::ESC, "restore")],
            };
        }
        CustomHints {
            left,
            right: vec![SettingsHint::new(
                Key::ESC,
                if self.editor_changed() {
                    "back, asks to save"
                } else {
                    "back"
                },
            )],
        }
    }

    fn field_hint_label(&self, selected: usize) -> &'static str {
        if self.select_field_at(selected).is_some() {
            return "choose";
        }
        if self.selected_field_is_text(selected) {
            return "next";
        }
        if matches!(&self.mode, Mode::Hotkey(draft) if draft.selected == 3) {
            return "record";
        }
        if self.hold_editing() {
            return words::TYPED_DONE;
        }
        if matches!(&self.mode, Mode::Hotkey(draft) if draft.selected == HOLD_FIELD) {
            return "edit";
        }
        "flip"
    }

    fn hold_editing(&self) -> bool {
        matches!(&self.mode, Mode::Hotkey(draft) if draft.selected == HOLD_FIELD && draft.hold_edit.is_some())
    }

    fn selected_field_is_text(&self, selected: usize) -> bool {
        match &self.mode {
            Mode::Shortcut(draft) => shortcut_field_is_text(draft, selected),
            Mode::Hotkey(_) | Mode::List => false,
        }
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
    match tile_arts(&[value], &[None]).pop() {
        Some(TileArt::Picture(spec)) => spec,
        _ => "letters:?".to_string(),
    }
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
        let Some(editor) = self.editor.as_ref() else {
            return Some(self.list_hints());
        };
        if let Some(choose) = editor.choose {
            return Some(CustomHints {
                left: choose_hints(self.choose_count(choose.select)),
                right: Vec::new(),
            });
        }
        if let Some(question) = editor.question.as_ref() {
            return Some(question.hints());
        }
        if self.pending {
            return Some(CustomHints {
                left: vec![words::saving()],
                right: vec![SettingsHint::new(Key::ESC, "back")],
            });
        }
        Some(self.field_hints())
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
        .and_then(|plugin| {
            plugin
                .actions
                .iter()
                .find(|action| action.id == draft.action)
        })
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
    }
}

fn choose_sub_header(select: SelectField) -> &'static str {
    match select {
        SelectField::ActionKind => "What the shortcut does.",
        SelectField::TargetKind => "How qol finds the app.",
        SelectField::BrowserKind => "How qol finds the browser.",
        SelectField::Plugin => "Which plugin the hotkey runs.",
        SelectField::Action => "What the hotkey does.",
    }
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
            available_actions(plugin, hotkeys, draft.original_id.as_deref())
                .iter()
                .position(|action| action.id == draft.action)
        }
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

impl Focusable for NativeToolsView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for NativeToolsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_editor_text();
        self.sync_lists();
        self.fit_list();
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

fn navigate_form(selected: &mut usize, count: usize, event: &KeyDownEvent) -> bool {
    navigate_form_key(
        selected,
        count,
        event.keystroke.key.as_str(),
        event.keystroke.modifiers.shift,
    )
}

fn hold_drag(view: &mut NativeToolsView) -> &mut Option<usize> {
    &mut view.hold_drag
}

fn hold_slider(view: &mut NativeToolsView) -> &mut NumberSlider<usize> {
    &mut view.hold_slider
}

fn hotkey_form_key(
    draft: &mut HotkeyDraft,
    key: &str,
    key_char: Option<&str>,
    shift: bool,
) -> HoldKey {
    let mut selected = draft.selected;
    if navigate_form_key(&mut selected, HOTKEY_FIELDS, key, shift) {
        draft.commit_hold_edit();
        draft.selected = selected;
        return HoldKey::Held { glow: false };
    }
    if draft.selected != HOLD_FIELD {
        return HoldKey::Passed;
    }
    draft.hold_key(key, key_char, shift)
}

fn navigate_form_key(selected: &mut usize, count: usize, key: &str, shift: bool) -> bool {
    let visible = (0..count).collect::<Vec<_>>();
    match intent(key, None, false) {
        Some(Intent::Up) => *selected = adjacent_visible_row(&visible, *selected, -1),
        Some(Intent::Down) => *selected = adjacent_visible_row(&visible, *selected, 1),
        Some(Intent::Tab) => {
            let direction = if shift { -1 } else { 1 };
            *selected = wrapping_visible_row(&visible, *selected, direction);
        }
        _ => return false,
    }
    true
}

fn hotkey_detail(action: &str, hold_ms: Option<u32>, os_only: bool) -> String {
    let mut detail = action.to_string();
    if let Some(hold_ms) = hold_ms {
        detail.push_str(&format!(" · hold {hold_ms} ms"));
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

fn activate_shortcut_field(draft: &mut ShortcutDraft) -> bool {
    match draft.selected {
        0 => draft.enabled = !draft.enabled,
        1 => draft.export_to_launcher = !draft.export_to_launcher,
        5 if draft.action_kind == ShortcutActionKind::Url => {
            draft.browser_override = !draft.browser_override;
        }
        _ => return false,
    }
    let count = draft.field_count();
    draft.selected = draft.selected.min(count.saturating_sub(1));
    true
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
            actions: vec![ActionOption {
                id: "open".to_string(),
                label: "Open Switcher".to_string(),
                picture: Some("next-window".to_string()),
                hotkey: true,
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
    use super::{
        hotkey_detail, hotkey_form_key, navigate_form_key, HoldKey, HotkeyDraft, HOLD_FIELD,
        HOTKEY_FIELDS, OS_ONLY_FIELD,
    };

    fn press(selected: usize, key: &str, shift: bool) -> (usize, bool) {
        let mut selected = selected;
        let handled = navigate_form_key(&mut selected, HOTKEY_FIELDS, key, shift);
        (selected, handled)
    }

    #[test]
    fn down_walks_every_field_in_order_and_stops_at_the_last() {
        let mut at = 0;
        let mut seen = vec![at];
        for _ in 0..HOTKEY_FIELDS + 2 {
            at = press(at, "down", false).0;
            if seen.last() != Some(&at) {
                seen.push(at);
            }
        }
        assert_eq!(seen, [0, 1, 2, 3, HOLD_FIELD, OS_ONLY_FIELD]);
    }

    #[test]
    fn up_walks_back_through_the_hold_field_and_stops_at_the_first() {
        assert_eq!(press(OS_ONLY_FIELD, "up", false), (HOLD_FIELD, true));
        assert_eq!(press(HOLD_FIELD, "up", false), (3, true));
        assert_eq!(press(0, "up", false), (0, true));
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

    fn editor_key(draft: &mut HotkeyDraft, key: &str) -> HoldKey {
        let key_char = (key.chars().count() == 1).then_some(key);
        hotkey_form_key(draft, key, key_char, false)
    }

    #[test]
    fn the_editor_keys_walk_every_field_and_step_into_the_hold_row() {
        let moved = HoldKey::Held { glow: false };
        let mut draft = HotkeyDraft::blank(&[], &[]);
        draft.selected = 0;
        let mut seen = vec![draft.selected];
        for _ in 0..HOTKEY_FIELDS + 1 {
            assert_eq!(editor_key(&mut draft, "down"), moved);
            if seen.last() != Some(&draft.selected) {
                seen.push(draft.selected);
            }
        }
        assert_eq!(seen, [0, 1, 2, 3, HOLD_FIELD, OS_ONLY_FIELD]);
        assert_eq!(editor_key(&mut draft, "enter"), HoldKey::Passed);
        assert_eq!(editor_key(&mut draft, "up"), moved);
        assert_eq!(draft.selected, HOLD_FIELD);
        assert_eq!(editor_key(&mut draft, "enter"), moved);
        assert!(draft.hold_edit.is_some());
        for digit in ["7", "5", "0"] {
            editor_key(&mut draft, digit);
        }
        assert_eq!(draft.hold_ms, None, "typing only previews");
        assert_eq!(editor_key(&mut draft, "tab"), moved);
        assert_eq!(draft.selected, OS_ONLY_FIELD);
        assert_eq!(draft.hold_ms, Some(750), "leaving the row applies the edit");
        assert!(draft.hold_edit.is_none());
        assert_eq!(editor_key(&mut draft, "escape"), HoldKey::Passed);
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
            draft.selected = HOLD_FIELD;
            for key in keys {
                editor_key(&mut draft, key);
            }
            assert_eq!(draft.hold_ms, stored, "{keys:?}");
            assert_eq!(draft.selected, selected, "{keys:?}");
            assert!(draft.hold_edit.is_none(), "{keys:?}");
        }
        let mut held = HotkeyDraft::blank(&[], &[]);
        held.selected = HOLD_FIELD;
        held.hold_ms = Some(1500);
        for key in ["enter", "0", "enter"] {
            editor_key(&mut held, key);
        }
        assert_eq!(held.build(1).hold_ms, None);
    }

    #[test]
    fn the_list_detail_adds_the_hold_before_the_computer_suffix() {
        for (hold_ms, os_only, expected) in [
            (None, false, "Take Screenshot"),
            (Some(1000), false, "Take Screenshot · hold 1000 ms"),
            (None, true, "Take Screenshot · this kind of computer only"),
            (
                Some(250),
                true,
                "Take Screenshot · hold 250 ms · this kind of computer only",
            ),
        ] {
            assert_eq!(hotkey_detail("Take Screenshot", hold_ms, os_only), expected);
        }
    }
}

#[cfg(test)]
mod choose_arts_tests {
    use super::{choose_arts, chosen_art, tile_arts, ShortcutActionKind, TileArt};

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
        let letters = match tile_arts(&["No available plugin"], &[None]).pop() {
            Some(TileArt::Picture(spec)) => spec,
            _ => "letters:?".to_string(),
        };
        let missing = chosen_art(&arts, None, "No available plugin");
        assert_eq!(missing, letters);
        let out_of_range = chosen_art(&arts, Some(5), "No available plugin");
        assert_eq!(out_of_range, letters);
    }
}
