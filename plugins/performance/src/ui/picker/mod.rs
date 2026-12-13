use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;

use gpui::{px, size, App, Application, AsyncApp};
use qol_gpui::monitor::MonitorTracker;
use qol_gpui::surface::{Surface, SurfaceKind};
use qol_windowing::{DisplayEnumerator, Platform};

use crate::capture_path::Pick;
use crate::PLUGIN_ID;

use view::PickerView;

mod monitors;
mod view;

const WINDOW_TITLE: &str = "Share a screen";
const WINDOW_WIDTH: f32 = 440.0;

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

pub fn pick(preselect: Option<&str>) -> Result<Pick, PickError> {
    let snapshots = Platform
        .snapshot()
        .map_err(|error| PickError::NoMonitors(error.to_string()))?;
    let rows = monitors::rows(&snapshots);
    if rows.is_empty() {
        return Err(PickError::NoMonitors("none is connected".into()));
    }
    let selected = monitors::first_selected(&rows, preselect);
    let last_shared = preselect.and_then(|connector| monitors::index_of(&rows, connector));
    let height = monitors::window_height(rows.len());
    let answer = Rc::new(RefCell::new(None));
    let failure = Rc::new(RefCell::new(None));
    let view_answer = answer.clone();
    let reported_failure = failure.clone();
    Application::new().run(move |cx: &mut App| {
        qol_gpui::fonts::install(cx);
        qol_gpui::platform::set_accessory_policy();
        let tracker = MonitorTracker::start(cx);
        let opened = Surface::new(SurfaceKind::OverlayPanel)
            .title(WINDOW_TITLE)
            .app_id(PLUGIN_ID)
            .size(size(px(WINDOW_WIDTH), px(height)))
            .show_focused(&tracker, cx, move |_dismisser, _window, cx| {
                PickerView::new(rows, selected, last_shared, view_answer, cx)
            });
        match opened {
            Ok(_) => cx.activate(true),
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
