use qol_gpui::Word;
use std::collections::BTreeMap;

use gpui::{Keystroke, Modifiers};
use qol_config::contract::FieldDefault;
use qol_gpui::hint_bar::{BarItem, HintDescriptor};
use qol_gpui::keymap::{default_keys, Command, Keymap};

use super::{EditorCommand, EditorMode, EDITOR_KEYS};
use crate::capture::actions::ShotAction;
use crate::config::CopyCommand;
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
        sizing: false,
        object_selected: false,
        busy: false,
        can_undo: true,
        can_redo: true,
    }
}

fn chosen(pairs: &[(&str, &str)]) -> Keymap<EditorCommand, EditorMode> {
    let chosen = pairs
        .iter()
        .map(|(id, key)| ((*id).to_owned(), vec![(*key).to_owned()]))
        .collect();
    super::editor_keymap(&chosen)
}

fn every_stroke() -> Vec<Keystroke> {
    let keymap = chosen(&[]);
    EDITOR_KEYS
        .iter()
        .flat_map(|binding| keymap.keys(binding.id).iter())
        .filter_map(|key| key.keystroke())
        .collect()
}

fn hints(keymap: &Keymap<EditorCommand, EditorMode>, mode: &EditorMode) -> Vec<HintDescriptor> {
    keymap
        .legend(mode)
        .into_iter()
        .filter_map(|item| match item {
            BarItem::Hint(hint) => Some(hint),
            BarItem::FixedWidth(_) | BarItem::Spacer => None,
        })
        .collect()
}

fn says(labels: &[String], word: &str) -> bool {
    labels.iter().any(|label| label == word)
}

fn labels(mode: &EditorMode) -> Vec<String> {
    hints(&chosen(&[]), mode)
        .iter()
        .map(|hint| hint.label.text().to_owned())
        .collect()
}

#[test]
fn no_two_editor_keys_share_a_chord_in_any_mode() {
    let clashes = chosen(&[]).clashes(&EditorMode::every());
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
    let keymap = chosen(&[]);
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
    let keymap = chosen(&[]);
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
    for key in [
        "s", "d", "t", "u", "h", "[", "]", "c", "space", "left", "delete",
    ] {
        assert_eq!(
            keymap.action(&stroke(key, Modifiers::none()), &typing),
            None,
            "{key}"
        );
    }
    assert_eq!(
        keymap.action(&stroke("enter", Modifiers::shift()), &typing),
        Some(EditorCommand::NewLine)
    );
    assert_eq!(labels(&typing), ["done", "new line", "cancel"]);
}

#[test]
fn the_legend_follows_the_tool_and_the_selected_object() {
    let select = labels(&mode(EditorTool::Select));
    let pen = labels(&mode(EditorTool::Pen));
    let text = labels(&mode(EditorTool::Text));
    for sized in ["smaller", "larger", "hue"] {
        assert!(!says(&select, sized), "{sized}");
        assert!(says(&pen, sized) && says(&text, sized), "{sized}");
    }
    assert!(!says(&select, "line") && says(&pen, "line") && !says(&text, "line"));
    for legend in [&select, &pen, &text] {
        assert_eq!(legend.last().map(String::as_str), Some("close"));
        assert!(!says(legend, "remove"));
    }
    let holding = labels(&EditorMode {
        object_selected: true,
        ..mode(EditorTool::Select)
    });
    assert!(says(&holding, "remove") && says(&holding, "move"));
    assert_eq!(holding.last().map(String::as_str), Some("back"));
}

