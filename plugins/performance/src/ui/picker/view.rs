use std::rc::Rc;
use std::sync::mpsc::Receiver;
use std::time::Instant;

use gpui::prelude::*;
use gpui::{div, App, Context, Entity, FocusHandle, Focusable, SharedString, Subscription, Window};
use qol_gpui::command_loop::spawn_receiver_loop;
use qol_gpui::monitor_frame::MonitorOutline;
use qol_gpui::source_grid::{GridEvent, SourceGrid, SourceGroup};
use qol_gpui::surface::SurfaceDismisser;
use qol_windowing::MonitorBounds;

use super::monitors::{self, MonitorRow};
use super::open_windows::WindowRow;
use super::previews::Preview;
use super::{mark, sources};
use crate::capture_path::{Pick, PickTrace};

pub(super) type Report = Rc<dyn Fn(Pick, &mut App)>;

pub(super) struct PickerContent {
    pub(super) rows: Vec<MonitorRow>,
    pub(super) windows: Vec<WindowRow>,
    pub(super) groups: Vec<SourceGroup>,
    pub(super) heading: &'static str,
    pub(super) selected: Option<SharedString>,
    pub(super) trace: Option<PickTrace>,
    pub(super) previews: Option<Receiver<Preview>>,
}

impl PickerContent {
    fn empty() -> Self {
        Self {
            rows: Vec::new(),
            windows: Vec::new(),
            groups: Vec::new(),
            heading: "",
            selected: None,
            trace: None,
            previews: None,
        }
    }
}

pub(super) struct PickerInit {
    pub(super) content: PickerContent,
    pub(super) report: Report,
    pub(super) dismisser: SurfaceDismisser,
    pub(super) outline: MonitorOutline,
}

pub(super) struct PickerView {
    grid: Entity<SourceGrid>,
    subscription: Option<Subscription>,
    rows: Vec<MonitorRow>,
    windows: Vec<WindowRow>,
    selected: Option<String>,
    report: Report,
    dismisser: SurfaceDismisser,
    outline: MonitorOutline,
    framed: Option<MonitorBounds>,
    trace: Option<PickTrace>,
    rendered: bool,
    previewed: bool,
    live: bool,
    epoch: u64,
}

impl PickerView {
    pub(super) fn new(init: PickerInit, cx: &mut Context<Self>) -> Self {
        let grid = cx.new(|cx| SourceGrid::new("".into(), Vec::new(), None, cx));
        let mut view = Self {
            grid,
            subscription: None,
            rows: Vec::new(),
            windows: Vec::new(),
            selected: None,
            report: init.report.clone(),
            dismisser: init.dismisser,
            outline: init.outline,
            framed: None,
            trace: None,
            rendered: false,
            previewed: false,
            live: false,
            epoch: 0,
        };
        {
            let weak = cx.weak_entity();
            view.dismisser.on_dismiss(move |app| {
                let _ = weak.update(app, |view, cx| view.dismissed(cx));
            });
        }
        cx.on_release(|view, cx| {
            if view.live {
                (view.report)(Pick::Cancelled, cx);
            }
        })
        .detach();
        view.open(init.content, init.report, cx);
        view
    }

    pub(super) fn open(&mut self, content: PickerContent, report: Report, cx: &mut Context<Self>) {
        self.report = report;
        self.load(content, cx);
        self.live = true;
        self.rendered = false;
        self.previewed = false;
        self.reconcile_frame(cx);
    }

    pub(super) fn park(&mut self, cx: &mut Context<Self>) {
        if self.live {
            self.clear(cx);
            self.dismisser.dismiss(cx);
        }
    }

    fn clear(&mut self, cx: &mut Context<Self>) {
        self.outline.hide(cx);
        self.framed = None;
        self.load(PickerContent::empty(), cx);
        self.live = false;
    }

