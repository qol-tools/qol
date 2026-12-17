use serde::{Deserialize, Serialize};

use crate::capture_path::{PathError, Pick, PickTrace, Source, SourceTypes};

pub mod cli;

pub const HOST_ARGUMENT: &str = "__qol-picker-host";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Command {
    Open {
        id: u64,
        types: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        preselect: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        trace: Option<String>,
    },
    Cancel {
        id: u64,
    },
    Theme {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        native: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        accent: Option<String>,
    },
}

impl Command {
    pub fn open(
        id: u64,
        types: SourceTypes,
        preselect: Option<&str>,
        trace: Option<PickTrace>,
    ) -> Self {
        Self::Open {
            id,
            types: types.bits(),
            preselect: preselect.map(str::to_owned),
            trace: trace.map(|trace| trace.argument()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenRequest {
    pub id: u64,
    pub types: SourceTypes,
    pub preselect: Option<String>,
    pub trace: Option<PickTrace>,
}

impl OpenRequest {
    pub fn from_wire(
        id: u64,
        types: u32,
        preselect: Option<String>,
        trace: Option<&str>,
    ) -> Result<Self, String> {
        let Some(wanted) = SourceTypes::from_bits(types).filter(|wanted| wanted.bits() == types)
        else {
            return Err(format!(
                "the picker was asked for source types {types}, not 1, 2 or 3"
            ));
        };
        Ok(Self {
            id,
            types: wanted,
            preselect,
            trace: trace.and_then(PickTrace::parse),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Reply {
    Chosen { id: u64, source: String },
    Cancelled { id: u64 },
    Failed { id: u64, reason: String },
}

impl Reply {
    pub fn from_pick(id: u64, pick: &Pick) -> Self {
        match pick {
            Pick::Chosen(source) => Self::Chosen {
                id,
                source: source.line(),
            },
            Pick::Cancelled => Self::Cancelled { id },
        }
    }

    pub fn failed(id: u64, reason: impl Into<String>) -> Self {
        Self::Failed {
            id,
            reason: reason.into(),
        }
    }

    pub fn id(&self) -> u64 {
        match self {
            Self::Chosen { id, .. } | Self::Cancelled { id } | Self::Failed { id, .. } => *id,
        }
    }

    pub fn into_answer(self) -> Result<Pick, PathError> {
        match self {
            Self::Chosen { source, .. } => {
                Source::parse(&source).map(Pick::Chosen).ok_or_else(|| {
                    PathError::Fault(format!("the picker answered with `{source}`, not a source"))
                })
            }
            Self::Cancelled { .. } => Ok(Pick::Cancelled),
            Self::Failed { reason, .. } => Err(PathError::Fault(reason)),
        }
    }
}

pub fn encode<T: Serialize>(message: &T) -> String {
    let mut line = serde_json::to_string(message).unwrap_or_default();
    line.push('\n');
    line
}

pub fn decode_command(line: &str) -> Result<Command, String> {
    serde_json::from_str(line.trim()).map_err(|error| format!("`{}`: {error}", line.trim()))
}

pub fn decode_reply(line: &str) -> Result<Reply, String> {
    serde_json::from_str(line.trim()).map_err(|error| format!("`{}`: {error}", line.trim()))
}

#[cfg(test)]
mod tests {
    use super::{decode_command, decode_reply, encode, Command, OpenRequest, Reply};
    use crate::capture_path::{PathError, Pick, PickTrace, Source, SourceTypes};

    #[test]
    fn a_command_is_one_json_line_that_decodes_to_itself() {
        let trace = PickTrace {
            request: 5,
            started_ms: 1_700_000_000_123,
        };
        let cases = [
            (
                Command::open(7, SourceTypes::Both, Some("DP-2"), Some(trace)),
                r#"{"type":"open","id":7,"types":3,"preselect":"DP-2","trace":"5:1700000000123"}"#,
            ),
            (
                Command::open(8, SourceTypes::Monitors, None, None),
                r#"{"type":"open","id":8,"types":1}"#,
            ),
            (Command::Cancel { id: 9 }, r#"{"type":"cancel","id":9}"#),
            (
                Command::Theme {
                    native: Some("slate".into()),
                    accent: None,
                },
                r#"{"type":"theme","native":"slate"}"#,
            ),
        ];
        for (command, wire) in cases {
            let line = encode(&command);
            assert_eq!(line, format!("{wire}\n"));
            assert_eq!(decode_command(&line), Ok(command));
        }
    }

    #[test]
    fn a_reply_names_its_request_and_one_outcome() {
        let cases = [
            (
                Reply::from_pick(3, &Pick::Chosen(Source::Monitor("DP-2".into()))),
                r#"{"type":"chosen","id":3,"source":"monitor:DP-2"}"#,
            ),
            (
                Reply::from_pick(4, &Pick::Chosen(Source::Window(77))),
                r#"{"type":"chosen","id":4,"source":"window:77"}"#,
            ),
            (
                Reply::from_pick(5, &Pick::Cancelled),
                r#"{"type":"cancelled","id":5}"#,
            ),
            (
                Reply::failed(6, "no screen"),
                r#"{"type":"failed","id":6,"reason":"no screen"}"#,
            ),
        ];
        for (reply, wire) in cases {
            let line = encode(&reply);
            assert_eq!(line, format!("{wire}\n"));
            assert_eq!(decode_reply(&line), Ok(reply));
        }
    }

    #[test]
    fn a_reply_becomes_the_answer_the_portal_waits_for() {
        let cases = [
            (
                Reply::Chosen {
                    id: 1,
                    source: "monitor:HDMI-0".into(),
                },
                Ok(Pick::Chosen(Source::Monitor("HDMI-0".into()))),
            ),
            (Reply::Cancelled { id: 1 }, Ok(Pick::Cancelled)),
            (
                Reply::failed(1, "no screen"),
                Err(PathError::Fault("no screen".into())),
            ),
            (
                Reply::Chosen {
                    id: 1,
                    source: "DP-2".into(),
                },
                Err(PathError::Fault(
                    "the picker answered with `DP-2`, not a source".into(),
                )),
            ),
        ];
        for (reply, answer) in cases {
            assert_eq!(reply.into_answer(), answer);
        }
    }

    #[test]
    fn a_line_that_is_not_a_message_is_refused() {
        let lines = [
            "",
            "{}",
            "open",
            r#"{"type":"open"}"#,
            r#"{"type":"nope","id":1}"#,
        ];
        for line in lines {
            assert!(decode_command(line).is_err(), "line: {line:?}");
            assert!(decode_reply(line).is_err(), "line: {line:?}");
        }
    }

    #[test]
    fn an_open_request_needs_known_source_types_and_ignores_a_bad_trace() {
        let ok = OpenRequest::from_wire(2, 2, Some("DP-0".into()), Some("4:900")).unwrap();
        assert_eq!(ok.types, SourceTypes::Windows);
        assert_eq!(
            ok.trace,
            Some(PickTrace {
                request: 4,
                started_ms: 900
            })
        );
        let untraced = OpenRequest::from_wire(2, 1, None, Some("x")).unwrap();
        assert_eq!(untraced.trace, None);
        for bits in [0, 4, 5, 6, 7, 8] {
            assert!(
                OpenRequest::from_wire(2, bits, None, None).is_err(),
                "bits: {bits}"
            );
        }
    }
}
