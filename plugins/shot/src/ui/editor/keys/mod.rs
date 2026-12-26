use qol_gpui::Word;
use std::collections::BTreeMap;

use qol_gpui::keymap::{Binding, Command, Hint, Keymap};
use qol_gpui::Key;

use super::{EditorTool, HistoryAction};
use crate::capture::actions::ShotAction;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum EditorCommand {
    CommitText,
    NewLine,
    CancelText,
    Activate,
    MovePrevious,
    MoveNext,
    Hue,
    Smaller,
    Larger,
    Tool(EditorTool),
    History(HistoryAction),
    Save,
    Pin,
    Copy(ShotAction),
    DeleteObject,
    Deselect,
    Close,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct EditorMode {
    pub(super) tool: EditorTool,
    pub(super) typing: bool,
    pub(super) sizing: bool,
    pub(super) object_selected: bool,
    pub(super) busy: bool,
    pub(super) can_undo: bool,
    pub(super) can_redo: bool,
}

impl EditorMode {
    fn every() -> Vec<Self> {
        let mut modes = Vec::new();
        for tool in EditorTool::ALL {
            for flags in 0..64u8 {
                let flag = |bit: u8| flags & (1 << bit) != 0;
                modes.push(Self {
                    tool,
                    typing: flag(0),
                    object_selected: flag(1),
                    busy: flag(2),
                    can_undo: flag(3),
                    can_redo: flag(4),
                    sizing: flag(5),
                });
            }
        }
        modes
    }
}

impl Command<EditorMode> for EditorCommand {
    fn enabled(self, mode: &EditorMode) -> bool {
        match self {
            Self::CommitText
            | Self::NewLine
            | Self::CancelText
            | Self::Activate
            | Self::MovePrevious
            | Self::MoveNext
            | Self::Tool(_) => true,
            Self::Hue => mode.tool.uses_pen(),
            Self::Smaller | Self::Larger => {
                if mode.object_selected {
                    !mode.busy
                } else {
                    mode.tool.size_kind().is_some()
                }
            }
            Self::History(HistoryAction::Undo) => !mode.busy && mode.can_undo,
            Self::History(HistoryAction::Redo) => !mode.busy && mode.can_redo,
            Self::Save | Self::Pin | Self::Copy(_) | Self::Close => !mode.busy,
            Self::DeleteObject => !mode.busy && mode.object_selected,
            Self::Deselect => mode.object_selected,
        }
    }
}

fn typing(mode: &EditorMode) -> bool {
    mode.typing
}

fn writing(mode: &EditorMode) -> bool {
    mode.typing && !mode.sizing
}

fn idle(mode: &EditorMode) -> bool {
    !mode.typing
}

fn drawing(mode: &EditorMode) -> bool {
    idle(mode) && mode.tool == EditorTool::Pen
}

fn holding_object(mode: &EditorMode) -> bool {
    idle(mode) && mode.object_selected
}

fn free(mode: &EditorMode) -> bool {
    idle(mode) && !mode.object_selected
}

pub(super) const EDITOR_KEYS: &[Binding<EditorCommand, EditorMode>] = &[
    Binding {
        id: "commit_text",
        action: Some(EditorCommand::CommitText),
        keys: &["Enter"],
        shown: None,
        hint: Some(Hint::new(Word::DONE, 3)),
        when: typing,
    },
    Binding {
        id: "newline",
        action: Some(EditorCommand::NewLine),
        keys: &["Shift+Enter"],
        shown: None,
        hint: Some(Hint::new(Word::NEW_LINE, 2)),
        when: writing,
    },
    Binding {
        id: "cancel_text",
        action: Some(EditorCommand::CancelText),
        keys: &["Escape"],
        shown: None,
        hint: Some(Hint::pinned(Word::CANCEL)),
        when: typing,
    },
    Binding {
        id: "activate",
        action: Some(EditorCommand::Activate),
        keys: &["Enter", "Space"],
        shown: None,
        hint: Some(Hint::new(Word::ACTIVATE, 3)),
        when: idle,
    },
    Binding {
        id: "previous",
        action: Some(EditorCommand::MovePrevious),
        keys: &["Left", "Up"],
        shown: Some(Key::LEFT_RIGHT),
        hint: Some(Hint::new(Word::MOVE, 2)),
        when: idle,
    },
    Binding {
        id: "next",
        action: Some(EditorCommand::MoveNext),
        keys: &["Right", "Down", "Tab"],
        shown: Some(Key::LEFT_RIGHT),
        hint: None,
        when: idle,
    },
    Binding {
        id: "select",
        action: Some(EditorCommand::Tool(EditorTool::Select)),
        keys: &["S"],
        shown: None,
        hint: Some(Hint::new(Word::SELECT, 2)),
        when: idle,
    },
    Binding {
        id: "draw",
        action: Some(EditorCommand::Tool(EditorTool::Pen)),
        keys: &["D"],
        shown: None,
        hint: Some(Hint::new(Word::DRAW, 2)),
        when: idle,
    },
    Binding {
        id: "text",
        action: Some(EditorCommand::Tool(EditorTool::Text)),
        keys: &["T"],
        shown: None,
        hint: Some(Hint::new(Word::TEXT, 2)),
        when: idle,
    },
    Binding {
        id: "hue",
        action: Some(EditorCommand::Hue),
        keys: &["H"],
        shown: None,
        hint: Some(Hint::new(Word::HUE, 2)),
        when: idle,
    },
    Binding {
        id: "smaller",
        action: Some(EditorCommand::Smaller),
        keys: &["["],
        shown: None,
        hint: Some(Hint::new(Word::SMALLER, 2)),
        when: idle,
    },
    Binding {
        id: "larger",
        action: Some(EditorCommand::Larger),
        keys: &["]"],
        shown: None,
        hint: Some(Hint::new(Word::LARGER, 2)),
        when: idle,
    },
    Binding {
        id: "line",
        action: None,
        keys: &[],
        shown: Some(Key::SHIFT),
        hint: Some(Hint::new(Word::LINE, 0)),
        when: drawing,
    },
    Binding {
        id: "move_object",
        action: None,
        keys: &[],
        shown: Some(Key::DRAG),
        hint: Some(Hint::new(Word::MOVE, 3)),
        when: holding_object,
    },
    Binding {
        id: "delete_object",
        action: Some(EditorCommand::DeleteObject),
        keys: &["Delete", "Backspace"],
        shown: None,
        hint: Some(Hint::new(Word::REMOVE, 3)),
        when: holding_object,
    },
    Binding {
        id: "undo",
        action: Some(EditorCommand::History(HistoryAction::Undo)),
        keys: &["U", "Secondary+Z"],
        shown: None,
        hint: Some(Hint::new(Word::UNDO, 1)),
        when: idle,
    },
    Binding {
        id: "redo",
        action: Some(EditorCommand::History(HistoryAction::Redo)),
        keys: &["R", "Secondary+Shift+Z", "Secondary+Y"],
        shown: None,
        hint: None,
        when: idle,
    },
    Binding {
        id: "copy",
        action: Some(EditorCommand::Copy(ShotAction::Copy)),
        keys: &["Secondary+C", "C"],
        shown: None,
        hint: Some(Hint::new(Word::COPY, 1)),
        when: idle,
    },
    Binding {
        id: "copy_path",
        action: Some(EditorCommand::Copy(ShotAction::CopyPath)),
        keys: &["Secondary+Shift+C", "P"],
        shown: None,
        hint: Some(Hint::new(Word::COPY_PATH, 0)),
        when: idle,
    },
    Binding {
        id: "save",
        action: Some(EditorCommand::Save),
        keys: &["Secondary+S"],
        shown: None,
        hint: Some(Hint::new(Word::SAVE, 1)),
        when: idle,
    },
    Binding {
        id: "pin",
        action: Some(EditorCommand::Pin),
        keys: &["I"],
        shown: None,
        hint: Some(Hint::new(Word::PIN, 1)),
        when: idle,
    },
    Binding {
        id: "deselect",
        action: Some(EditorCommand::Deselect),
        keys: &["Escape"],
        shown: None,
        hint: Some(Hint::pinned(Word::BACK)),
        when: holding_object,
    },
    Binding {
        id: "close",
        action: Some(EditorCommand::Close),
        keys: &["Escape"],
        shown: None,
        hint: Some(Hint::pinned(Word::CLOSE)),
        when: free,
    },
];

pub(super) fn editor_keymap(
    chosen: &BTreeMap<String, Vec<String>>,
) -> Keymap<EditorCommand, EditorMode> {
    let keymap = Keymap::new(EDITOR_KEYS, chosen);
    for unreadable in keymap.unreadable() {
        log::warn!("the editor cannot read the key {unreadable:?}, so it skips it");
    }
    for clash in keymap.clashes(&EditorMode::every()) {
        log::warn!(
            "the editor keys {} and {} share a key, so it only runs {}",
            clash.first,
            clash.second,
            clash.first
        );
    }
    keymap
}

#[cfg(test)]
mod tests;
