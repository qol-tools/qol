use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc::Receiver;

use gpui::prelude::*;
use gpui::{div, App, Context, Entity, FocusHandle, Focusable, SharedString, Window};
use qol_gpui::command_loop::spawn_receiver_loop;
use qol_gpui::monitor_frame::MonitorFrame;
use qol_gpui::source_grid::{GridEvent, SourceGrid, SourceGroup};
use qol_windowing::MonitorBounds;

use super::monitors::{self, MonitorRow};
use super::open_windows::WindowRow;
use super::previews::Preview;
use super::{mark, sources};
use crate::capture_path::{Pick, PickTrace};

pub(super) struct PickerInit {
    pub(super) rows: Vec<MonitorRow>,
    pub(super) windows: Vec<WindowRow>,
    pub(super) groups: Vec<SourceGroup>,
    pub(super) heading: &'static str,
    pub(super) selected: Option<SharedString>,
    pub(super) answer: Rc<RefCell<Option<Pick>>>,
    pub(super) trace: Option<PickTrace>,
    pub(super) previews: Receiver<Preview>,
}

pub(super) struct PickerView {
    grid: Entity<SourceGrid>,
    rows: Vec<MonitorRow>,
    windows: Vec<WindowRow>,
    selected: Option<String>,
    answer: Rc<RefCell<Option<Pick>>>,
    frame: Option<MonitorFrame>,
    framed: Option<MonitorBounds>,
    trace: Option<PickTrace>,
    rendered: bool,
    previewed: bool,
}

impl PickerView {
    pub(super) fn new(init: PickerInit, cx: &mut Context<Self>) -> Self {
        cx.on_release(|_view, cx| cx.quit()).detach();
        let selected = init.selected.clone();
        let grid = cx.new(|cx| SourceGrid::new(init.heading.into(), init.groups, selected, cx));
        cx.subscribe(&grid, |this, _grid, event: &GridEvent, cx| {
            this.on_grid(event, cx)
        })
        .detach();
        let view = cx.weak_entity();
        spawn_receiver_loop(cx, init.previews, move |app, preview: Preview| {
            let _ = view.update(app, |view, cx| view.set_preview(preview, cx));
        });
        Self {
            grid,
            rows: init.rows,
            windows: init.windows,
            selected: init.selected.map(|id| id.to_string()),
            answer: init.answer,
            frame: None,
            framed: None,
            trace: init.trace,
            rendered: false,
            previewed: false,
        }
    }

    fn on_grid(&mut self, event: &GridEvent, cx: &mut Context<Self>) {
        match event {
            GridEvent::Selected(id) => {
                self.selected = id.as_ref().map(|id| id.to_string());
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
        match &pick {
            Pick::Chosen(_) => mark(self.trace, "chosen"),
            Pick::Cancelled => mark(self.trace, "cancelled"),
        }
        self.answer.borrow_mut().replace(pick);
        self.frame = None;
        cx.quit();
    }

    fn set_preview(&mut self, preview: Preview, cx: &mut Context<Self>) {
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
            self.frame = None;
            return;
        };
        let view = cx.weak_entity();
        cx.defer(move |cx| {
            let _ = view.update(cx, |view, cx| view.show_frame(bounds, cx));
        });
    }

    fn show_frame(&mut self, bounds: MonitorBounds, cx: &mut Context<Self>) {
        if self.framed != Some(bounds) {
            return;
        }
        let shown = match self.frame.as_mut() {
            Some(frame) => frame.move_to(bounds, cx),
            None => MonitorFrame::show(bounds, cx).map(|frame| {
                self.frame = Some(frame);
            }),
        };
        if let Err(error) = shown {
            self.frame = None;
            log::warn!("the picker works without its monitor frame: {error:#}");
        }
    }
}

impl Focusable for PickerView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.grid.focus_handle(cx)
    }
}

impl Render for PickerView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.rendered {
            self.rendered = true;
            mark(self.trace, "first_frame");
        }
        self.reconcile_frame(cx);
        div().size_full().child(self.grid.clone())
    }
}
