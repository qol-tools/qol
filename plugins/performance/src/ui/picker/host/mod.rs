use std::process::ExitCode;
use std::rc::Rc;
use std::sync::mpsc;

use gpui::{App, Application, Focusable};
use qol_gpui::command_loop::{spawn_command_loop, LoopFlow};
use qol_gpui::monitor::{ActiveMonitor, MonitorTracker};
use qol_gpui::monitor_frame::MonitorOutline;
use qol_gpui::surface::{window_keys, OpenedSurface, Surface, WindowMemory};
use qol_gpui::window::MonitorKey;
use qol_runtime::could_not;

use super::{mark, prepare, PickerInit, PickerView, Prepared, Report};
use crate::picker_link::{cli, Command, OpenRequest};
use crate::PLUGIN_ID;

mod requests;
use requests::Requests;

const OPEN_LIST: &str = "open the list of screens and windows";

pub fn run() -> ExitCode {
    let (commands, incoming) = mpsc::channel();
    let (replies, outgoing) = mpsc::channel();
    if let Err(error) = cli::write_replies(outgoing).and_then(|()| cli::read_commands(commands)) {
        log::error!("the share picker could not connect to the daemon: {error}");
        return ExitCode::FAILURE;
    }
    Application::new().run(move |cx: &mut App| {
        qol_gpui::fonts::install(cx);
        qol_gpui::platform::set_accessory_policy();
        qol_gpui::keepalive::open_keepalive(cx, Some(PLUGIN_ID));
        let mut host = Host {
            tracker: MonitorTracker::start(cx),
            requests: Rc::new(Requests::new(replies)),
            retained: None,
            outline: Some(MonitorOutline::prepare()),
        };
        spawn_command_loop(cx, incoming, move |cx, command| {
            let result = cx.update(|app| host.handle(command, app));
            std::future::ready(if result.is_ok() {
                LoopFlow::Continue
            } else {
                LoopFlow::Stop
            })
        });
    });
    ExitCode::SUCCESS
}

struct Host {
    tracker: MonitorTracker,
    requests: Rc<Requests>,
    retained: Option<Retained>,
    outline: Option<MonitorOutline>,
}

struct Retained {
    monitor: Option<MonitorKey>,
    heading: &'static str,
    surface: OpenedSurface<PickerView>,
}

impl Host {
    fn handle(&mut self, command: Command, cx: &mut App) {
        match command {
            Command::Open {
                id,
                types,
                preselect,
                trace,
            } => match OpenRequest::from_wire(id, types, preselect, trace.as_deref()) {
                Ok(request) => self.open(request, cx),
                Err(reason) => self.requests.fail(id, reason),
            },
            Command::Cancel { id } => {
                if self.requests.release(id) {
                    if let Some(retained) = &self.retained {
                        retained
                            .surface
                            .update_view(cx, |view, _, cx| view.park(cx));
                    }
                }
            }
            Command::Theme { native, accent } => {
                qol_gpui::theme::set_runtime_theme_override(native.as_deref(), accent.as_deref());
                cx.refresh_windows();
            }
        }
    }

    fn open(&mut self, request: OpenRequest, cx: &mut App) {
        let OpenRequest {
            id,
            types,
            preselect,
            trace,
        } = request;
        mark(trace, "open_received");
        if self.requests.begin(id) {
            self.close(cx);
        }
        let prepared = match prepare(types, preselect.as_deref(), trace) {
            Ok(prepared) => prepared,
            Err(error) => {
                self.requests.fail(id, could_not(OPEN_LIST).logged(error));
                return;
            }
        };
        let requests = self.requests.clone();
        let report: Report = Rc::new(move |pick, _| {
            requests.answer(id, &pick);
        });
        let monitor = self.tracker.snapshot_monitor();
        let key = monitor
            .as_ref()
            .map(|m| MonitorKey::from_bounds(&m.bounds()));
        let heading = prepared.content.heading;
        if let Some(surface) = self.reuse(key, monitor.as_ref(), &prepared, cx) {
            let updated = surface.update_view(cx, move |view, window, cx| {
                view.open(prepared.content, report, cx);
                window.focus(&view.focus_handle(cx));
            });
            if updated.is_none() {
                self.close(cx);
                self.requests
                    .fail(id, "the picker window closed before it could be updated");
                return;
            }
            mark(trace, "surface_presented");
            cx.activate(true);
            return;
        }
        self.close(cx);
        let surface = Surface::overlay_panel(WindowMemory::size_and_place(
            window_keys::PERFORMANCE_PICKER,
        ))
        .title(heading)
        .app_id(PLUGIN_ID)
        .size(prepared.size)
        .retain_on_dismiss();
        let outline = self.outline.take().unwrap_or_else(MonitorOutline::prepare);
        let build =
            move |dismisser, _window: &mut gpui::Window, cx: &mut gpui::Context<PickerView>| {
                PickerView::new(
                    PickerInit {
                        content: prepared.content,
                        report,
                        dismisser,
                        outline,
                    },
                    cx,
                )
            };
        let opened = match monitor {
            Some(monitor) => surface.show_focused_on(&monitor, cx, build),
            None => surface.show_focused(&self.tracker, cx, build),
        };
        match opened {
            Ok(surface) => {
                self.retained = Some(Retained {
                    monitor: key,
                    heading,
                    surface,
                });
                mark(trace, "surface_opened");
                cx.activate(true);
            }
            Err(error) => self
                .requests
                .fail(id, could_not(OPEN_LIST).caused_by(&error)),
        }
    }

    fn reuse(
        &mut self,
        key: Option<MonitorKey>,
        monitor: Option<&ActiveMonitor>,
        prepared: &Prepared,
        cx: &mut App,
    ) -> Option<&OpenedSurface<PickerView>> {
        let retained = self.retained.as_mut()?;
        if retained.monitor != key || retained.heading != prepared.content.heading {
            return None;
        }
        retained.surface.resize(prepared.size, cx).ok()?;
        retained
            .surface
            .present_on(monitor, cx)
            .then_some(&retained.surface)
    }

    fn close(&mut self, cx: &mut App) {
        if let Some(retained) = self.retained.take() {
            retained
                .surface
                .update_view(cx, |_, window, _| window.remove_window());
        }
    }
}
