use std::collections::BTreeMap;

use gpui::{Keystroke, Modifiers};
use qol_config::contract::FieldDefault;
use qol_gpui::hint_bar::BarItem;
use qol_gpui::keymap::{default_keys, Keymap};

use super::{EditorCommand, EditorMode, EDITOR_KEYS};
use crate::capture::actions::ShotAction;
use crate::ui::editor::{EditorTool, HistoryAction};

fn stroke(key: &str, modifiers: Modifiers) -> Keystroke {
    Keystroke {
        modifiers,
        key: key.to_owned(),
        key_char: None,
    }
}

fn mode(tool: EditorTool) -> EditorMode {
    EditorMode {
        tool,
        typing: false,
        object_selected: false,
    }
}

fn every_mode() -> Vec<EditorMode> {
    let mut modes = Vec::new();
    for tool in EditorTool::ALL {
        for typing in [false, true] {
            for object_selected in [false, true] {
                modes.push(EditorMode {
                    tool,
                    typing,
                    object_selected,
                });
            }
        }
    }
    modes
}

fn labels(mode: &EditorMode) -> Vec<&'static str> {
    Keymap::defaults(EDITOR_KEYS)
        .legend(mode)
        .into_iter()
        .filter_map(|item| match item {
            BarItem::Hint(hint) => Some(hint.label),
            BarItem::FixedWidth(_) | BarItem::Spacer => None,
        })
        .collect()
}

#[test]
fn no_two_editor_keys_share_a_chord_in_any_mode() {
    let clashes = Keymap::defaults(EDITOR_KEYS).clashes(&every_mode());
    assert!(clashes.is_empty(), "{clashes:?}");
}

#[test]
fn every_rebindable_key_has_a_settings_field_with_its_defaults() {
    let spec =
        qol_config::contract::parse_spec_str(crate::config::contract()).expect("contract parses");
    let fields: BTreeMap<String, Vec<String>> = spec
        .fields
        .iter()
        .filter_map(|(name, field)| {
            let id = field.config_key.as_deref()?.strip_prefix("editor_keys.")?;
            assert_eq!(name, &format!("editor_keys_{id}"));
            let Some(FieldDefault::StringArray(keys)) = &field.default else {
                panic!("{name} needs a list of keys as its default");
            };
            Some((id.to_owned(), keys.clone()))
        })
        .collect();
    assert_eq!(fields, default_keys(EDITOR_KEYS));
}

#[test]
fn the_s_d_and_t_keys_pick_the_tools() {
    let keymap = Keymap::defaults(EDITOR_KEYS);
    for (key, tool) in [
        ("s", EditorTool::Select),
        ("d", EditorTool::Pen),
        ("t", EditorTool::Text),
    ] {
        for current in EditorTool::ALL {
            assert_eq!(
                keymap.action(&stroke(key, Modifiers::none()), &mode(current)),
                Some(EditorCommand::Tool(tool))
            );
        }
    }
}

#[test]
fn typing_only_answers_done_and_cancel() {
    let keymap = Keymap::defaults(EDITOR_KEYS);
    let typing = EditorMode {
        typing: true,
        ..mode(EditorTool::Text)
    };
    assert_eq!(
        keymap.action(&stroke("enter", Modifiers::none()), &typing),
        Some(EditorCommand::CommitText)
    );
    assert_eq!(
        keymap.action(&stroke("escape", Modifiers::none()), &typing),
        Some(EditorCommand::CancelText)
    );
    for key in ["s", "d", "t", "u", "h", "w", "c", "space", "left", "delete"] {
        assert_eq!(
            keymap.action(&stroke(key, Modifiers::none()), &typing),
            None,
            "{key}"
        );
    }
    assert_eq!(
        keymap.action(&stroke("enter", Modifiers::shift()), &typing),
        None
    );
    assert_eq!(labels(&typing), ["done", "new line", "cancel"]);
}

#[test]
fn the_legend_follows_the_tool_and_the_selected_object() {
    let select = labels(&mode(EditorTool::Select));
    let pen = labels(&mode(EditorTool::Pen));
    let text = labels(&mode(EditorTool::Text));
    assert!(!select.contains(&"width") && !select.contains(&"hue") && !select.contains(&"line"));
    assert!(pen.contains(&"width") && pen.contains(&"hue") && pen.contains(&"line"));
    assert!(text.contains(&"width") && text.contains(&"hue") && !text.contains(&"line"));
    for legend in [&select, &pen, &text] {
        assert_eq!(legend.last(), Some(&"close"));
        assert!(!legend.contains(&"delete"));
    }
    let holding = labels(&EditorMode {
        object_selected: true,
        ..mode(EditorTool::Select)
    });
    assert!(holding.contains(&"delete") && holding.contains(&"move"));
    assert_eq!(holding.last(), Some(&"deselect"));
}

#[test]
fn escape_steps_back_one_level_at_a_time() {
    let keymap = Keymap::defaults(EDITOR_KEYS);
    let escape = stroke("escape", Modifiers::none());
    let holding = EditorMode {
        object_selected: true,
        ..mode(EditorTool::Select)
    };
    assert_eq!(
        keymap.action(&escape, &holding),
        Some(EditorCommand::Deselect)
    );
    assert_eq!(
        keymap.action(&escape, &mode(EditorTool::Select)),
        Some(EditorCommand::Close)
    );
}

#[test]
fn chords_copy_save_and_step_through_history() {
    let keymap = Keymap::defaults(EDITOR_KEYS);
    let idle = mode(EditorTool::Pen);
    let secondary = Modifiers::secondary_key();
    let secondary_shift = Modifiers {
        shift: true,
        ..secondary
    };
    let cases = [
        ("c", secondary, EditorCommand::Copy(ShotAction::Copy)),
        (
            "c",
            secondary_shift,
            EditorCommand::Copy(ShotAction::CopyPath),
        ),
        ("z", secondary, EditorCommand::History(HistoryAction::Undo)),
        (
            "z",
            secondary_shift,
            EditorCommand::History(HistoryAction::Redo),
        ),
        ("y", secondary, EditorCommand::History(HistoryAction::Redo)),
        ("s", secondary, EditorCommand::Save),
    ];
    for (key, modifiers, command) in cases {
        assert_eq!(
            keymap.action(&stroke(key, modifiers), &idle),
            Some(command),
            "{key} {modifiers:?}"
        );
    }
    let alt = Modifiers {
        alt: true,
        ..Modifiers::none()
    };
    assert_eq!(keymap.action(&stroke("s", alt), &idle), None);
}

#[test]
fn a_chosen_key_moves_a_tool_and_its_legend() {
    let chosen = BTreeMap::from([("select".to_owned(), vec!["V".to_owned()])]);
    let keymap = super::editor_keymap(&chosen);
    let idle = mode(EditorTool::Pen);
    assert_eq!(
        keymap.action(&stroke("v", Modifiers::none()), &idle),
        Some(EditorCommand::Tool(EditorTool::Select))
    );
    assert_eq!(keymap.action(&stroke("s", Modifiers::none()), &idle), None);
    assert_eq!(keymap.keys("select"), [qol_gpui::Key::letter('v')]);
}
