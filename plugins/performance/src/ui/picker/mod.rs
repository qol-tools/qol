use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;

use gpui::{App, Application, AsyncApp, Pixels, Size};
use qol_gpui::monitor::MonitorTracker;
use qol_gpui::source_grid::SourceGrid;
use qol_gpui::surface::{window_keys, Surface, WindowMemory};
use qol_windowing::{clients, DisplayEnumerator, Platform};

use crate::capture_path::{Pick, PickTrace, SourceTypes};
use crate::PLUGIN_ID;

pub use host::run as run_host;

use view::{PickerContent, PickerInit, PickerView, Report};

mod host;
mod monitors;
mod open_windows;
mod previews;
mod sources;
mod view;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickError {
    NoMonitors(String),
    Window(String),
}

impl fmt::Display for PickError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoMonitors(reason) => write!(formatter, "no monitor can be offered: {reason}"),
            Self::Window(reason) => write!(formatter, "the monitor picker cannot open: {reason}"),
        }
    }
}

impl std::error::Error for PickError {}

fn mark(trace: Option<PickTrace>, stage: &str) {
    if let Some(trace) = trace {
        trace.mark(stage);
    }
}

fn monitor_rows(types: SourceTypes) -> Result<Vec<monitors::MonitorRow>, PickError> {
    if !types.wants_monitors() {
        return Ok(Vec::new());
    }
    let listed = Platform
        .snapshot()
        .map(|snapshots| monitors::rows(&snapshots))
        .map_err(|error| error.to_string());
    match (listed, types.wants_windows()) {
        (Ok(rows), _) if !rows.is_empty() => Ok(rows),
        (Ok(_), false) => Err(PickError::NoMonitors("none is connected".into())),
        (Err(reason), false) => Err(PickError::NoMonitors(reason)),
        (Ok(_), true) => Ok(Vec::new()),
        (Err(reason), true) => {
            log::warn!("the picker lists no screens: {reason}");
            Ok(Vec::new())
        }
    }
}

fn window_rows(types: SourceTypes) -> Vec<open_windows::WindowRow> {
    if !types.wants_windows() {
        return Vec::new();
    }
    open_windows::rows(&clients::list(), std::process::id())
}

struct Prepared {
    content: PickerContent,
    size: Size<Pixels>,
}

fn prepare(
    types: SourceTypes,
    preselect: Option<&str>,
    trace: Option<PickTrace>,
) -> Result<Prepared, PickError> {
    let rows = monitor_rows(types)?;
    let windows = window_rows(types);
    mark(trace, "displays");
    let selected = sources::first_selected(&rows, &windows, preselect);
    let groups = sources::groups(types, &rows, &windows);
    let heading = sources::heading(types);
    let size = SourceGrid::preferred_size(&groups);
    let previews = previews::start(sources::preview_targets(&rows, &windows));
    mark(trace, "snapshots_started");
    Ok(Prepared {
        size,
        content: PickerContent {
            rows,
            windows,
            groups,
            heading,
            selected,
            trace,
            previews: Some(previews),
        },
    })
}

pub fn pick(
    types: SourceTypes,
    preselect: Option<&str>,
    trace: Option<PickTrace>,
) -> Result<Pick, PickError> {
    mark(trace, "child_main");
    let Prepared { content, size } = prepare(types, preselect, trace)?;
    let heading = content.heading;
    let answer = Rc::new(RefCell::new(None));
    let failure = Rc::new(RefCell::new(None));
    let report: Report = {
        let answer = answer.clone();
        Rc::new(move |pick: Pick, cx: &mut App| {
            answer.borrow_mut().replace(pick);
            cx.quit();
        })
    };
    let reported_failure = failure.clone();
    Application::new().run(move |cx: &mut App| {
        mark(trace, "gpui_started");
        qol_gpui::fonts::install(cx);
        qol_gpui::platform::set_accessory_policy();
        let tracker = MonitorTracker::start(cx);
        let opened = Surface::overlay_panel(WindowMemory::size_and_place(
            window_keys::PERFORMANCE_PICKER,
        ))
        .title(heading)
        .app_id(PLUGIN_ID)
        .size(size)
        .show_focused(&tracker, cx, move |dismisser, _window, cx| {
            PickerView::new(
                PickerInit {
                    content,
                    report,
                    dismisser,
                    outline: qol_gpui::monitor_frame::MonitorOutline::prepare(),
                },
                cx,
            )
        });
        match opened {
            Ok(_) => {
                mark(trace, "surface_opened");
                cx.activate(true);
            }
            Err(error) => {
                reported_failure.borrow_mut().replace(format!("{error:#}"));
                cx.spawn(async |cx: &mut AsyncApp| cx.update(|cx| cx.quit()))
                    .detach();
            }
        }
    });
    if let Some(reason) = failure.borrow_mut().take() {
        return Err(PickError::Window(reason));
    }
    let picked = answer.borrow_mut().take();
    Ok(picked.unwrap_or(Pick::Cancelled))
}
