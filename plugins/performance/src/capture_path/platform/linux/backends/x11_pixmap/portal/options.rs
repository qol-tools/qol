use std::collections::HashMap;

use zbus::zvariant::{OwnedValue, Value};

use super::session::{Answer, Screen};
use crate::capture_path::Cursor;

pub(super) const SOURCE_MONITOR: u32 = 1;
pub(super) const CURSOR_HIDDEN: u32 = 1;
pub(super) const CURSOR_EMBEDDED: u32 = 2;
pub(super) const RESPONSE_SUCCESS: u32 = 0;
pub(super) const RESPONSE_CANCELLED: u32 = 1;
pub(super) const RESPONSE_OTHER: u32 = 2;

const TYPES: &str = "types";
const CURSOR_MODE: &str = "cursor_mode";
const STREAMS: &str = "streams";
const PERSIST_MODE: &str = "persist_mode";
const PERSIST_NEVER: u32 = 0;

pub(super) type Vardict = HashMap<String, OwnedValue>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Unserved {
    NoMonitors,
    CursorMode,
    Malformed(&'static str),
}

pub(super) fn selected_cursor(options: &Vardict) -> Result<Cursor, Unserved> {
    if let Some(types) = options.get(TYPES) {
        let types = u32::try_from(types).map_err(|_| Unserved::Malformed(TYPES))?;
        if types & SOURCE_MONITOR == 0 {
            return Err(Unserved::NoMonitors);
        }
    }
    let Some(mode) = options.get(CURSOR_MODE) else {
        return Ok(Cursor::Hidden);
    };
    match u32::try_from(mode).map_err(|_| Unserved::Malformed(CURSOR_MODE))? {
        CURSOR_HIDDEN => Ok(Cursor::Hidden),
        CURSOR_EMBEDDED => Ok(Cursor::Embedded),
        _ => Err(Unserved::CursorMode),
    }
}

pub(super) fn reply_of(answer: &Answer) -> (u32, Vardict) {
    match answer {
        Answer::Started { node, screen } => match started(*node, screen) {
            Ok(results) => (RESPONSE_SUCCESS, results),
            Err(error) => {
                log::warn!(
                    "the stream of {} cannot be described: {error}",
                    screen.connector
                );
                (RESPONSE_OTHER, Vardict::new())
            }
        },
        Answer::Cancelled => (RESPONSE_CANCELLED, Vardict::new()),
        Answer::Failed => (RESPONSE_OTHER, Vardict::new()),
    }
}

pub(super) fn empty_reply(response: u32) -> (u32, Vardict) {
    (response, Vardict::new())
}

fn started(node: u32, screen: &Screen) -> zbus::zvariant::Result<Vardict> {
    let monitor = screen.monitor;
    let properties: HashMap<String, Value<'static>> = HashMap::from([
        ("position".to_owned(), Value::from((monitor.x, monitor.y))),
        (
            "size".to_owned(),
            Value::from((monitor.width, monitor.height)),
        ),
        ("source_type".to_owned(), Value::from(SOURCE_MONITOR)),
    ]);
    let streams = Value::from(vec![(node, properties)]);
    Ok(HashMap::from([
        (STREAMS.to_owned(), streams.try_into_owned()?),
        (PERSIST_MODE.to_owned(), OwnedValue::from(PERSIST_NEVER)),
    ]))
}

#[cfg(test)]
mod tests {
    use super::super::session::Monitor;
    use super::*;

    fn options(entries: &[(&str, Value<'static>)]) -> Vardict {
        entries
            .iter()
            .map(|(key, value)| ((*key).to_owned(), value.try_to_owned().unwrap()))
            .collect()
    }

    #[test]
    fn a_selection_is_served_when_it_asks_for_monitors_and_a_cursor_mode_on_offer() {
        let cases = [
            (vec![], Ok(Cursor::Hidden)),
            (vec![("types", Value::from(1_u32))], Ok(Cursor::Hidden)),
            (vec![("types", Value::from(3_u32))], Ok(Cursor::Hidden)),
            (vec![("types", Value::from(7_u32))], Ok(Cursor::Hidden)),
            (
                vec![("types", Value::from(2_u32))],
                Err(Unserved::NoMonitors),
            ),
            (
                vec![("types", Value::from(4_u32))],
                Err(Unserved::NoMonitors),
            ),
            (
                vec![("types", Value::from(0_u32))],
                Err(Unserved::NoMonitors),
            ),
            (
                vec![("types", Value::from("monitor"))],
                Err(Unserved::Malformed("types")),
            ),
            (
                vec![("cursor_mode", Value::from(1_u32))],
                Ok(Cursor::Hidden),
            ),
            (
                vec![("cursor_mode", Value::from(2_u32))],
                Ok(Cursor::Embedded),
            ),
            (
                vec![("cursor_mode", Value::from(4_u32))],
                Err(Unserved::CursorMode),
            ),
            (
                vec![("cursor_mode", Value::from(3_u32))],
                Err(Unserved::CursorMode),
            ),
            (
                vec![("cursor_mode", Value::from(0_u32))],
                Err(Unserved::CursorMode),
            ),
            (
                vec![("cursor_mode", Value::from(true))],
                Err(Unserved::Malformed("cursor_mode")),
            ),
            (
                vec![
                    ("types", Value::from(1_u32)),
                    ("cursor_mode", Value::from(2_u32)),
                    ("multiple", Value::from(true)),
                    ("persist_mode", Value::from(2_u32)),
                    ("handle_token", Value::from("t1")),
                    ("not-a-portal-option", Value::from("ü")),
                ],
                Ok(Cursor::Embedded),
            ),
        ];
        for (entries, expected) in cases {
            assert_eq!(
                selected_cursor(&options(&entries)),
                expected,
                "options: {entries:?}"
            );
        }
    }

    #[test]
    fn a_started_share_describes_one_monitor_stream_that_is_never_persisted() {
        let screen = Screen {
            connector: "DP-2".into(),
            monitor: Monitor {
                x: 2560,
                y: -120,
                width: 1920,
                height: 1080,
            },
        };
        let (response, results) = reply_of(&Answer::Started { node: 63, screen });
        assert_eq!(response, RESPONSE_SUCCESS);
        assert_eq!(
            u32::try_from(&results["persist_mode"]).unwrap(),
            PERSIST_NEVER
        );
        let streams = <Vec<(u32, HashMap<String, OwnedValue>)>>::try_from(
            results["streams"].try_clone().unwrap(),
        )
        .unwrap();
        assert_eq!(streams.len(), 1);
        let (node, properties) = &streams[0];
        assert_eq!(*node, 63);
        assert_eq!(
            <(i32, i32)>::try_from(properties["position"].try_clone().unwrap()).unwrap(),
            (2560, -120)
        );
        assert_eq!(
            <(i32, i32)>::try_from(properties["size"].try_clone().unwrap()).unwrap(),
            (1920, 1080)
        );
        assert_eq!(
            u32::try_from(&properties["source_type"]).unwrap(),
            SOURCE_MONITOR
        );
    }

    #[test]
    fn an_unstarted_share_answers_with_its_response_and_no_results() {
        let cases = [
            (Answer::Cancelled, RESPONSE_CANCELLED),
            (Answer::Failed, RESPONSE_OTHER),
        ];
        for (answer, response) in cases {
            assert_eq!(
                reply_of(&answer),
                (response, Vardict::new()),
                "answer: {answer:?}"
            );
        }
    }
}
