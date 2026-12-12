use std::cell::RefCell;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    div, px, rgb, App, Context, CursorStyle, Div, FocusHandle, Focusable, KeyDownEvent,
    ScrollWheelEvent, Window,
};
use qol_gpui::kit::Chip;
use qol_gpui::monitor_frame::MonitorFrame;
use qol_gpui::scroll_list::{wheel_rows, ScrollList};
use qol_gpui::scrollbar::ScrollSource;
use qol_gpui::surface::PanelDragArea;
use qol_gpui::text::TextStyled;
use qol_gpui::theme::{TextStyle, SPACE_CELL, SPACE_PAD, SPACE_STACK, SPACE_TIGHT};
use qol_gpui::Key;
use qol_windowing::MonitorBounds;

use super::monitors::{self, MonitorRow, ROW_HEIGHT};
use crate::capture_path::Pick;

const HEADING: &str = "share a screen";
const COLOPHON: &str = "the monitor the app will see.";

pub(super) struct PickerView {
    rows: Vec<MonitorRow>,
    list: ScrollList,
    last_shared: Option<usize>,
    answer: Rc<RefCell<Option<Pick>>>,
    frame: Option<MonitorFrame>,
    framed: Option<MonitorBounds>,
    focus_handle: FocusHandle,
}

impl PickerView {
    pub(super) fn new(
        rows: Vec<MonitorRow>,
        selected: usize,
        last_shared: Option<usize>,
        answer: Rc<RefCell<Option<Pick>>>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.on_release(|_view, cx| cx.quit()).detach();
        let mut list = ScrollList::new(monitors::ROWS_SHOWN_AT_MOST);
        list.selected = selected;
        list.sync(rows.len());
        Self {
            rows,
            list,
            last_shared,
            answer,
            frame: None,
            framed: None,
            focus_handle: cx.focus_handle(),
        }
    }

    fn choose(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(row) = self.rows.get(index) else {
            return;
        };
        let pick = Pick::Chosen(row.connector.clone());
        self.finish(pick, cx);
    }

    fn finish(&mut self, pick: Pick, cx: &mut Context<Self>) {
        self.answer.borrow_mut().replace(pick);
        self.frame = None;
        cx.quit();
    }

    fn on_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        match event.keystroke.key.as_str() {
            "escape" => self.finish(Pick::Cancelled, cx),
            "enter" => self.choose(self.list.selected, cx),
            "up" => self.list.move_up(),
            "down" => self.list.move_down(self.rows.len()),
            "home" => self.list.selected = 0,
            "end" => self.list.selected = self.rows.len().saturating_sub(1),
            _ => return,
        }
        cx.notify();
    }

    fn reconcile_frame(&mut self, cx: &mut Context<Self>) {
        let wanted = self.rows.get(self.list.selected).map(|row| row.bounds);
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

    fn render_list(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let kit = qol_gpui::kit::kit();
        let total = self.rows.len();
        let range = self.list.visible_range(total);
        let rows: Vec<_> = range
            .clone()
            .map(|index| {
                div()
                    .id(("qol-screenshare-monitor", index))
                    .cursor(CursorStyle::PointingHand)
                    .on_click(cx.listener(move |this, _, _, cx| this.choose(index, cx)))
                    .child(monitor_row(
                        &self.rows[index],
                        index == self.list.selected,
                        Some(index) == self.last_shared,
                    ))
            })
            .collect();
        div()
            .id("qol-screenshare-monitors")
            .on_scroll_wheel(cx.listener(|this, event: &ScrollWheelEvent, _, cx| {
                let rows = wheel_rows(&event.delta, ROW_HEIGHT);
                this.list.wheel_by(rows, this.rows.len());
                cx.notify();
            }))
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .py(px(SPACE_TIGHT))
            .children(rows)
            .child(kit.scroll_cue(
                "qol-screenshare-monitors-bar",
                ScrollSource::window(
                    range.start,
                    range.len(),
                    total,
                    cx.listener(|this, at: &f32, _, cx| {
                        this.list.seek(*at, this.rows.len());
                        cx.notify();
                    }),
                ),
                kit.grounds.pane,
            ))
    }

    fn render_hints(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let kit = qol_gpui::kit::kit();
        kit.hint_bar()
            .child(kit.hint_button(
                "qol-screenshare-share",
                Key::ENTER,
                "share",
                cx.listener(|this, _, _, cx| this.choose(this.list.selected, cx)),
            ))
            .child(kit.hint(Key::UP_DOWN, "move"))
            .child(kit.hint_button(
                "qol-screenshare-cancel",
                Key::ESC,
                "cancel",
                cx.listener(|this, _, _, cx| this.finish(Pick::Cancelled, cx)),
            ))
    }
}

fn monitor_row(row: &MonitorRow, selected: bool, last_shared: bool) -> Div {
    let kit = qol_gpui::kit::kit();
    let ground = kit.highlight_ground(selected);
    let line = div()
        .flex_none()
        .h(px(ROW_HEIGHT))
        .px(px(SPACE_PAD))
        .flex()
        .items_center()
        .gap(px(SPACE_CELL))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(SPACE_STACK))
                .child(
                    div()
                        .text(TextStyle::ListName)
                        .text_color(rgb(ground.ink))
                        .child(row.connector.clone()),
                )
                .child(
                    div()
                        .text(TextStyle::Detail)
                        .text_color(rgb(ground.soft))
                        .child(monitors::detail(row)),
                ),
        )
        .children(
            monitors::tags(row, last_shared)
                .into_iter()
                .map(|tag| kit.chip(Chip::Tag(tag.into()), ground)),
        );
    kit.highlight(line, selected)
}

impl Focusable for PickerView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for PickerView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.list.max_visible = monitors::rows_that_fit(f32::from(window.viewport_size().height));
        self.list.sync(self.rows.len());
        self.reconcile_frame(cx);
        let kit = qol_gpui::kit::kit();
        kit.window()
            .id("qol-screenshare-picker")
            .track_focus(&self.focus_handle)
            .flex()
            .flex_col()
            .text_color(rgb(kit.grounds.pane.ink))
            .on_key_down(
                cx.listener(|this, event: &KeyDownEvent, _window, cx| this.on_key(event, cx)),
            )
            .child(
                kit.heading(HEADING, Some(COLOPHON.into()))
                    .panel_drag_area(),
            )
            .child(self.render_list(cx))
            .child(self.render_hints(cx))
    }
}
