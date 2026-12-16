use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Instant;

use anyhow::anyhow;
use gpui::{px, size, App, Application, AsyncApp};
use qol_gpui::monitor::MonitorTracker;
use qol_gpui::surface::{window_keys, Surface, WindowMemory};

use super::resume::ViewState;
use super::startup::{Origin, Timing};
use super::view::{
    Closed, ExplorerView, Lifecycle, MIN_HEIGHT, MIN_WIDTH, WINDOW_HEIGHT, WINDOW_TITLE,
    WINDOW_WIDTH,
};
use crate::config::ExplorerConfig;
use crate::PLUGIN_ID;

const ICON_SIDE: u32 = 64;
const ICON: &[u8] = include_bytes!("../../assets/icon-64.rgba");

pub fn open(explicit: Option<PathBuf>) -> anyhow::Result<()> {
    let mut timing = Timing::begin(Instant::now(), Origin::Cold);
    let home = home_folder(explicit.as_ref())?;
    let config = crate::config::load();
    let failure = Rc::new(RefCell::new(None));
    let reported_failure = failure.clone();
    let recording = crate::activity::start();
    Application::new().run(move |cx: &mut App| {
        timing.app_ready();
        qol_gpui::fonts::install(cx);
        qol_gpui::keepalive::open_keepalive(cx, Some(PLUGIN_ID));
        qol_gpui::platform::set_accessory_policy();
        let tracker = MonitorTracker::start(cx);
        let began = timing.elapsed_ms();
        let request = Request {
            explicit,
            home,
            config,
            timing,
            closed: Box::new(|cx: &mut App| cx.quit()),
        };
        if let Err(error) = show(request, &tracker, cx) {
            log::error!("the Explorer window did not open after {began} ms: {error:#}");
            reported_failure.borrow_mut().replace(error);
            cx.spawn(async |cx: &mut AsyncApp| cx.update(|cx| cx.quit()))
                .detach();
        }
    });
    drop(recording);
    let failure = failure.borrow_mut().take();
    failure.map_or(Ok(()), Err)
}

pub(super) fn home_folder(explicit: Option<&PathBuf>) -> anyhow::Result<PathBuf> {
    dirs::home_dir()
        .or_else(|| explicit.cloned())
        .ok_or_else(|| anyhow!("the home folder is not known"))
}

pub(super) struct Request {
    pub explicit: Option<PathBuf>,
    pub home: PathBuf,
    pub config: ExplorerConfig,
    pub timing: Timing,
    pub closed: Closed,
}

pub(super) fn show(request: Request, tracker: &MonitorTracker, cx: &mut App) -> anyhow::Result<()> {
    let Request {
        explicit,
        home,
        config,
        timing,
        closed,
    } = request;
    let title_bar = config.title_bar;
    let resumes = config.resume_last_folder;
    let lifecycle = Lifecycle { timing, closed };
    let opened = Surface::panel(WindowMemory::reopened_by_action(
        window_keys::EXPLORER,
        PLUGIN_ID,
        "open",
    ))
    .title(WINDOW_TITLE)
    .app_id(PLUGIN_ID)
    .title_bar(title_bar)
    .icon(ICON_SIDE, ICON)
    .size(size(px(WINDOW_WIDTH), px(WINDOW_HEIGHT)))
    .min_size(size(px(MIN_WIDTH), px(MIN_HEIGHT)))
    .show_focused(tracker, cx, move |dismisser, window, cx| {
        let saved: ViewState = dismisser.view_state();
        let start = saved.start(explicit, resumes, home.clone(), |folder| folder.is_dir());
        ExplorerView::new(start, home, config, lifecycle, dismisser, window, cx)
    })?;
    if opened
        .update_view(cx, |view, _, _| view.window_opened())
        .is_none()
    {
        log::debug!("the Explorer window closed before it was told it opened");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{ICON, ICON_SIDE};

    #[test]
    fn icon_is_one_rgba_pixel_per_square_cell() {
        assert_eq!(ICON.len(), (ICON_SIDE * ICON_SIDE * 4) as usize);
    }
}
