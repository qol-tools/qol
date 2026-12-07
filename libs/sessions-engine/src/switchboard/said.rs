use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

use serde::Serialize;
use serde_json::Value;

const FIRST_WINDOW: u64 = 1 << 20;
const WINDOW_GROWTH: u64 = 4;
const LAST_WINDOW: u64 = 1 << 26;
const TEXT_CHARS: usize = 8_000;
const ROWS_MAX: usize = 400;
const USER: &str = "user";
const ASSISTANT: &str = "assistant";
const USER_TAG: &str = "\"type\":\"user\"";
const ASSISTANT_TAG: &str = "\"type\":\"assistant\"";
const ATTACHMENT: &str = "attachment";
const QUEUED: &str = "queued_command";
const QUEUED_TAG: &str = "\"type\":\"queued_command\"";
const TYPED_BY: [&str; 2] = ["human", "coordinator"];
const TEXT: &str = "text";
const THINKING: &str = "thinking";
const THINKING_DISPLAY: &str = "thinkingDisplay";
const UPDATES: &str = "updates";
const CONTENT: &str = "/message/content";
const IS_META: &str = "isMeta";
const ORIGIN: &str = "origin";
const TOOL_USE: &str = "tool_use";
const STOP_REASON: &str = "/message/stop_reason";
const HANDBACK: &str = "SubagentHandback";

#[derive(Debug, PartialEq, Eq, Serialize)]
pub(super) struct Said {
    role: &'static str,
    text: String,
}

fn clipped(text: String) -> String {
    match text.char_indices().nth(TEXT_CHARS) {
        Some((at, _)) => format!("{}\u{2026}", &text[..at]),
        None => text,
    }
}

fn words_of(content: &Value, kind: &str) -> Option<String> {
    let text = match content {
        Value::String(text) => text.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .filter(|block| block.get("type").and_then(Value::as_str) == Some(kind))
            .filter_map(|block| block.get(kind).and_then(Value::as_str))
            .collect(),
        _ => return None,
    };
    (!text.trim().is_empty()).then_some(text)
}

fn text_of(row: &Value) -> Option<String> {
    words_of(row.pointer(CONTENT)?, TEXT)
}

fn update_of(row: &Value) -> Option<String> {
    if row.get(THINKING_DISPLAY).and_then(Value::as_str) != Some(UPDATES) {
        return None;
    }
    words_of(row.pointer(CONTENT)?, THINKING)
}

fn typed_mid_turn(row: &Value) -> Option<String> {
    let queued = row.get(ATTACHMENT)?;
    if queued.get("type").and_then(Value::as_str) != Some(QUEUED) {
        return None;
    }
    let sender = queued.pointer("/origin/kind").and_then(Value::as_str)?;
    if !TYPED_BY.contains(&sender) {
        return None;
    }
    words_of(queued.get("prompt")?, TEXT)
}

fn is_hidden(row: &Value) -> bool {
    row.get(IS_META).and_then(Value::as_bool) == Some(true)
        && !row.get(ORIGIN).is_some_and(Value::is_object)
}

enum Row {
    Shown(Said),
    Reply { said: Said, before_tool: bool },
    Handback(Said),
    Acts,
}

fn tool_calls(row: &Value) -> impl Iterator<Item = &Value> {
    row.pointer(CONTENT)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|block| block.get("type").and_then(Value::as_str) == Some(TOOL_USE))
}

fn is_handback(block: &Value) -> bool {
    block.get("name").and_then(Value::as_str) == Some(HANDBACK)
}

fn calls_a_tool(row: &Value) -> bool {
    tool_calls(row).any(|block| !is_handback(block))
}

fn handed_back(row: &Value) -> Option<String> {
    tool_calls(row)
        .filter(|block| is_handback(block))
        .filter_map(|block| block.pointer("/input/message").and_then(Value::as_str))
        .find(|message| !message.trim().is_empty())
        .map(str::to_owned)
}

fn ends_in_a_tool_call(row: &Value) -> bool {
    row.pointer(STOP_REASON).and_then(Value::as_str) == Some(TOOL_USE)
}

fn said(role: &'static str, text: String) -> Said {
    Said {
        role,
        text: clipped(text),
    }
}