    fn load(&mut self, content: PickerContent, cx: &mut Context<Self>) {
        self.epoch += 1;
        let epoch = self.epoch;
        let PickerContent {
            rows,
            windows,
            groups,
            heading,
            selected,
            trace,
            previews,
        } = content;
        let initial = selected.clone();
        let grid = cx.new(|cx| {
            SourceGrid::new(heading.into(), groups, initial, cx)
                .with_surface(self.dismisser.clone())
        });
        self.subscription = Some(cx.subscribe(&grid, |this, _grid, event: &GridEvent, cx| {
            this.on_grid(event, cx)
        }));
        self.grid = grid;
        self.rows = rows;
        self.windows = windows;
        self.selected = selected.map(|id| id.to_string());
        self.trace = trace;
        if let Some(previews) = previews {
            let view = cx.weak_entity();
            spawn_receiver_loop(cx, previews, move |app, preview: Preview| {
                let _ = view.update(app, |view, cx| view.set_preview(epoch, preview, cx));
            });
        }
        cx.notify();
    }

    fn on_grid(&mut self, event: &GridEvent, cx: &mut Context<Self>) {
        match event {
            GridEvent::Selected(id) => {
                self.selected = id.as_ref().map(|id| id.to_string());
                self.reconcile_frame(cx);
                cx.notify();
            }
            GridEvent::Chose(id) => {
                if let Some(source) = sources::source_of(&self.rows, &self.windows, id) {
                    self.finish(Pick::Chosen(source), cx);
                }
            }
            GridEvent::Cancelled => self.finish(Pick::Cancelled, cx),
        }
    }

    fn finish(&mut self, pick: Pick, cx: &mut Context<Self>) {
        if !self.live {
            return;
        }
        match &pick {
            Pick::Chosen(_) => mark(self.trace, "chosen"),
            Pick::Cancelled => mark(self.trace, "cancelled"),
        }
        self.clear(cx);
        let report = self.report.clone();
        self.dismisser.dismiss(cx);
        cx.defer(move |app| report(pick, app));
    }

    fn dismissed(&mut self, cx: &mut Context<Self>) {
        if !self.live {
            return;
        }
        mark(self.trace, "cancelled");
        self.clear(cx);
        let report = self.report.clone();
        report(Pick::Cancelled, cx);
    }

    fn set_preview(&mut self, epoch: u64, preview: Preview, cx: &mut Context<Self>) {
        if epoch != self.epoch {
            return;
        }
        let Some(image) =
            qol_gpui::image::render_image(preview.pixels, preview.width, preview.height)
        else {
            return;
        };
        if !self.previewed {
            self.previewed = true;
            mark(self.trace, "first_preview");
        }
        self.grid
            .update(cx, |grid, cx| grid.set_preview(&preview.id, image, cx));
    }

    fn reconcile_frame(&mut self, cx: &mut Context<Self>) {
        let wanted = self
            .selected
            .as_deref()
            .and_then(|connector| monitors::bounds_of(&self.rows, connector))
            .copied();
        if wanted == self.framed {
            return;
        }
        self.framed = wanted;
        let Some(bounds) = wanted else {
            self.outline.hide(cx);
            return;
        };
        let started = Instant::now();
        let view = cx.weak_entity();
        let epoch = self.epoch;
        cx.defer(move |cx| {
            let _ = view.update(cx, |view, cx| {
                if epoch != view.epoch || view.framed != Some(bounds) {
                    return;
                }
                if let Err(error) = view.outline.show(bounds, cx) {
                    view.outline.hide(cx);
                    log::warn!("the picker works without its monitor frame: {error:#}");
                    return;
                }
                let elapsed_us = started.elapsed().as_micros();
                let request = view.trace.map_or(0, |trace| trace.request);
                qol_runtime::probe!(
                    "SHARE_PICKER",
                    "request={request} stage=outline elapsed_us={elapsed_us}"
                );
                if elapsed_us >= 10_000 {
                    log::warn!(
                        "share timing request={request} stage=outline elapsed_us={elapsed_us}"
                    );
                }
            });
        });
    }
}

impl Focusable for PickerView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.grid.focus_handle(cx)
    }
}

impl Render for PickerView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        if self.live && !self.rendered {
            self.rendered = true;
            mark(self.trace, "first_frame");
        }
        div().size_full().child(self.grid.clone())
    }
}
