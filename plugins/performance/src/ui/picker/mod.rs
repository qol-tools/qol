use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;

use gpui::{App, Application, AsyncApp, SharedString};
use qol_gpui::monitor::MonitorTracker;
use qol_gpui::source_grid::SourceGrid;
use qol_gpui::surface::{Surface, SurfaceKind};
use qol_windowing::{DisplayEnumerator, Platform};

use crate::capture_path::{Pick, PickTrace};
use crate::PLUGIN_ID;

use view::{PickerInit, PickerView};

mod monitors;
mod previews;
mod view;

const WINDOW_TITLE: &str = "Share a screen";
const HEADING: &str = "Share a screen";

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

pub fn pick(preselect: Option<&str>, trace: Option<PickTrace>) -> Result<Pick, PickError> {
    mark(trace, "child_main");
    let snapshots = Platform
        .snapshot()
        .map_err(|error| PickError::NoMonitors(error.to_string()))?;
    let rows = monitors::rows(&snapshots);
    if rows.is_empty() {
        return Err(PickError::NoMonitors("none is connected".into()));
    }
    mark(trace, "displays");
    let selected = monitors::first_selected(&rows, preselect);
    let selected = SharedString::from(rows[selected].connector.clone());
    let group = monitors::group(&rows);
    let window_size = SourceGrid::preferred_size(std::slice::from_ref(&group));
    let previews = previews::start(&rows);
    mark(trace, "snapshots_started");
    let answer = Rc::new(RefCell::new(None));
    let failure = Rc::new(RefCell::new(None));
    let view_answer = answer.clone();
    let reported_failure = failure.clone();
    Application::new().run(move |cx: &mut App| {
        mark(trace, "gpui_started");
        qol_gpui::fonts::install(cx);
        qol_gpui::platform::set_accessory_policy();
        let tracker = MonitorTracker::start(cx);
        let opened = Surface::new(SurfaceKind::OverlayPanel)
            .title(WINDOW_TITLE)
            .app_id(PLUGIN_ID)
            .size(window_size)
            .show_focused(&tracker, cx, move |_dismisser, _window, cx| {
                PickerView::new(
                    PickerInit {
                        rows,
                        group,
                        selected,
                        answer: view_answer,
                        trace,
                        previews,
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