fn row_of(line: &str) -> Option<Row> {
    if ![USER_TAG, ASSISTANT_TAG, QUEUED_TAG]
        .iter()
        .any(|tag| line.contains(tag))
    {
        return None;
    }
    let row: Value = serde_json::from_str(line).ok()?;
    Some(match row.get("type").and_then(Value::as_str)? {
        USER if is_hidden(&row) => return None,
        USER => Row::Shown(said(USER, text_of(&row)?)),
        ASSISTANT if calls_a_tool(&row) => Row::Acts,
        ASSISTANT => match (text_of(&row), handed_back(&row)) {
            (text, Some(message)) => Row::Handback(said(
                ASSISTANT,
                text.into_iter()
                    .chain([message])
                    .collect::<Vec<_>>()
                    .join("\n\n"),
            )),
            (Some(text), None) => Row::Reply {
                said: said(ASSISTANT, text),
                before_tool: ends_in_a_tool_call(&row),
            },
            (None, None) => Row::Shown(said(ASSISTANT, update_of(&row)?)),
        },
        ATTACHMENT => Row::Shown(said(USER, typed_mid_turn(&row)?)),
        _ => return None,
    })
}

fn tail(file: &mut File, len: u64, window: u64) -> io::Result<Vec<u8>> {
    let start = len.saturating_sub(window);
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    file.take(len - start).read_to_end(&mut bytes)?;
    Ok(bytes)
}

fn newest_in(bytes: &[u8], is_whole: bool, rows: usize) -> Vec<Said> {
    let text = String::from_utf8_lossy(bytes);
    let mut lines = text.lines();
    if !is_whole {
        lines.next();
    }
    let mut acts_later = false;
    let mut handback_next = false;
    let mut shown = Vec::new();
    for row in lines.rev().filter_map(row_of) {
        let was_handback_next = std::mem::replace(&mut handback_next, false);
        match row {
            Row::Acts => acts_later = true,
            Row::Handback(one) => {
                handback_next = true;
                if !acts_later {
                    shown.push(one);
                }
            }
            Row::Reply { said, before_tool } => {
                if !acts_later && (!before_tool || was_handback_next) {
                    shown.push(said);
                }
            }
            Row::Shown(one) => {
                if one.role == USER {
                    acts_later = false;
                }
                shown.push(one);
            }
        }
        if shown.len() >= rows {
            break;
        }
    }
    shown
}

