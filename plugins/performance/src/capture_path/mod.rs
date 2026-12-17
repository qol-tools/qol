use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;

use crate::start::{AppShims, ShareOutcome};

mod platform;
mod source;

pub use source::{Source, SourceTypes};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Provider {
    Host,
    Qol,
    Other,
    None,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Frames {
    OnCard,
    Memory,
    UnknownUntilStream,
    Unknown(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Report {
    pub provider: Provider,
    pub frames: Frames,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Session {
    X11,
    Wayland,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cursor {
    Hidden,
    Embedded,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Share {
    pub source: Source,
    pub cursor: Cursor,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pick {
    Chosen(Source),
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PickTrace {
    pub request: u64,
    pub started_ms: u64,
}

impl PickTrace {
    pub fn begin(request: u64) -> Self {
        Self {
            request,
            started_ms: unix_millis(),
        }
    }

    pub fn mark(&self, stage: &str) {
        let now_ms = unix_millis();
        let line = self.line(stage, now_ms);
        if opening_is_slow(stage, now_ms.saturating_sub(self.started_ms)) {
            log::warn!("{line}, over the {OPENING_BUDGET_MS} ms budget to open the picker");
        } else {
            log::info!("{line}");
        }
    }

    fn line(&self, stage: &str, now_ms: u64) -> String {
        format!(
            "share timing request={} stage={stage} ms={}",
            self.request,
            now_ms.saturating_sub(self.started_ms)
        )
    }

    pub fn argument(&self) -> String {
        format!("{}:{}", self.request, self.started_ms)
    }

    pub fn parse(text: &str) -> Option<Self> {
        let (request, started_ms) = text.split_once(':')?;
        Some(Self {
            request: request.parse().ok()?,
            started_ms: started_ms.parse().ok()?,
        })
    }
}

const OPENING_BUDGET_MS: u64 = 300;
const OPENING_STAGES: [&str; 10] = [
    "picker_spawned",
    "picker_sent",
    "open_received",
    "child_main",
    "displays",
    "snapshots_started",
    "gpui_started",
    "surface_opened",
    "surface_presented",
    "first_frame",
];

fn opening_is_slow(stage: &str, elapsed_ms: u64) -> bool {
    elapsed_ms > OPENING_BUDGET_MS && OPENING_STAGES.contains(&stage)
}

fn unix_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64)
}

pub trait Picker: Send + Sync {
    fn open(
        &self,
        types: SourceTypes,
        preselect: Option<&str>,
        trace: PickTrace,
    ) -> Result<Box<dyn PickerWindow>, PathError>;
}

pub trait PickerWindow: Send + Sync {
    fn wait(&self) -> Result<Pick, PathError>;
    fn cancel(&self);
}

pub trait DisplayChanges: Send {
    fn next_change(&mut self) -> bool;
}

pub type ShareEnded = Arc<dyn Fn(&ShareOutcome) + Send + Sync>;

pub struct Portal {
    pub(crate) _serving: Box<dyn Send>,
}

pub trait Shims {
    fn install_shims(&self) -> Result<(), PathError>;
    fn remove_shims(&self) -> Result<(), PathError>;
    fn running_on_path(&self) -> Result<Vec<u32>, PathError>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    NotX11(Session),
    Unsupported(String),
    Unreadable(String),
    OtherBackend(Vec<String>),
    PortalDirSet(String),
    ProofOfConcept(PathBuf),
    NoRuntimeFolder,
    Owned,
}

impl fmt::Display for Refusal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotX11(session) => write!(
                formatter,
                "qol provides screen frames only in an X11 session, and this session is {}",
                session_label(*session)
            ),
            Self::Unsupported(reason) => {
                write!(
                    formatter,
                    "the capture path is not supported here: {reason}"
                )
            }
            Self::Unreadable(reason) => write!(
                formatter,
                "what claiming the path depends on could not be read: {reason}"
            ),
            Self::OtherBackend(backends) => write!(
                formatter,
                "another ScreenCast backend is installed ({}), so the stock install provides \
                 screen sharing",
                backends.join(", ")
            ),
            Self::PortalDirSet(value) => write!(
                formatter,
                "the portal frontend already reads its portals from {value}"
            ),
            Self::ProofOfConcept(path) => write!(
                formatter,
                "the proof of concept is installed ({}); run its scripts/uninstall.sh",
                path.display()
            ),
            Self::NoRuntimeFolder => {
                formatter.write_str("the session has no runtime folder for the portal route")
            }
            Self::Owned => {
                formatter.write_str("another qol-performance process owns the portal route")
            }
        }
    }
}

fn session_label(session: Session) -> &'static str {
    match session {
        Session::X11 => "X11",
        Session::Wayland => "Wayland",
        Session::Unknown => "of an unknown type",
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathError {
    NotBuilt(&'static str),
    Unsupported(String),
    Refused(Refusal),
    Route(String),
    Shims(String),
    Fault(String),
}

impl fmt::Display for PathError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotBuilt(what) => write!(formatter, "{what} is not built yet"),
            Self::Unsupported(reason) | Self::Fault(reason) => formatter.write_str(reason),
            Self::Refused(refusal) => write!(formatter, "the path stays off: {refusal}"),
            Self::Route(reason) => write!(formatter, "the portal route: {reason}"),
            Self::Shims(reason) => write!(formatter, "the start shims: {reason}"),
        }
    }
}

impl std::error::Error for PathError {}

pub fn report() -> Report {
    platform::report()
}

pub fn claim() -> Result<(), PathError> {
    platform::claim(&AppShims)
}

pub fn release() -> Result<(), PathError> {
    platform::release(&AppShims)
}

pub fn refusal() -> Option<Refusal> {
    platform::refusal()
}

pub fn serve(
    picker: Arc<dyn Picker>,
    changes: Box<dyn DisplayChanges>,
    ended: ShareEnded,
) -> Result<Portal, PathError> {
    platform::serve(picker, changes, ended)
}

pub fn stream(
    share: &Share,
    trace: Option<PickTrace>,
    on_node: &mut dyn FnMut(u32),
) -> Result<(), PathError> {
    platform::stream(share, trace, on_node)
}

pub fn support() -> Result<&'static str, String> {
    platform::support()
}

pub fn session() -> Session {
    platform::session()
}

pub fn frontend_version() -> Result<String, String> {
    platform::frontend_version()
}

pub fn other_backends() -> Result<Vec<String>, String> {
    platform::other_backends()
}

pub fn leftovers() -> Result<Vec<PathBuf>, String> {
    platform::leftovers()
}

#[cfg(test)]
mod tests {
    use super::{opening_is_slow, PickTrace};

    #[test]
    fn only_a_stage_that_opens_the_picker_counts_against_the_budget() {
        let cases = [
            ("gpui_started", 900, true),
            ("first_frame", 301, true),
            ("surface_presented", 301, true),
            ("open_received", 301, true),
            ("picker_sent", 301, true),
            ("first_frame", 300, false),
            ("picker_spawned", 40, false),
            ("chosen", 5000, false),
            ("first_buffer", 7000, false),
        ];
        for (stage, elapsed_ms, slow) in cases {
            assert_eq!(
                opening_is_slow(stage, elapsed_ms),
                slow,
                "{stage} {elapsed_ms}"
            );
        }
    }

    fn trace(request: u64, started_ms: u64) -> PickTrace {
        PickTrace {
            request,
            started_ms,
        }
    }

    #[test]
    fn a_trace_argument_round_trips_and_rejects_anything_else() {
        let cases = [
            ("7:1700000000123", Some(trace(7, 1_700_000_000_123))),
            ("0:0", Some(trace(0, 0))),
            ("", None),
            ("7", None),
            ("7:", None),
            (":5", None),
            ("a:5", None),
            ("7:b", None),
            ("-1:5", None),
            ("7:5:9", None),
        ];
        for (text, expected) in cases {
            assert_eq!(PickTrace::parse(text), expected, "text: {text:?}");
        }
        let sample = trace(3, 42);
        assert_eq!(PickTrace::parse(&sample.argument()), Some(sample));
    }

    #[test]
    fn a_timing_line_names_request_stage_and_elapsed_milliseconds() {
        let started = trace(4, 1_000);
        let cases = [
            (1_000, "share timing request=4 stage=portal_start ms=0"),
            (1_250, "share timing request=4 stage=portal_start ms=250"),
            (900, "share timing request=4 stage=portal_start ms=0"),
        ];
        for (now, line) in cases {
            assert_eq!(started.line("portal_start", now), line, "now: {now}");
        }
    }
}
