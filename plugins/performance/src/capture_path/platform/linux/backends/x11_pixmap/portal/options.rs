use std::collections::HashMap;

use zbus::zvariant::{OwnedValue, Value};

use super::session::{Answer, Target};
use crate::capture_path::{Cursor, SourceTypes};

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
    NoSources,
    CursorMode,
    Malformed(&'static str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Selection {
    pub(super) cursor: Cursor,
    pub(super) types: SourceTypes,
}

pub(super) fn selected(options: &Vardict) -> Result<Selection, Unserved> {
    Ok(Selection {
        cursor: selected_cursor(options)?,
        types: selected_types(options)?,
    })
}

fn selected_types(options: &Vardict) -> Result<SourceTypes, Unserved> {
    let Some(types) = options.get(TYPES) else {
        return Ok(SourceTypes::Monitors);
    };
    let bits = u32::try_from(types).map_err(|_| Unserved::Malformed(TYPES))?;
    SourceTypes::from_bits(bits).ok_or(Unserved::NoSources)
}

fn selected_cursor(options: &Vardict) -> Result<Cursor, Unserved> {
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
        Answer::Started { node, target } => match started(*node, target) {
            Ok(results) => (RESPONSE_SUCCESS, results),
            Err(error) => {
                log::warn!(
                    "the stream of {} cannot be described: {error}",
                    target.source().describe()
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

fn stream_properties(target: &Target) -> HashMap<String, Value<'static>> {
    match target {
        Target::Screen(screen) => {
            let monitor = screen.monitor;
            HashMap::from([
                ("position".to_owned(), Value::from((monitor.x, monitor.y))),
                (
                    "size".to_owned(),
                    Value::from((monitor.width, monitor.height)),
                ),
                (
                    "source_type".to_owned(),
                    Value::from(SourceTypes::Monitors.bits()),
                ),
            ])
        }
        Target::Pane(pane) => HashMap::from([
            (
                "size".to_owned(),
                Value::from((pane.area.width, pane.area.height)),
            ),
            (
                "source_type".to_owned(),
                Value::from(SourceTypes::Windows.bits()),
            ),
        ]),
    }
}

fn started(node: u32, target: &Target) -> zbus::zvariant::Result<Vardict> {
    let properties = stream_properties(target);
    let streams = Value::from(vec![(node, properties)]);
    Ok(HashMap::from([
        (STREAMS.to_owned(), streams.try_into_owned()?),
        (PERSIST_MODE.to_owned(), OwnedValue::from(PERSIST_NEVER)),
    ]))
}

#[cfg(test)]
mod tests {
    use super::super::session::{Monitor, Pane, Screen};
    use super::*;

    fn served(cursor: Cursor, types: SourceTypes) -> Result<Selection, Unserved> {
        Ok(Selection { cursor, types })
    }

    fn options(entries: &[(&str, Value<'static>)]) -> Vardict {
        entries
            .iter()
            .map(|(key, value)| ((*key).to_owned(), value.try_to_owned().unwrap()))
            .collect()
    }

    #[test]
    fn a_selection_is_served_when_it_asks_for_monitors_or_windows_and_a_cursor_mode_on_offer() {
        use Cursor::{Embedded, Hidden};
        use SourceTypes::{Both, Monitors, Windows};
        let cases = [
            (vec![], served(Hidden, Monitors)),
            (
                vec![("types", Value::from(1_u32))],
                served(Hidden, Monitors),
            ),
            (vec![("types", Value::from(2_u32))], served(Hidden, Windows)),
            (vec![("types", Value::from(3_u32))], served(Hidden, Both)),
            (
                vec![("types", Value::from(5_u32))],
                served(Hidden, Monitors),
            ),
            (vec![("types", Value::from(6_u32))], served(Hidden, Windows)),
            (vec![("types", Value::from(7_u32))], served(Hidden, Both)),
            (
                vec![("types", Value::from(4_u32))],
                Err(Unserved::NoSources),
            ),
            (
                vec![("types", Value::from(0_u32))],
                Err(Unserved::NoSources),
            ),
            (
                vec![("types", Value::from(8_u32))],
                Err(Unserved::NoSources),
            ),
            (
                vec![("types", Value::from("monitor"))],
                Err(Unserved::Malformed("types")),
            ),
            (
                vec![("cursor_mode", Value::from(1_u32))],
                served(Hidden, Monitors),
            ),
            (
                vec![("cursor_mode", Value::from(2_u32))],
                served(Embedded, Monitors),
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
                    ("types", Value::from(2_u32)),
                    ("cursor_mode", Value::from(2_u32)),
                    ("multiple", Value::from(true)),
                    ("persist_mode", Value::from(2_u32)),
                    ("handle_token", Value::from("t1")),
                    ("not-a-portal-option", Value::from("ü")),
                ],
                served(Embedded, Windows),
            ),
        ];
        for (entries, expected) in cases {
            assert_eq!(
                selected(&options(&entries)),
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
        let (response, results) = reply_of(&Answer::Started {
            node: 63,
            target: Target::Screen(screen),
        });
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
            SourceTypes::Monitors.bits()
        );
    }

    #[test]
    fn a_started_window_share_gives_the_window_size_and_no_position() {
        let pane = Pane {
            xid: 77_594_631,
            area: Monitor {
                x: -40,
                y: 90,
                width: 1280,
                height: 720,
            },
        };
        let (response, results) = reply_of(&Answer::Started {
            node: 12,
            target: Target::Pane(pane),
        });
        assert_eq!(response, RESPONSE_SUCCESS);
        let streams = <Vec<(u32, HashMap<String, OwnedValue>)>>::try_from(
            results["streams"].try_clone().unwrap(),
        )
        .unwrap();
        assert_eq!(streams.len(), 1);
        let (node, properties) = &streams[0];
        assert_eq!(*node, 12);
        assert_eq!(
            <(i32, i32)>::try_from(properties["size"].try_clone().unwrap()).unwrap(),
            (1280, 720)
        );
        assert_eq!(
            u32::try_from(&properties["source_type"]).unwrap(),
            SourceTypes::Windows.bits()
        );
        assert!(!properties.contains_key("position"));
        assert_eq!(
            u32::try_from(&results["persist_mode"]).unwrap(),
            PERSIST_NEVER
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
