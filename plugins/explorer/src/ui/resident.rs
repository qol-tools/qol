use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Instant;

use futures::channel::mpsc::UnboundedReceiver;
use futures::StreamExt;
use gpui::{App, AppContext, Application, AsyncApp};
use qol_gpui::monitor::MonitorTracker;

use super::run::{home_folder, show, Request};
use super::startup::{Origin, Timing};
use crate::config::ExplorerConfig;
use crate::PLUGIN_ID;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Order {
    Open {
        path: Option<PathBuf>,
        asked: Instant,
    },
    Theme {
        native: Option<String>,
        accent: Option<String>,
    },
    Reload,
    Retire,
}

pub fn serve(
    orders: UnboundedReceiver<Order>,
    ready: impl FnOnce() + 'static,
) -> anyhow::Result<()> {
    let home = home_folder(None)?;
    let config = crate::config::load();
    let recording = crate::activity::start();
    Application::new().run(move |cx: &mut App| {
        qol_gpui::fonts::install(cx);
        qol_gpui::keepalive::open_keepalive(cx, Some(PLUGIN_ID));
        qol_gpui::platform::set_accessory_policy();
        let resident = Rc::new(Resident {
            tracker: MonitorTracker::start(cx),
            home,
            config: RefCell::new(config),
            open: Cell::new(0),
            retiring: Cell::new(false),
        });
        take_orders(orders, resident, cx);
        qol_runtime::probe!(
            "EXPLORER_RESIDENT",
            "state=ready pid={}",
            std::process::id()
        );
        ready();
    });
    drop(recording);
    qol_runtime::probe!("EXPLORER_RESIDENT", "state=exited");
    Ok(())
}

fn take_orders(mut orders: UnboundedReceiver<Order>, resident: Rc<Resident>, cx: &mut App) {
    cx.spawn(async move |cx: &mut AsyncApp| {
        while let Some(order) = orders.next().await {
            let resident = resident.clone();
            let handled = match order {
                Order::Reload => {
                    let config = cx.background_spawn(async { crate::config::load() }).await;
                    cx.update(move |_| resident.reload(config))
                }
                order => cx.update(move |cx| resident.take(order, cx)),
            };
            if handled.is_err() {
                return;
            }
        }
        log::info!("the Explorer dispatcher went away, so this Explorer opens no new windows");
        if cx.update(move |cx| resident.retire(cx)).is_err() {
            log::debug!("the app ended before the resident Explorer retired");
        }
    })
    .detach();
}

struct Resident {
    tracker: MonitorTracker,
    home: PathBuf,
    config: RefCell<ExplorerConfig>,
    open: Cell<usize>,
    retiring: Cell<bool>,
}

impl Resident {
    fn take(self: &Rc<Self>, order: Order, cx: &mut App) {
        match order {
            Order::Open { path, asked } => self.show_window(path, asked, cx),
            Order::Theme { native, accent } => {
                qol_gpui::theme::set_runtime_theme_override(native.as_deref(), accent.as_deref());
                cx.refresh_windows();
            }
            Order::Reload => {}
            Order::Retire => self.retire(cx),
        }
    }

    fn reload(&self, config: ExplorerConfig) {
        qol_runtime::probe!("EXPLORER_RESIDENT", "order=reload");
        *self.config.borrow_mut() = config;
    }

    fn show_window(self: &Rc<Self>, path: Option<PathBuf>, asked: Instant, cx: &mut App) {
        if self.retiring.get() {
            log::warn!("a retiring Explorer was asked for a window, so it showed none");
            return;
        }
        let timing = Timing::begin(asked, Origin::KeptReady);
        let seat = Seat::take(self.clone());
        let resident = self.clone();
        let request = Request {
            explicit: path,
            home: self.home.clone(),
            config: self.config.borrow().clone(),
            timing,
            closed: Box::new(move |cx: &mut App| {
                drop(seat);
                resident.settle(cx);
            }),
        };
        if let Err(error) = show(request, &self.tracker, cx) {
            log::error!("the kept ready Explorer could not show a window: {error:#}");
            self.settle(cx);
        }
    }

    fn retire(&self, cx: &mut App) {
        if !self.retiring.replace(true) {
            qol_runtime::probe!("EXPLORER_RESIDENT", "order=retire open={}", self.open.get());
        }
        self.settle(cx);
    }

    fn settle(&self, cx: &mut App) {
        if self.retiring.get() && self.open.get() == 0 {
            cx.quit();
        }
    }
}

struct Seat(Rc<Resident>);

impl Seat {
    fn take(resident: Rc<Resident>) -> Self {
        resident.open.set(resident.open.get() + 1);
        Self(resident)
    }
}

impl Drop for Seat {
    fn drop(&mut self) {
        self.0.open.set(self.0.open.get().saturating_sub(1));
    }
}