pub(super) fn newest(transcript: &Path, rows: usize) -> Vec<Said> {
    let rows = rows.clamp(1, ROWS_MAX);
    let Ok(mut file) = File::open(transcript) else {
        return Vec::new();
    };
    let Ok(len) = file.metadata().map(|metadata| metadata.len()) else {
        return Vec::new();
    };
    let mut window = FIRST_WINDOW;
    loop {
        let Ok(bytes) = tail(&mut file, len, window) else {
            return Vec::new();
        };
        let is_whole = window >= len;
        let mut said = newest_in(&bytes, is_whole, rows);
        if said.len() >= rows || is_whole || window >= LAST_WINDOW {
            said.reverse();
            return said;
        }
        window = window.saturating_mul(WINDOW_GROWTH);
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use serde_json::json;

    use super::*;

    fn row(kind: &str, content: Value) -> String {
        json!({"type": kind, "message": {"content": content}}).to_string()
    }

    fn said(role: &'static str, text: &str) -> Said {
        Said {
            role,
            text: text.to_owned(),
        }
    }

    fn written(rows: &[String]) -> (tempfile::TempDir, std::path::PathBuf) {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("agent-a1.jsonl");
        fs::write(
            &path,
            rows.iter()
                .map(|row| format!("{row}\n"))
                .collect::<String>(),
        )
        .unwrap();
        (root, path)
    }

    #[test]
    fn the_newest_words_come_back_oldest_first_without_tool_rows() {
        let (_root, path) = written(&[
            row("user", json!("first ask")),
            row("assistant", json!([{"type": "thinking", "thinking": "hm"}])),
            row(
                "assistant",
                json!([{"type": "tool_use", "name": "Bash", "input": {}}]),
            ),
            row("user", json!([{"type": "tool_result", "content": "ran"}])),
            row("attachment", json!("not a message")),
            "not json".to_owned(),
            row(
                "assistant",
                json!([{"type": "text", "text": "Amber "}, {"type": "text", "text": "or teal?"}]),
            ),
            row("user", json!([{"type": "text", "text": "teal"}])),
            row("assistant", json!("   ")),
        ]);

        assert_eq!(
            newest(&path, 10),
            vec![
                said(USER, "first ask"),
                said(ASSISTANT, "Amber or teal?"),
                said(USER, "teal"),
            ]
        );
        assert_eq!(
            newest(&path, 2),
            vec![said(ASSISTANT, "Amber or teal?"), said(USER, "teal")]
        );
        assert_eq!(newest(&path, 0), vec![said(USER, "teal")]);
        assert_eq!(newest(Path::new("/missing/agent-a1.jsonl"), 5), Vec::new());
    }

    #[test]
    fn a_row_claude_code_hides_is_left_out_unless_someone_sent_it() {
        let meta = |content: &str, origin: Option<Value>| {
            let mut row = json!({"type": "user", "isMeta": true, "message": {"content": content}});
            if let Some(origin) = origin {
                row["origin"] = origin;
            }
            row.to_string()
        };
        let (_root, path) = written(&[
            row("user", json!("load the commit skill")),
            meta("Base directory for this skill: /skills/commit", None),
            meta("[Image: original 2560x1440, displayed at 2000x1125]", None),
            meta("Stop hook feedback:\nWatch the pull request.", None),
            meta(
                "The coordinator sent a message while you were working:\nteal",
                Some(json!({"kind": "coordinator"})),
            ),
            meta(
                "The user sent a new message while you were working:\namber",
                Some(json!({"kind": "human"})),
            ),
            meta("origin is not an object", Some(json!(null))),
            json!({"type": "assistant", "isMeta": true, "message": {"content": "Loaded."}})
                .to_string(),
        ]);

        assert_eq!(
            newest(&path, 10),
            vec![
                said(USER, "load the commit skill"),
                said(
                    USER,
                    "The coordinator sent a message while you were working:\nteal"
                ),
                said(
                    USER,
                    "The user sent a new message while you were working:\namber"
                ),
                said(ASSISTANT, "Loaded."),
            ]
        );
        assert_eq!(
            newest(&path, 2),
            vec![
                said(
                    USER,
                    "The user sent a new message while you were working:\namber"
                ),
                said(ASSISTANT, "Loaded."),
            ]
        );
    }

    #[test]
    fn words_typed_mid_turn_and_the_updates_claude_code_shows_are_kept() {
        let queued = |sender: Option<&str>, prompt: Value| {
            let mut attachment = json!({"type": "queued_command", "prompt": prompt});
            if let Some(sender) = sender {
                attachment["origin"] = json!({"kind": sender});
            }
            json!({"type": "attachment", "attachment": attachment}).to_string()
        };
        let thought = |display: Option<&str>, thinking: &str| {
            let mut row = json!({
                "type": "assistant",
                "message": {"content": [{"type": "thinking", "thinking": thinking}]},
            });
            if let Some(display) = display {
                row["thinkingDisplay"] = json!(display);
            }
            row.to_string()
        };
        let (_root, path) = written(&[
            row("user", json!("fix the jolt")),
            thought(Some("updates"), ""),
            queued(Some("human"), json!("what are you doing ??")),
            queued(
                Some("task-notification"),
                json!("<task-notification>\nthe build ended"),
            ),
            queued(None, json!("3 background agents were stopped by the user")),
            json!({"type": "attachment", "attachment": {
                "type": "hook_additional_context",
                "prompt": "not typed by anyone",
                "origin": {"kind": "human"},
            }})
            .to_string(),
            thought(Some("updates"), "I stopped using the window."),
            thought(Some("omitted"), "kept to itself"),
            thought(None, "kept to itself"),
            queued(
                Some("coordinator"),
                json!([{"type": "text", "text": "go "}, {"type": "text", "text": "on"}]),
            ),
            queued(Some("human"), json!("  ")),
        ]);

        assert_eq!(
            newest(&path, 10),
            vec![
                said(USER, "fix the jolt"),
                said(USER, "what are you doing ??"),
                said(ASSISTANT, "I stopped using the window."),
                said(USER, "go on"),
            ]
        );
    }

    #[test]
    fn words_past_the_first_window_are_found_and_a_row_cut_by_the_window_is_skipped() {
        let filler = "x".repeat(700_000);
        let (_root, path) = written(&[
            row("assistant", json!("far back")),
            row(
                "user",
                json!([{"type": "tool_result", "content": filler.clone()}]),
            ),
            row("user", json!([{"type": "tool_result", "content": filler}])),
            row("assistant", json!("near the end")),
        ]);
        let bytes = fs::read(&path).unwrap();
        let window = &bytes[bytes.len() - 600_000..];

        assert_eq!(
            newest_in(window, false, 5),
            vec![said(ASSISTANT, "near the end")]
        );
        assert_eq!(
            newest(&path, 5),
            vec![said(ASSISTANT, "far back"), said(ASSISTANT, "near the end")]
        );
    }

    #[test]
    fn only_the_last_words_of_a_turn_show_and_words_before_a_tool_call_are_left_out() {
        let spoke = |text: &str, stop: &str| {
            json!({"type": "assistant", "message": {"content": [{"type": "text", "text": text}], "stop_reason": stop}})
                .to_string()
        };
        let acted = || {
            json!({"type": "assistant", "message": {"content": [{"type": "tool_use", "name": "Bash", "input": {}}], "stop_reason": "tool_use"}})
                .to_string()
        };
        let result = || row("user", json!([{"type": "tool_result", "content": "ran"}]));
        let sent = |text: &str| {
            json!({"type": "user", "isMeta": true, "origin": {"kind": "coordinator"}, "message": {"content": text}})
                .to_string()
        };
        let hook = json!({"type": "user", "isMeta": true, "message": {"content": "Stop hook feedback:\nstart the watcher"}})
            .to_string();
        let update = json!({
            "type": "assistant",
            "thinkingDisplay": "updates",
            "message": {"content": [{"type": "thinking", "thinking": "Reading the board."}], "stop_reason": "tool_use"},
        })
        .to_string();
        let (_root, path) = written(&[
            sent("merge it"),
            spoke("The user said to merge green work.", "tool_use"),
            acted(),
            result(),
            spoke("Merged.", "end_turn"),
            hook,
            acted(),
            result(),
            spoke("Merged, and the watcher runs.", "end_turn"),
            sent("what next?"),
            update,
            acted(),
            result(),
            row(
                "assistant",
                json!([{"type": "text", "text": "Checking first."}, {"type": "tool_use", "name": "Bash", "input": {}}]),
            ),
            result(),
            spoke("Still running.", "tool_use"),
        ]);

        assert_eq!(
            newest(&path, 10),
            vec![
                said(USER, "merge it"),
                said(ASSISTANT, "Merged, and the watcher runs."),
                said(USER, "what next?"),
                said(ASSISTANT, "Reading the board."),
            ]
        );
        assert_eq!(
            newest(&path, 2),
            vec![
                said(USER, "what next?"),
                said(ASSISTANT, "Reading the board.")
            ]
        );
    }

    #[test]
    fn a_turn_that_ends_in_a_handback_shows_its_words_and_the_handed_back_report() {
        let handback = |message: &str| {
            json!({"type": "assistant", "message": {"content": [{"type": "tool_use", "name": "SubagentHandback", "input": {"message": message}}], "stop_reason": "tool_use"}})
                .to_string()
        };
        let (_root, path) = written(&[
            row("user", json!("so what now?")),
            json!({"type": "assistant", "message": {"content": [{"type": "text", "text": "Checked."}], "stop_reason": "tool_use"}})
                .to_string(),
            handback("Try it now."),
            row("user", json!("and then?")),
            json!({"type": "assistant", "message": {"content": [{"type": "text", "text": "Done."}, {"type": "tool_use", "name": "SubagentHandback", "input": {"message": "It stays a draft."}}]}})
                .to_string(),
            row("user", json!("last?")),
            handback("  "),
        ]);

        assert_eq!(
            newest(&path, 10),
            vec![
                said(USER, "so what now?"),
                said(ASSISTANT, "Checked."),
                said(ASSISTANT, "Try it now."),
                said(USER, "and then?"),
                said(ASSISTANT, "Done.\n\nIt stays a draft."),
                said(USER, "last?"),
            ]
        );
    }

    #[test]
    fn a_long_message_is_cut_on_a_character_boundary() {
        let long = "\u{e9}".repeat(TEXT_CHARS + 5);
        let (_root, path) = written(&[row("assistant", json!(long))]);

        let found = newest(&path, 1);

        assert_eq!(found[0].text.chars().count(), TEXT_CHARS + 1);
        assert!(found[0].text.ends_with('\u{2026}'));
    }
}