#[test]
fn escape_steps_back_one_level_at_a_time() {
    let keymap = chosen(&[]);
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
    let keymap = chosen(&[]);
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
fn no_key_runs_a_command_and_no_hint_shows_one_the_buttons_have_disabled() {
    let keymap = chosen(&[]);
    let strokes = every_stroke();
    for mode in EditorMode::every() {
        for stroke in &strokes {
            if let Some(command) = keymap.action(stroke, &mode) {
                assert!(
                    command.enabled(&mode),
                    "{stroke:?} ran {command:?} in {mode:?}"
                );
            }
        }
        let shown = labels(&mode);
        for binding in EDITOR_KEYS {
            let (Some(command), Some(hint)) = (binding.action, &binding.hint) else {
                continue;
            };
            let Some(label) = hint.label(&mode) else {
                continue;
            };
            if !command.enabled(&mode) {
                assert!(
                    !shown.iter().any(|shown| shown == label.text()),
                    "{} shown in {mode:?}",
                    binding.id
                );
            }
        }
    }
}

#[test]
fn every_button_has_a_key_for_the_same_command() {
    let commands: Vec<EditorCommand> = EDITOR_KEYS
        .iter()
        .filter(|binding| binding.rebindable())
        .filter_map(|binding| binding.action)
        .collect();
    for default_copy in [CopyCommand::CopyImage, CopyCommand::CopyPath] {
        for control in super::super::editor_controls(default_copy) {
            assert!(commands.contains(&control.command()), "{control:?}");
        }
    }
    assert!(commands.contains(&EditorCommand::Smaller));
    assert!(commands.contains(&EditorCommand::Larger));
}

#[test]
fn pen_settings_belong_to_the_tools_that_use_the_pen() {
    for command in [
        EditorCommand::Hue,
        EditorCommand::Smaller,
        EditorCommand::Larger,
    ] {
        assert!(!command.enabled(&mode(EditorTool::Select)));
        assert!(command.enabled(&mode(EditorTool::Pen)));
        assert!(command.enabled(&mode(EditorTool::Text)));
    }
}

#[test]
fn a_selected_object_can_be_resized_unless_output_is_running() {
    let selected = EditorMode {
        object_selected: true,
        ..mode(EditorTool::Select)
    };
    let busy = EditorMode {
        busy: true,
        ..selected
    };
    for command in [EditorCommand::Smaller, EditorCommand::Larger] {
        assert!(command.enabled(&selected), "{command:?}");
        assert!(!command.enabled(&busy), "{command:?}");
    }
    let legend = labels(&selected);
    assert!(says(&legend, "smaller") && says(&legend, "larger"));
    assert!(!says(&legend, "hue"));
}

#[test]
fn typing_a_size_shows_done_and_cancel_but_no_new_line() {
    let sizing = EditorMode {
        typing: true,
        sizing: true,
        ..mode(EditorTool::Pen)
    };
    assert_eq!(labels(&sizing), ["done", "cancel"]);
}

#[test]
fn history_keys_and_buttons_follow_what_can_be_undone() {
    let keymap = chosen(&[]);
    let empty = EditorMode {
        can_undo: false,
        can_redo: false,
        ..mode(EditorTool::Pen)
    };
    assert_eq!(keymap.action(&stroke("u", Modifiers::none()), &empty), None);
    assert_eq!(keymap.action(&stroke("r", Modifiers::none()), &empty), None);
    assert!(!says(&labels(&empty), "undo"));
    assert!(says(&labels(&mode(EditorTool::Pen)), "undo"));
}

#[test]
fn a_running_save_or_copy_blocks_every_output_and_history_command() {
    let busy = EditorMode {
        busy: true,
        ..mode(EditorTool::Pen)
    };
    for command in [
        EditorCommand::Save,
        EditorCommand::Pin,
        EditorCommand::Copy(ShotAction::Copy),
        EditorCommand::Copy(ShotAction::CopyPath),
        EditorCommand::Close,
        EditorCommand::History(HistoryAction::Undo),
        EditorCommand::History(HistoryAction::Redo),
    ] {
        assert!(!command.enabled(&busy), "{command:?}");
    }
    assert_eq!(
        labels(&busy),
        ["activate", "move", "select", "draw", "text", "hue", "smaller", "larger", "line"]
    );
}

#[test]
fn a_chosen_key_moves_a_tool_and_its_legend() {
    let keymap = chosen(&[("select", "V")]);
    let idle = mode(EditorTool::Pen);
    assert_eq!(
        keymap.action(&stroke("v", Modifiers::none()), &idle),
        Some(EditorCommand::Tool(EditorTool::Select))
    );
    assert_eq!(keymap.action(&stroke("s", Modifiers::none()), &idle), None);
    let select = hints(&keymap, &idle)
        .into_iter()
        .find(|hint| hint.label.text() == Word::SELECT.text())
        .expect("select hint");
    assert_eq!(select.key, qol_gpui::Key::letter('v'));
}

#[test]
fn a_size_entry_answers_the_keys_its_legend_shows() {
    let keymap = chosen(&[("commit_text", "F"), ("cancel_text", "Q")]);
    let sizing = EditorMode {
        typing: true,
        sizing: true,
        ..mode(EditorTool::Pen)
    };
    let shown: Vec<_> = hints(&keymap, &sizing)
        .into_iter()
        .map(|hint| (hint.key.keystroke(), hint.label))
        .collect();
    let commands: Vec<_> = shown
        .iter()
        .map(|(stroke, _)| keymap.action(stroke.as_ref().expect("a real key"), &sizing))
        .collect();
    assert_eq!(
        commands,
        [
            Some(EditorCommand::CommitText),
            Some(EditorCommand::CancelText)
        ]
    );
}

#[test]
fn a_chosen_key_another_command_holds_is_a_clash() {
    let clashes = chosen(&[("text", "D")]).clashes(&EditorMode::every());
    let pairs: Vec<_> = clashes
        .iter()
        .map(|clash| (clash.first, clash.second))
        .collect();
    assert_eq!(pairs, [("draw", "text")]);
}
