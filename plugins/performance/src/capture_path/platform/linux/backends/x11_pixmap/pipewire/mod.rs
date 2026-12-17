use std::fmt;

use super::capture::{Capture, CaptureError, CursorMode, LoadError};
use crate::capture_path::{PickTrace, Source};
use ffi::Api;
use session::Session;
use wakeups::Wakeups;

mod ffi;
#[cfg(test)]
mod fixtures;
mod pacing;
mod params;
mod pod;
mod session;
mod state;
mod wakeups;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum StreamError {
    Load(LoadError),
    Capture(CaptureError),
    NoDaemon,
    Null(&'static str),
    Call { call: &'static str, code: i32 },
    System { call: &'static str, errno: i32 },
    MemoryRequested,
    Failed(String),
    Disconnected,
    Reentered(&'static str),
    NoDataPlane,
}

impl From<LoadError> for StreamError {
    fn from(error: LoadError) -> Self {
        Self::Load(error)
    }
}

impl From<CaptureError> for StreamError {
    fn from(error: CaptureError) -> Self {
        Self::Capture(error)
    }
}

impl fmt::Display for StreamError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Load(error) => write!(formatter, "{error}"),
            Self::Capture(error) => write!(formatter, "{error}"),
            Self::NoDaemon => formatter.write_str("PipeWire is not running for this session"),
            Self::Null(call) => write!(formatter, "{call} returned nothing"),
            Self::Call { call, code } => write!(formatter, "{call} failed with {code}"),
            Self::System { call, errno } => write!(formatter, "{call} failed with errno {errno}"),
            Self::MemoryRequested => formatter.write_str(
                "the consumer asked for memory buffers, and only DMA-BUF frames are served",
            ),
            Self::Failed(reason) => write!(formatter, "the PipeWire stream failed: {reason}"),
            Self::Disconnected => formatter.write_str("the PipeWire stream was disconnected"),
            Self::Reentered(event) => {
                write!(
                    formatter,
                    "PipeWire called {event} while a frame was in use"
                )
            }
            Self::NoDataPlane => {
                formatter.write_str("PipeWire handed out a buffer with no data plane")
            }
        }
    }
}

impl std::error::Error for StreamError {}

pub(crate) fn publish(
    source: &Source,
    cursor: CursorMode,
    trace: Option<PickTrace>,
    on_node: &mut dyn FnMut(u32),
) -> Result<(), StreamError> {
    let wakeups = Wakeups::open()?;
    let api = Api::load()?;
    let capture = Capture::open(source, cursor)?;
    let mut session = Session::start(api, capture, &description(source), trace)?;
    ended_cleanly(session.run(&wakeups, on_node))
}

fn ended_cleanly(run: Result<(), StreamError>) -> Result<(), StreamError> {
    match run {
        Err(StreamError::Capture(CaptureError::WindowGone { xid })) => {
            log::info!("the shared window {xid} was closed or hidden, so its stream ends");
            Ok(())
        }
        other => other,
    }
}

fn description(source: &Source) -> String {
    match source {
        Source::Monitor(connector) => connector.clone(),
        Source::Window(_) => source.describe(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_window_that_went_away_ends_the_stream_without_a_fault() {
        let gone = StreamError::Capture(CaptureError::WindowGone { xid: 9 });
        assert_eq!(ended_cleanly(Err(gone)), Ok(()));
        assert_eq!(ended_cleanly(Ok(())), Ok(()));
        let faults = [
            StreamError::Capture(CaptureError::NoDisplay),
            StreamError::Capture(CaptureError::WindowNotFound { xid: 9 }),
            StreamError::Disconnected,
        ];
        for fault in faults {
            assert_eq!(ended_cleanly(Err(fault.clone())), Err(fault));
        }
    }

    #[test]
    fn a_node_is_described_by_its_connector_or_its_window() {
        assert_eq!(description(&Source::Monitor("DP-2".into())), "DP-2");
        assert_eq!(description(&Source::Window(77_594_631)), "window 77594631");
    }

    #[test]
    fn every_stream_fault_reads_as_one_line() {
        let cases = [
            (
                StreamError::Load(LoadError::Missing(c"libpipewire-0.3.so.0")),
                "libpipewire-0.3.so.0 is not installed",
            ),
            (
                StreamError::Capture(CaptureError::NoDisplay),
                "the X display cannot be opened",
            ),
            (
                StreamError::NoDaemon,
                "PipeWire is not running for this session",
            ),
            (
                StreamError::Null("pw_stream_new"),
                "pw_stream_new returned nothing",
            ),
            (
                StreamError::Call {
                    call: "pw_stream_connect",
                    code: -22,
                },
                "pw_stream_connect failed with -22",
            ),
            (
                StreamError::System {
                    call: "poll",
                    errno: 4,
                },
                "poll failed with errno 4",
            ),
            (
                StreamError::MemoryRequested,
                "the consumer asked for memory buffers, and only DMA-BUF frames are served",
            ),
            (
                StreamError::Failed("no more buffers".into()),
                "the PipeWire stream failed: no more buffers",
            ),
            (
                StreamError::Disconnected,
                "the PipeWire stream was disconnected",
            ),
            (
                StreamError::Reentered("add_buffer"),
                "PipeWire called add_buffer while a frame was in use",
            ),
            (
                StreamError::NoDataPlane,
                "PipeWire handed out a buffer with no data plane",
            ),
        ];
        for (error, expected) in cases {
            let text = error.to_string();
            assert_eq!(text, expected, "error: {error:?}");
            assert!(!text.contains('\n'), "error: {error:?}");
        }
    }
}
